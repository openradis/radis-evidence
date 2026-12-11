//! What each subcommand actually does: wire the parsed arguments to
//! `radis_evidence_core`, `radis_evidence_store`, and
//! `radis_evidence_adapter_radis`, and hand back JSON for [`crate::main`]
//! to print.
//!
//! Nothing in this module invents assurance semantics: every subcommand
//! either calls `radis_evidence_core::pipeline::execute` (which is the
//! same ordering law any other caller of this workspace gets) or reads
//! back exactly what a `Recorder` already durably holds. See
//! `crate::render` for how a reader is shown *which* evidence produced the
//! computed assurance — that is presentation, not new computation.

use std::time::Duration;

use radis_evidence_adapter_radis::RadisAdapter;
use radis_evidence_core::{
    Attempt, AttemptId, Evidence, EvidenceKind, Intent, Observation, Origin, Provider, Recorder,
    Target, pipeline,
};
use radis_evidence_store::SqliteRecorder;
use serde_json::Value;

use crate::cli::{ObserveArgs, RecentArgs, RecordArgs, ShowArgs};
use crate::render::{attempt_json, attempts_json};

/// Why a subcommand could not complete. Always printed to stderr as a
/// single readable line; the process then exits non-zero.
pub(crate) struct CommandError(pub(crate) String);

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<radis_evidence_store::StoreError> for CommandError {
    fn from(e: radis_evidence_store::StoreError) -> Self {
        Self(e.to_string())
    }
}

impl From<radis_evidence_core::RecordError> for CommandError {
    fn from(e: radis_evidence_core::RecordError) -> Self {
        Self(e.to_string())
    }
}

/// `record`: form an [`Intent`], dispatch it through the requested
/// adapter, and durably record the resulting attempt — via
/// [`pipeline::execute`], the same ordering law every other embedder of
/// this workspace gets, not a CLI-specific shortcut.
pub(crate) fn record(args: RecordArgs) -> Result<Value, CommandError> {
    let store = SqliteRecorder::open(&args.db)?;

    let origin = Origin::parse(&args.origin)
        .map_err(|e| CommandError(format!("--origin {:?}: {e}", args.origin)))?;
    let intent = Intent::new(origin, args.groups)
        .map_err(|e| CommandError(format!("could not form intent: {e}")))?;

    let provider = parse_provider(&args.provider)?;
    let target = Target::new(provider, args.locator);

    match provider {
        Provider::Radis => {
            let mut adapter = match &args.token {
                Some(token) => RadisAdapter::with_token(token.clone()),
                None => RadisAdapter::without_auth(),
            };
            if let Some(ms) = args.timeout_ms {
                adapter = adapter.with_timeout(Duration::from_millis(ms));
            }
            let attempt = pipeline::execute(&adapter, &store, &intent, &target)
                .map_err(|e| CommandError(e.to_string()))?;
            Ok(attempt_json(Some(&intent), &attempt))
        }
        other => Err(CommandError(format!(
            "no adapter for provider {other:?} is wired into this CLI; this workspace carries \
             no vendor CDN HTTP client at all (see adapters/radis-vendor) — only \"radis\" can \
             be dispatched directly here"
        ))),
    }
}

/// `observe`: append an independent [`EvidenceKind::ObservedAfterwards`]
/// entry to an attempt already on file, then show the attempt exactly as
/// `show` would — proving, by construction, that this later evidence
/// landed without touching anything recorded earlier.
pub(crate) fn observe(args: ObserveArgs) -> Result<Value, CommandError> {
    let store = SqliteRecorder::open(&args.db)?;
    let attempt_id = AttemptId::from_stored(args.attempt_id);

    let existing = store
        .attempt_by_id(&attempt_id)?
        .ok_or_else(|| CommandError(format!("no such attempt: {}", attempt_id.as_str())))?;

    let evidence = Evidence::now(EvidenceKind::ObservedAfterwards(Observation {
        what: args.what,
        detail: args.detail,
    }));
    store.append_evidence(&attempt_id, &evidence)?;

    let intent = store.intent_by_id(&existing.intent_id)?;
    let updated = store.attempt_by_id(&attempt_id)?.ok_or_else(|| {
        CommandError("attempt vanished immediately after being appended to".to_string())
    })?;
    Ok(attempt_json(intent.as_ref(), &updated))
}

/// `show`: print one attempt, its intent, and its full evidence chain,
/// with the computed assurance and exactly which evidence produced it.
pub(crate) fn show(args: ShowArgs) -> Result<Value, CommandError> {
    let store = SqliteRecorder::open(&args.db)?;
    let attempt_id = AttemptId::from_stored(args.attempt_id);

    let attempt = store
        .attempt_by_id(&attempt_id)?
        .ok_or_else(|| CommandError(format!("no such attempt: {}", attempt_id.as_str())))?;
    let intent = store.intent_by_id(&attempt.intent_id)?;
    Ok(attempt_json(intent.as_ref(), &attempt))
}

/// `recent`: the last `limit` attempts, newest first, each with its
/// intent (if known) and full evidence chain.
pub(crate) fn recent(args: RecentArgs) -> Result<Value, CommandError> {
    let store = SqliteRecorder::open(&args.db)?;
    let attempts = store.recent(args.limit)?;

    let mut rows: Vec<(Option<Intent>, Attempt)> = Vec::with_capacity(attempts.len());
    for attempt in attempts {
        let intent = store.intent_by_id(&attempt.intent_id)?;
        rows.push((intent, attempt));
    }
    Ok(attempts_json(&rows))
}

fn parse_provider(name: &str) -> Result<Provider, CommandError> {
    match name {
        "radis" => Ok(Provider::Radis),
        "cloudflare" => Ok(Provider::Cloudflare),
        "fastly" => Ok(Provider::Fastly),
        "cloudfront" => Ok(Provider::Cloudfront),
        "akamai" => Ok(Provider::Akamai),
        "bunny" => Ok(Provider::Bunny),
        "myra" => Ok(Provider::Myra),
        "custom" => Ok(Provider::Custom),
        other => Err(CommandError(format!(
            "unknown --provider {other:?}; expected one of: radis, cloudflare, fastly, \
             cloudfront, akamai, bunny, myra, custom"
        ))),
    }
}
