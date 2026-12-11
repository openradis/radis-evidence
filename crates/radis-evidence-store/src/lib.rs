//! `radis-evidence-store`: a durable, fsynced [`Recorder`] backed by one
//! SQLite file, with a schema shaped around the fact that evidence
//! *accumulates* rather than arriving all at once.
//!
//! `synchronous = FULL` is not SQLite's default and is not negotiable
//! here, for the same reason it was not negotiable in the prototype's
//! prototype: a store that acknowledged a write the operating system had
//! not yet flushed would let a commit return `Ok` for a record that does
//! not survive the next power cut — precisely the failure a [`Recorder`]
//! exists to rule out. The cost is one fsync per write.
//!
//! **What this promises, exactly.** `synchronous = FULL` means a
//! committed row survives a power cut *on a correctly functioning local
//! durable filesystem that honors flush semantics* — the guarantee
//! SQLite's own documentation describes, and the one this crate inherits
//! exactly, no more. It is not a hardware-independent promise: storage
//! that lies about having flushed, a corrupted disk, or a host that loses
//! its underlying storage entirely can still lose a "durably committed"
//! row. See `docs/THREAT-MODEL.md`.
//!
//! # Three tables, not one, because evidence keeps arriving
//!
//! An earlier version of this store wrote an entire [`Attempt`] as one
//! immutable JSON row and rejected committing the same attempt id twice.
//! That worked for a world where an attempt's evidence was all known at
//! once — but it is not: `provider_recorded` evidence (a provider's
//! audit-log entry) and `observed_afterwards` evidence (an independent
//! check) are, by their nature, observed *after* the initial attempt, and
//! a snapshot-shaped store has no way to receive them. This store is
//! shaped around three append-only-shaped tables instead —
//! `intents`, `attempts`, `evidence` — so that new [`Evidence`] can be
//! durably appended to an attempt at any later moment, without ever
//! touching a row already written:
//!
//! ```text
//! intents(id, origin, created_at_ms, record)
//! attempts(id, intent_id, provider, started_at_ms, target)
//! evidence(seq, attempt_id, observed_at_ms, kind, record)
//! ```
//!
//! `evidence` rows are **append-only**: [`SqliteRecorder::append_evidence`]
//! only ever inserts a new row, keyed by its own auto-incrementing `seq`;
//! nothing in this crate updates or deletes one once written. Every read
//! method — [`SqliteRecorder::recent`], [`SqliteRecorder::attempts_for_intent`],
//! [`SqliteRecorder::attempt_by_id`] — reconstructs an [`Attempt`] by
//! joining its `evidence` rows back in, ordered by `seq`, and hands back
//! the plain [`Attempt`] type. There is no cached `Assurance` column
//! anywhere in this schema: [`Attempt::assurance`] recomputes
//! [`Assurance::from_evidence`](radis_evidence_core::Assurance::from_evidence) from that reconstructed evidence every
//! time a caller asks, which is the property that must never weaken — see
//! `assurance_is_never_stored_only_ever_recomputed_from_joined_evidence_rows`
//! below for exactly that check.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::path::Path;
use std::sync::Mutex;

use radis_evidence_core::{
    Attempt, AttemptId, Evidence, Instant, Intent, IntentId, RecordError, Recorder, Target,
};
use rusqlite::{Connection, OptionalExtension, params};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS intents (
    id            TEXT    PRIMARY KEY,
    origin        TEXT    NOT NULL,
    created_at_ms INTEGER NOT NULL,
    record        TEXT    NOT NULL
);
CREATE TABLE IF NOT EXISTS attempts (
    id            TEXT    PRIMARY KEY,
    intent_id     TEXT    NOT NULL,
    provider      TEXT    NOT NULL,
    started_at_ms INTEGER NOT NULL,
    target        TEXT    NOT NULL,
    FOREIGN KEY (intent_id) REFERENCES intents (id)
);
CREATE TABLE IF NOT EXISTS evidence (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    attempt_id     TEXT    NOT NULL,
    observed_at_ms INTEGER NOT NULL,
    kind           TEXT    NOT NULL,
    record         TEXT    NOT NULL,
    FOREIGN KEY (attempt_id) REFERENCES attempts (id)
);
CREATE INDEX IF NOT EXISTS intents_by_time     ON intents (created_at_ms);
CREATE INDEX IF NOT EXISTS attempts_by_intent  ON attempts (intent_id);
CREATE INDEX IF NOT EXISTS attempts_by_time    ON attempts (started_at_ms);
CREATE INDEX IF NOT EXISTS evidence_by_attempt ON evidence (attempt_id, seq);
";

/// Errors [`SqliteRecorder`] can return.
#[derive(Debug)]
pub enum StoreError {
    /// The underlying SQLite call failed.
    Sqlite(rusqlite::Error),
    /// A stored row could not be turned back into a domain value — the
    /// JSON it holds does not deserialize. This should not happen to a
    /// row this crate itself wrote; it exists to fail loudly rather than
    /// hand back a corrupted record if it ever does.
    Corrupt(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "radis-evidence store: {e}"),
            Self::Corrupt(what) => write!(f, "radis-evidence store: unreadable row: {what}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<StoreError> for RecordError {
    fn from(e: StoreError) -> Self {
        Self::new(e.to_string())
    }
}

/// A [`Recorder`] backed by one SQLite file, opened `journal_mode = WAL`
/// and `synchronous = FULL`.
///
/// The connection is behind a [`Mutex`] rather than a pool: each write
/// here already blocks on an fsync and, in a realistic caller, on
/// whatever network round trip the matching
/// [`Adapter::call`](radis_evidence_core::Adapter::call) made first —
/// contention on the connection itself is not the interesting bound, and
/// a pool would be machinery without a reason.
pub struct SqliteRecorder {
    conn: Mutex<Connection>,
}

impl SqliteRecorder {
    /// Open (creating if needed) the store at `path`.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be opened or the schema
    /// cannot be applied.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        Self::configure(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open an in-memory store. Test-only in practice: nothing it
    /// records is durable, which is the one property this crate exists
    /// to provide.
    ///
    /// # Errors
    ///
    /// Returns an error if the schema cannot be applied.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::configure(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn configure(conn: &Connection) -> Result<(), StoreError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        // Bare SQLite defaults foreign-key enforcement to OFF per
        // connection; rusqlite turns it on for us. Stating it anyway costs
        // nothing and means enforcement does not silently depend on a
        // dependency's default staying what it is today.
        //
        // The pragma alone enforced nothing here: until the FOREIGN KEY
        // clauses were added to SCHEMA there was no relationship to check,
        // so this store's shape was relational purely by convention and it
        // would happily hold evidence for an attempt that never existed.
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        Ok(())
    }

    /// The most recently begun attempts, newest first, each with its full
    /// evidence chain joined back in.
    ///
    /// # Errors
    ///
    /// Returns an error if the rows cannot be read or decoded.
    pub fn recent(&self, limit: usize) -> Result<Vec<Attempt>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, intent_id, target, started_at_ms FROM attempts \
             ORDER BY started_at_ms DESC, id DESC LIMIT ?1",
        )?;
        let rows: Vec<AttemptRow> = stmt
            .query_map(
                params![i64::try_from(limit).unwrap_or(i64::MAX)],
                read_attempt_row,
            )?
            .collect::<Result<_, _>>()?;
        drop(stmt);
        rows.into_iter().map(|row| hydrate(&conn, row)).collect()
    }

    /// Every attempt begun on behalf of `intent_id`, oldest first — the
    /// chronology for one [`Intent`] across however many
    /// [`radis_evidence_core::Target`]s it was directed at.
    ///
    /// # Errors
    ///
    /// Returns an error if the rows cannot be read or decoded.
    pub fn attempts_for_intent(&self, intent_id: &IntentId) -> Result<Vec<Attempt>, StoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, intent_id, target, started_at_ms FROM attempts \
             WHERE intent_id = ?1 ORDER BY started_at_ms ASC, id ASC",
        )?;
        let rows: Vec<AttemptRow> = stmt
            .query_map(params![intent_id.as_str()], read_attempt_row)?
            .collect::<Result<_, _>>()?;
        drop(stmt);
        rows.into_iter().map(|row| hydrate(&conn, row)).collect()
    }

    /// One attempt by id, with its full evidence chain joined back in, or
    /// `None` if no attempt with that id was ever begun.
    ///
    /// # Errors
    ///
    /// Returns an error if the row cannot be read or decoded.
    pub fn attempt_by_id(&self, attempt_id: &AttemptId) -> Result<Option<Attempt>, StoreError> {
        let conn = self.lock();
        let row: Option<AttemptRow> = conn
            .query_row(
                "SELECT id, intent_id, target, started_at_ms FROM attempts WHERE id = ?1",
                params![attempt_id.as_str()],
                read_attempt_row,
            )
            .optional()?;
        row.map(|row| hydrate(&conn, row)).transpose()
    }

    /// One intent by id, exactly as it was recorded, or `None` if no
    /// intent with that id was ever recorded.
    ///
    /// # Errors
    ///
    /// Returns an error if the row cannot be read or decoded.
    pub fn intent_by_id(&self, intent_id: &IntentId) -> Result<Option<Intent>, StoreError> {
        let conn = self.lock();
        let record: Option<String> = conn
            .query_row(
                "SELECT record FROM intents WHERE id = ?1",
                params![intent_id.as_str()],
                |r| r.get(0),
            )
            .optional()?;
        record
            .map(|json| serde_json::from_str(&json).map_err(|e| StoreError::Corrupt(e.to_string())))
            .transpose()
    }

    /// How many attempts the store holds.
    ///
    /// # Errors
    ///
    /// Returns an error if the count cannot be read.
    pub fn count(&self) -> Result<u64, StoreError> {
        let conn = self.lock();
        let n: Option<i64> = conn
            .query_row("SELECT COUNT(*) FROM attempts", [], |r| r.get(0))
            .optional()?;
        Ok(u64::try_from(n.unwrap_or(0)).unwrap_or(0))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The columns [`read_attempt_row`] pulls out of one `attempts` row,
/// before its evidence is joined back in by [`hydrate`].
struct AttemptRow {
    id: String,
    intent_id: String,
    target: String,
    started_at_ms: i64,
}

fn read_attempt_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AttemptRow> {
    Ok(AttemptRow {
        id: row.get(0)?,
        intent_id: row.get(1)?,
        target: row.get(2)?,
        started_at_ms: row.get(3)?,
    })
}

/// Reconstruct one [`Attempt`] from an `attempts` row plus every `evidence`
/// row on file for it, ordered by `seq` (insertion order) — the only place
/// in this crate that assembles the evidence chain a caller sees, so that
/// [`Attempt::assurance`] always recomputes from exactly what is durably
/// on file, never from a cached column.
fn hydrate(conn: &Connection, row: AttemptRow) -> Result<Attempt, StoreError> {
    let target: Target =
        serde_json::from_str(&row.target).map_err(|e| StoreError::Corrupt(e.to_string()))?;

    let mut stmt =
        conn.prepare("SELECT record FROM evidence WHERE attempt_id = ?1 ORDER BY seq ASC")?;
    let evidence_rows = stmt.query_map(params![row.id], |r| r.get::<_, String>(0))?;
    let mut evidence = Vec::new();
    for record in evidence_rows {
        let json = record?;
        let ev: Evidence =
            serde_json::from_str(&json).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        evidence.push(ev);
    }

    Ok(Attempt {
        id: AttemptId::from_stored(row.id),
        intent_id: IntentId::from_stored(row.intent_id),
        target,
        started_at: Instant::from_millis(u64::try_from(row.started_at_ms).unwrap_or(0)),
        evidence,
    })
}

/// The `EvidenceKind` tag (`"requested"`, `"fence_acknowledged"`, ...) for
/// one [`Evidence`] entry, read back out of its own `Serialize` output
/// rather than duplicated in a second match here — so this can never drift
/// from the tag [`EvidenceKind`] itself actually produces.
fn kind_tag(evidence: &Evidence) -> Result<String, RecordError> {
    let value = serde_json::to_value(&evidence.kind)
        .map_err(|e| RecordError::new(format!("could not serialize evidence kind: {e}")))?;
    value
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| RecordError::new("evidence kind serialized without a \"kind\" tag"))
}

impl Recorder for SqliteRecorder {
    fn record_intent(&self, intent: &Intent) -> Result<(), RecordError> {
        intent
            .validate()
            .map_err(|e| RecordError::new(e.to_string()))?;
        let record = serde_json::to_string(intent)
            .map_err(|e| RecordError::new(format!("could not serialize intent: {e}")))?;
        let conn = self.lock();
        // `OR IGNORE`, not a plain INSERT: pipeline::execute calls this on
        // every attempt, including a fan-out that directs one Intent at
        // several Targets through several execute() calls — see
        // Recorder::record_intent's docs on idempotence. After an ignored
        // insert, verify that the existing content really is the same intent.
        conn.execute(
            "INSERT OR IGNORE INTO intents (id, origin, created_at_ms, record) VALUES (?1, ?2, ?3, ?4)",
            params![
                intent.id.as_str(),
                intent.origin.as_str(),
                stored_millis(intent.created_at)?,
                record,
            ],
        )
        .map_err(StoreError::from)?;
        let existing: String = conn
            .query_row(
                "SELECT record FROM intents WHERE id = ?1",
                [intent.id.as_str()],
                |row| row.get(0),
            )
            .map_err(StoreError::from)?;
        let existing: Intent = serde_json::from_str(&existing)
            .map_err(|e| RecordError::new(format!("could not read existing intent: {e}")))?;
        if existing != *intent {
            return Err(RecordError::new(
                "intent ID already records different content",
            ));
        }
        Ok(())
    }

    fn begin_attempt(&self, attempt: &Attempt) -> Result<(), RecordError> {
        let target = serde_json::to_string(&attempt.target)
            .map_err(|e| RecordError::new(format!("could not serialize target: {e}")))?;

        // The attempt row and its initial Requested evidence are ONE
        // transaction, under ONE lock hold. Two separate commits could
        // leave a durable attempt with no evidence at all — a record that
        // under-reports rather than over-reports, so it forges nothing,
        // but that still breaks the store's invariant that every persisted
        // begun attempt carries its Requested observation. Releasing the
        // lock between them was the worse half: a concurrent reader could
        // observe the attempt with an empty evidence list and compute an
        // assurance level from it.
        let mut conn = self.lock();
        let transaction = conn.transaction().map_err(StoreError::from)?;
        transaction
            .execute(
                "INSERT INTO attempts (id, intent_id, provider, started_at_ms, target) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    attempt.id.as_str(),
                    attempt.intent_id.as_str(),
                    attempt.target.provider.as_str(),
                    stored_millis(attempt.started_at)?,
                    target,
                ],
            )
            .map_err(StoreError::from)?;
        for entry in &attempt.evidence {
            insert_evidence(&transaction, &attempt.id, entry)?;
        }
        transaction.commit().map_err(StoreError::from)?;
        Ok(())
    }

    fn append_evidence(
        &self,
        attempt_id: &AttemptId,
        evidence: &Evidence,
    ) -> Result<(), RecordError> {
        let conn = self.lock();
        insert_evidence(&conn, attempt_id, evidence)
    }
}

/// Append one evidence row on an already-held connection.
///
/// Split out so [`Recorder::begin_attempt`] can write the attempt and its
/// initial evidence inside a single transaction without re-entering the
/// mutex it already holds.
fn insert_evidence(
    conn: &Connection,
    attempt_id: &AttemptId,
    evidence: &Evidence,
) -> Result<(), RecordError> {
    let kind = kind_tag(evidence)?;
    let record = serde_json::to_string(evidence)
        .map_err(|e| RecordError::new(format!("could not serialize evidence: {e}")))?;
    conn.execute(
        "INSERT INTO evidence (attempt_id, observed_at_ms, kind, record) VALUES (?1, ?2, ?3, ?4)",
        params![
            attempt_id.as_str(),
            stored_millis(evidence.observed_at)?,
            kind,
            record,
        ],
    )
    .map_err(StoreError::from)?;
    Ok(())
}

fn stored_millis(instant: Instant) -> Result<i64, RecordError> {
    // Check the JSON and indexed SQL representations against the same
    // supported range before either one can be written.
    serde_json::to_string(&instant)
        .map_err(|e| RecordError::new(format!("unrepresentable timestamp: {e}")))?;
    i64::try_from(instant.as_millis())
        .map_err(|e| RecordError::new(format!("unrepresentable timestamp: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use radis_evidence_core::{EvidenceKind, Observation, Origin, Provider, ProviderLevel};

    fn intent() -> Intent {
        Intent::new(
            Origin::parse("https://shop.example").unwrap(),
            vec!["product:42".into()],
        )
        .unwrap()
    }

    fn begun(store: &SqliteRecorder, intent: &Intent) -> Attempt {
        let attempt =
            Attempt::new(intent, Target::new(Provider::Radis, "https://edge.example")).unwrap();
        store.record_intent(intent).unwrap();
        store.begin_attempt(&attempt).unwrap();
        attempt
    }

    #[test]
    fn new_provider_identities_survive_reopen_without_becoming_fence_evidence() {
        let intent = intent();
        let path =
            std::env::temp_dir().join(format!("radis-provider-{}.sqlite3", intent.id.as_str()));
        let mut expected = Vec::new();
        {
            let store = SqliteRecorder::open(&path).unwrap();
            store.record_intent(&intent).unwrap();
            for (name, locator) in [
                ("bunny", "pull-zone:123"),
                ("myra", "domain:456"),
                ("custom", "https://purger.example/invalidate"),
                ("cloudflare", "zone:legacy"),
            ] {
                // Deserialize caller/old-store wire identities rather than only round-tripping enum values.
                let target: Target = serde_json::from_value(
                    serde_json::json!({"provider": name, "locator": locator}),
                )
                .unwrap();
                let mut attempt = Attempt::new(&intent, target.clone()).unwrap();
                store.begin_attempt(&attempt).unwrap();
                attempt.record(EvidenceKind::Accepted {
                    detail: Some("test provider receipt".into()),
                });
                store
                    .append_evidence(&attempt.id, attempt.evidence.last().unwrap())
                    .unwrap();
                expected.push((attempt.id, name, locator));
            }
        }
        let store = SqliteRecorder::open(&path).unwrap();
        for (id, name, locator) in expected {
            let attempt = store.attempt_by_id(&id).unwrap().unwrap();
            assert_eq!(
                serde_json::to_value(&attempt.target).unwrap(),
                serde_json::json!({"provider": name, "locator": locator})
            );
            assert_eq!(
                attempt.assurance().provider_level(),
                Some(ProviderLevel::Accepted)
            );
            assert!(!attempt.assurance().observed_afterwards());
        }
        assert!(
            serde_json::from_str::<Target>(r#"{"provider":"unrecognized","locator":"x"}"#).is_err()
        );
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn begin_then_read_back_round_trips_the_requested_entry() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        let attempt = begun(&store, &intent());

        let back = store.recent(10).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].id, attempt.id);
        assert_eq!(
            back[0].evidence,
            vec![Evidence {
                observed_at: attempt.started_at,
                kind: EvidenceKind::Requested,
            }]
        );
        assert_eq!(
            back[0].assurance().provider_level(),
            Some(ProviderLevel::Requested)
        );
    }

    #[test]
    fn out_of_range_timestamps_never_become_successful_epoch_records() {
        use radis_evidence_core::{Adapter, AdapterError, PipelineError, pipeline};
        struct BadTimestamp;
        impl Adapter for BadTimestamp {
            fn provider(&self) -> Provider {
                Provider::Radis
            }
            fn validate(&self, _: &Intent, _: &Target) -> Result<(), AdapterError> {
                Ok(())
            }
            fn call(&self, _: &Intent, _: &Target, attempt: &mut Attempt) {
                attempt.evidence.push(Evidence {
                    observed_at: Instant::from_millis(u64::MAX),
                    kind: EvidenceKind::Accepted { detail: None },
                });
            }
        }
        let store = SqliteRecorder::open_in_memory().unwrap();
        let intent = intent();
        let target = Target::new(Provider::Radis, "https://edge.example");
        assert!(matches!(
            pipeline::execute(&BadTimestamp, &store, &intent, &target),
            Err(PipelineError::Record(_))
        ));
        let back = store.recent(10).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].evidence.len(), 1, "only Requested is durable");
        assert!(matches!(back[0].evidence[0].kind, EvidenceKind::Requested));

        let mut invalid_intent = intent.clone();
        invalid_intent.created_at = Instant::from_millis(u64::MAX);
        assert!(store.record_intent(&invalid_intent).is_err());
        let mut invalid_attempt = Attempt::new(&intent, target).unwrap();
        invalid_attempt.started_at = Instant::from_millis(u64::MAX);
        assert!(store.begin_attempt(&invalid_attempt).is_err());
        assert_eq!(
            store.recent(10).unwrap().len(),
            1,
            "failed begin rolls back"
        );
    }

    #[test]
    fn evidence_observed_minutes_later_can_be_appended_after_the_initial_commit() {
        // The scenario the append-only redesign exists for: a provider's
        // own audit-log record, and an independently observed
        // afterwards-check, both arrive strictly after the attempt was
        // first begun and durably committed — and neither requires
        // touching the row already on file.
        let store = SqliteRecorder::open_in_memory().unwrap();
        let attempt = begun(&store, &intent());

        store
            .append_evidence(
                &attempt.id,
                &Evidence::now(EvidenceKind::Accepted {
                    detail: Some("202 queued".into()),
                }),
            )
            .unwrap();
        store
            .append_evidence(
                &attempt.id,
                &Evidence::now(EvidenceKind::ProviderRecorded {
                    detail: Some("audit-log entry req-abc123".into()),
                }),
            )
            .unwrap();
        store
            .append_evidence(
                &attempt.id,
                &Evidence::now(EvidenceKind::ObservedAfterwards(Observation {
                    what: "GET returned a fresh ETag".into(),
                    detail: None,
                })),
            )
            .unwrap();

        let back = store.attempt_by_id(&attempt.id).unwrap().unwrap();
        assert_eq!(back.evidence.len(), 4, "Requested plus the three appends");
        assert_eq!(
            back.assurance().provider_level(),
            Some(ProviderLevel::ProviderRecorded)
        );
        assert!(back.assurance().observed_afterwards());
    }

    #[test]
    fn foreign_keys_are_actually_enforced_not_merely_declared() {
        // SQLite defaults foreign_keys to OFF per connection, so a schema
        // that declares them and a connection that does not enable them
        // looks relational and enforces nothing. Prove the pragma is on by
        // trying to write evidence for an attempt that does not exist.
        let store = SqliteRecorder::open_in_memory().unwrap();
        let intent = intent();
        store.record_intent(&intent).unwrap();
        // Built but deliberately never begun, so its id names no row.
        let orphan = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        assert!(
            store
                .append_evidence(&orphan.id, &Evidence::now(EvidenceKind::Requested))
                .is_err(),
            "evidence for a nonexistent attempt must be refused by the database"
        );
    }

    #[test]
    fn a_begun_attempt_always_carries_its_requested_evidence() {
        // The store invariant: there is no such thing as a persisted
        // attempt with no evidence. What makes this hold across a crash is
        // that begin_attempt writes the attempt row and its initial
        // evidence in one transaction — this test pins the invariant, not
        // the crash behaviour, which cannot be exercised in-process.
        let store = SqliteRecorder::open_in_memory().unwrap();
        let intent = intent();
        store.record_intent(&intent).unwrap();
        for endpoint in ["https://a.example", "https://b.example"] {
            let attempt = Attempt::new(&intent, Target::new(Provider::Radis, endpoint)).unwrap();
            store.begin_attempt(&attempt).unwrap();
        }

        let conn = store.lock();
        let childless: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM attempts a \
                 WHERE NOT EXISTS (SELECT 1 FROM evidence e WHERE e.attempt_id = a.id)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(childless, 0, "every begun attempt must carry evidence");
    }

    #[test]
    fn beginning_the_same_attempt_id_twice_is_rejected_not_silently_overwritten() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        let intent = intent();
        // The intent must exist first: an attempt now carries a real
        // foreign key to it, so beginning one for an unrecorded intent is
        // an orphan the store refuses. pipeline::execute already records
        // the intent before every attempt.
        store.record_intent(&intent).unwrap();
        let attempt = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        store.begin_attempt(&attempt).unwrap();
        assert!(
            store.begin_attempt(&attempt).is_err(),
            "duplicate attempt ids must not begin twice"
        );
        assert_eq!(store.count().unwrap(), 1);
    }

    #[test]
    fn recording_the_same_intent_twice_is_tolerated_for_fan_out_attempts() {
        // record_intent must be idempotent: pipeline::execute calls it on
        // every attempt, including a fan-out of one Intent across several
        // Targets, each its own execute() call.
        let store = SqliteRecorder::open_in_memory().unwrap();
        let shared = intent();
        store.record_intent(&shared).unwrap();
        store.record_intent(&shared).unwrap();

        let a1 = Attempt::new(
            &shared,
            Target::new(Provider::Radis, "https://edge-1.example"),
        )
        .unwrap();
        let a2 = Attempt::new(&shared, Target::new(Provider::Cloudflare, "zone-123")).unwrap();
        store.begin_attempt(&a1).unwrap();
        store.begin_attempt(&a2).unwrap();

        assert_eq!(store.attempts_for_intent(&shared.id).unwrap().len(), 2);
        assert_eq!(
            store.intent_by_id(&shared.id).unwrap().unwrap().id,
            shared.id
        );
    }

    #[test]
    fn a_failed_attempt_is_recorded_not_dropped() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        let attempt = begun(&store, &intent());
        store
            .append_evidence(
                &attempt.id,
                &Evidence::now(EvidenceKind::AttemptFailed {
                    detail: "connection refused".into(),
                }),
            )
            .unwrap();

        let back = store.recent(10).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(
            back[0].assurance().provider_level(),
            Some(ProviderLevel::Requested)
        );
    }

    #[test]
    fn recent_returns_newest_first() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        let older = begun(&store, &intent());
        std::thread::sleep(std::time::Duration::from_millis(2));
        let newer = begun(&store, &intent());

        let back = store.recent(10).unwrap();
        assert_eq!(back[0].id, newer.id);
        assert_eq!(back[1].id, older.id);
    }

    #[test]
    fn attempts_for_intent_returns_only_that_intents_chronology_oldest_first() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        let a = intent();
        let b = intent();
        let a1 = begun(&store, &a);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let a2 = begun(&store, &a);
        let _b1 = begun(&store, &b);

        let for_a = store.attempts_for_intent(&a.id).unwrap();
        assert_eq!(for_a.len(), 2);
        assert_eq!(for_a[0].id, a1.id);
        assert_eq!(for_a[1].id, a2.id);
    }

    #[test]
    fn attempt_by_id_returns_none_for_an_attempt_never_begun() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        let never = Attempt::new(
            &intent(),
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        assert!(store.attempt_by_id(&never.id).unwrap().is_none());
    }

    #[test]
    fn assurance_is_never_stored_only_ever_recomputed_from_joined_evidence_rows() {
        // The property that must not weaken: nothing in this schema
        // caches a ProviderLevel or an observed_afterwards flag anywhere.
        // Reading an attempt back always means joining its evidence rows
        // and calling Assurance::from_evidence fresh — proved here by
        // computing it two independent ways from what recent() hands
        // back and checking they agree, exactly the way an outside caller
        // (with no access to this crate's internals) would have to.
        let store = SqliteRecorder::open_in_memory().unwrap();
        let attempt = begun(&store, &intent());
        store
            .append_evidence(
                &attempt.id,
                &Evidence::now(EvidenceKind::FenceAcknowledged {
                    detail: Some("204".into()),
                }),
            )
            .unwrap();

        let back = store.recent(10).unwrap();
        let from_field = back[0].assurance();
        let recomputed = radis_evidence_core::Assurance::from_evidence(&back[0].evidence);
        assert_eq!(from_field, recomputed);
        assert_eq!(
            from_field.provider_level(),
            Some(ProviderLevel::FenceAcknowledged)
        );
    }

    #[test]
    fn count_reflects_the_number_of_begun_attempts() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        assert_eq!(store.count().unwrap(), 0);
        begun(&store, &intent());
        begun(&store, &intent());
        assert_eq!(store.count().unwrap(), 2);
    }
    #[test]
    fn duplicate_intent_id_requires_identical_content() {
        let store = SqliteRecorder::open_in_memory().unwrap();
        let original = intent();
        store.record_intent(&original).unwrap();
        store.record_intent(&original).unwrap();
        let mut changed = original.clone();
        changed.groups = vec!["other".into()];
        assert!(store.record_intent(&changed).is_err());
        assert_eq!(store.intent_by_id(&original.id).unwrap().unwrap(), original);
        changed.groups.clear();
        assert!(store.record_intent(&changed).is_err());
    }
}
