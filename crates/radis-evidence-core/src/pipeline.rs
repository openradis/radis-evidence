//! [`execute`]: the ordering law, generalized from an earlier
//! prototype into something provider-neutral, and made precise now that
//! [`Recorder`] records one append at a time instead of one snapshot.
//!
//! The prototype's law was: forward downstream, then durably commit the
//! receipt, then — only then — answer the caller's request. A crash
//! between the downstream fence and the commit lost the receipt, not the
//! fence; the caller's own outbox saw no acknowledgment and retried,
//! preserving the invalidation intent. Repeated invalidation is
//! logically idempotent, but can invalidate intervening refills and costs
//! another delivery. **A receipt could under-report reality; it could never
//! over-report it.**
//!
//! [`execute`] keeps that shape but makes it exact about *when* each fact
//! becomes durable:
//!
//! 1. [`Adapter::validate`] — decide whether an attempt can even begin, with
//!    nothing recorded yet. Reject a misrouted target or an unencodable
//!    intent here, before any `Attempt` exists.
//! 2. [`Attempt::new`] — construct the attempt in memory, which immediately
//!    records its [`EvidenceKind::Requested`](crate::EvidenceKind::Requested)
//!    entry.
//! 3. [`Recorder::record_intent`] then [`Recorder::begin_attempt`] — durably
//!    write the intent (idempotently) and the attempt's identity plus that
//!    `Requested` entry. **Still before any provider call.**
//! 4. [`Adapter::call`] — make the one provider call this attempt consists
//!    of, appending whatever was observed to the in-memory `Attempt`.
//! 5. [`Recorder::append_evidence`] — durably write each entry step 4
//!    appended.
//! 6. Return the attempt.
//!
//! A crash between step 3 and step 5 leaves exactly one thing on file: a
//! `Requested` entry, meaning *this process had decided to dispatch this
//! operation* — nothing about whether the provider ever saw it. That is a
//! narrower claim than earlier drafts of this taxonomy made (see
//! [`crate::assurance::ProviderLevel::Requested`]'s docs for the claim
//! itself), and it is exact: it is what step 3 durably wrote, no more.
//! Everything this function's caller is entitled to conclude from
//! `Ok(attempt)` is exactly: *this attempt was made, whatever it produced
//! is durably recorded, and `attempt` describes what was recorded.*
//! Nothing here says the attempt reached any particular
//! [`Assurance`](crate::Assurance) — only that whatever it did reach is now
//! on file.

use crate::adapter::{Adapter, AdapterError};
use crate::attempt::Attempt;
use crate::intent::Intent;
use crate::recorder::{RecordError, Recorder};
use crate::target::Target;

/// Attempt `intent` against `target` through `adapter`, durably recording
/// each step — in the six-step order these module docs describe — before
/// moving to the next.
///
/// # Errors
///
/// [`PipelineError::Adapter`] if [`Adapter::validate`] refuses the attempt,
/// or if an id could not be generated for it — in both cases nothing was
/// recorded, because nothing exists yet to record.
/// [`PipelineError::Record`] if the intent, the attempt's `Requested`
/// entry, or any evidence [`Adapter::call`] produced could not be durably
/// committed. A caller must not treat as recorded anything past the last
/// step that actually returned `Ok`.
/// [`PipelineError::InvalidAdapterOutput`] if the adapter changed the
/// begun identity or existing evidence; the provider may have acted, but
/// only the initial record is accepted. Recorders and adapters are trusted
/// implementations: this check cannot establish that an observation is true.
pub fn execute<A: Adapter, R: Recorder>(
    adapter: &A,
    recorder: &R,
    intent: &Intent,
    target: &Target,
) -> Result<Attempt, PipelineError> {
    intent.validate().map_err(|e| AdapterError::InvalidIntent {
        reason: e.to_string(),
    })?;
    adapter.validate(intent, target)?;

    let mut attempt = Attempt::new(intent, target.clone()).map_err(AdapterError::from)?;
    recorder.record_intent(intent)?;
    recorder.begin_attempt(&attempt)?;

    let begun = attempt.clone();
    adapter.call(intent, target, &mut attempt);
    if attempt.id != begun.id
        || attempt.intent_id != begun.intent_id
        || attempt.target != begun.target
        || attempt.started_at != begun.started_at
        || !attempt.evidence.starts_with(&begun.evidence)
    {
        return Err(PipelineError::InvalidAdapterOutput);
    }
    for evidence in &attempt.evidence[begun.evidence.len()..] {
        recorder.append_evidence(&attempt.id, evidence)?;
    }

    Ok(attempt)
}

/// Why [`execute`] did not return a fully recorded [`Attempt`].
#[derive(Debug)]
pub enum PipelineError {
    /// No attempt could even begin. See [`AdapterError`] — nothing was
    /// recorded, because nothing happened yet to record.
    Adapter(AdapterError),
    /// Some part of the record — the intent, the attempt's `Requested`
    /// entry, or a later evidence entry — could not be durably committed.
    /// The failed write's durability is unknown; an error does not prove
    /// it is absent. Later steps were not attempted. A whole-intent retry
    /// can repeat provider work and invalidate intervening refills.
    Record(RecordError),
    /// The adapter changed the begun identity or existing evidence. Its
    /// provider call may already have happened, but its output was not
    /// appended. The initial Requested record remains durable.
    InvalidAdapterOutput,
}

impl std::fmt::Display for PipelineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Adapter(e) => write!(f, "{e}"),
            Self::Record(e) => write!(f, "{e}"),
            Self::InvalidAdapterOutput => write!(
                f,
                "adapter changed the begun attempt or its existing evidence"
            ),
        }
    }
}

impl std::error::Error for PipelineError {}

impl From<AdapterError> for PipelineError {
    fn from(e: AdapterError) -> Self {
        Self::Adapter(e)
    }
}

impl From<RecordError> for PipelineError {
    fn from(e: RecordError) -> Self {
        Self::Record(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assurance::ProviderLevel;
    use crate::evidence::{Evidence, EvidenceKind};
    use crate::id::AttemptId;
    use crate::origin::Origin;
    use crate::target::Provider;
    use std::sync::Mutex;

    fn intent() -> Intent {
        Intent::new(
            Origin::parse("https://shop.example").unwrap(),
            vec!["product:42".into()],
        )
        .unwrap()
    }

    struct StubAdapter {
        provider: Provider,
        kind: Option<EvidenceKind>,
    }

    impl Adapter for StubAdapter {
        fn provider(&self) -> Provider {
            self.provider
        }

        fn validate(&self, _intent: &Intent, target: &Target) -> Result<(), AdapterError> {
            if target.provider != self.provider {
                return Err(AdapterError::WrongTarget {
                    expected: self.provider,
                    got: target.provider,
                });
            }
            Ok(())
        }

        fn call(&self, _intent: &Intent, _target: &Target, attempt: &mut Attempt) {
            if let Some(kind) = self.kind.clone() {
                attempt.record(kind);
            }
        }
    }

    #[derive(Default)]
    struct RememberingRecorder {
        intents: Mutex<Vec<Intent>>,
        begun: Mutex<Vec<Attempt>>,
        appended: Mutex<Vec<(AttemptId, Evidence)>>,
    }

    impl Recorder for RememberingRecorder {
        fn record_intent(&self, intent: &Intent) -> Result<(), RecordError> {
            self.intents
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(intent.clone());
            Ok(())
        }

        fn begin_attempt(&self, attempt: &Attempt) -> Result<(), RecordError> {
            self.begun
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(attempt.clone());
            Ok(())
        }

        fn append_evidence(
            &self,
            attempt_id: &AttemptId,
            evidence: &Evidence,
        ) -> Result<(), RecordError> {
            self.appended
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((attempt_id.clone(), evidence.clone()));
            Ok(())
        }
    }

    struct RefusingRecorder;

    impl Recorder for RefusingRecorder {
        fn record_intent(&self, _intent: &Intent) -> Result<(), RecordError> {
            Ok(())
        }

        fn begin_attempt(&self, _attempt: &Attempt) -> Result<(), RecordError> {
            Err(RecordError::new("disk full"))
        }

        fn append_evidence(
            &self,
            _attempt_id: &AttemptId,
            _evidence: &Evidence,
        ) -> Result<(), RecordError> {
            Err(RecordError::new("disk full"))
        }
    }

    #[test]
    fn a_successful_attempt_is_begun_and_its_evidence_appended_before_execute_returns() {
        let intent = intent();
        let target = Target::new(Provider::Radis, "https://edge.example");
        let adapter = StubAdapter {
            provider: Provider::Radis,
            kind: Some(EvidenceKind::FenceAcknowledged {
                detail: Some("204".into()),
            }),
        };
        let recorder = RememberingRecorder::default();

        let attempt = execute(&adapter, &recorder, &intent, &target).unwrap();

        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::FenceAcknowledged)
        );
        let begun = recorder.begun.lock().unwrap();
        assert_eq!(begun.len(), 1);
        assert_eq!(begun[0].id, attempt.id);
        // begin_attempt must see only the Requested entry — the provider
        // call has not happened yet at that point.
        assert_eq!(begun[0].evidence.len(), 1);
        assert_eq!(begun[0].evidence[0].kind, EvidenceKind::Requested);

        let appended = recorder.appended.lock().unwrap();
        assert_eq!(appended.len(), 1);
        assert_eq!(appended[0].0, attempt.id);
        assert_eq!(
            appended[0].1.kind,
            EvidenceKind::FenceAcknowledged {
                detail: Some("204".into())
            }
        );
    }

    #[test]
    fn the_requested_entry_is_durable_before_any_provider_call_is_made() {
        // The load-bearing property behind the ordering-law rewrite: a
        // Recorder that fails on the *evidence* append (modeling a crash
        // after the provider call but before that evidence is durable)
        // still has the Requested entry on file from begin_attempt, which
        // happened strictly earlier and independently succeeded.
        struct FailsAfterBegin {
            begun: Mutex<Vec<Attempt>>,
        }
        impl Recorder for FailsAfterBegin {
            fn record_intent(&self, _intent: &Intent) -> Result<(), RecordError> {
                Ok(())
            }
            fn begin_attempt(&self, attempt: &Attempt) -> Result<(), RecordError> {
                self.begun
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(attempt.clone());
                Ok(())
            }
            fn append_evidence(
                &self,
                _attempt_id: &AttemptId,
                _evidence: &Evidence,
            ) -> Result<(), RecordError> {
                Err(RecordError::new("crashed before this evidence landed"))
            }
        }

        let intent = intent();
        let target = Target::new(Provider::Radis, "https://edge.example");
        let adapter = StubAdapter {
            provider: Provider::Radis,
            kind: Some(EvidenceKind::FenceAcknowledged {
                detail: Some("204".into()),
            }),
        };
        let recorder = FailsAfterBegin {
            begun: Mutex::new(Vec::new()),
        };

        let result = execute(&adapter, &recorder, &intent, &target);
        assert!(matches!(result, Err(PipelineError::Record(_))));

        let begun = recorder.begun.lock().unwrap();
        assert_eq!(begun.len(), 1, "Requested was durably begun regardless");
        assert_eq!(begun[0].evidence[0].kind, EvidenceKind::Requested);
    }

    #[test]
    fn a_recorder_failure_is_reported_even_though_the_attempt_itself_succeeded() {
        // The load-bearing property: whatever the adapter observed is
        // irrelevant to the caller if it did not survive being durably
        // recorded. This is "under-report, never over-report" made
        // concrete.
        let intent = intent();
        let target = Target::new(Provider::Radis, "https://edge.example");
        let adapter = StubAdapter {
            provider: Provider::Radis,
            kind: Some(EvidenceKind::FenceAcknowledged {
                detail: Some("204".into()),
            }),
        };
        let recorder = RefusingRecorder;

        let result = execute(&adapter, &recorder, &intent, &target);
        assert!(matches!(result, Err(PipelineError::Record(_))));
    }

    #[test]
    fn a_misrouted_target_never_reaches_the_recorder() {
        let intent = intent();
        let target = Target::new(Provider::Fastly, "zone-123");
        let adapter = StubAdapter {
            provider: Provider::Radis,
            kind: None,
        };
        let recorder = RememberingRecorder::default();

        let result = execute(&adapter, &recorder, &intent, &target);
        assert!(matches!(
            result,
            Err(PipelineError::Adapter(AdapterError::WrongTarget { .. }))
        ));
        assert!(recorder.intents.lock().unwrap().is_empty());
        assert!(recorder.begun.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failed_delivery_attempt_is_still_recorded() {
        // Mirrors the prototype's "a failed attempt is worth recording"
        // behavior: AttemptFailed evidence is still a successful Attempt
        // from execute's point of view, and still gets appended.
        let intent = intent();
        let target = Target::new(Provider::Radis, "https://edge.example");
        let adapter = StubAdapter {
            provider: Provider::Radis,
            kind: Some(EvidenceKind::AttemptFailed {
                detail: "connection refused".into(),
            }),
        };
        let recorder = RememberingRecorder::default();

        let attempt = execute(&adapter, &recorder, &intent, &target).unwrap();
        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::Requested)
        );
        assert_eq!(recorder.appended.lock().unwrap().len(), 1);
    }

    #[test]
    fn record_intent_is_called_on_every_attempt_so_a_recorder_must_tolerate_repeats() {
        // A fan-out caller directs the same Intent at several Targets
        // through several execute() calls; record_intent runs each time.
        let intent = intent();
        let adapter = StubAdapter {
            provider: Provider::Radis,
            kind: Some(EvidenceKind::Accepted { detail: None }),
        };
        let recorder = RememberingRecorder::default();

        execute(
            &adapter,
            &recorder,
            &intent,
            &Target::new(Provider::Radis, "https://edge-1.example"),
        )
        .unwrap();
        execute(
            &adapter,
            &recorder,
            &intent,
            &Target::new(Provider::Radis, "https://edge-2.example"),
        )
        .unwrap();

        assert_eq!(recorder.intents.lock().unwrap().len(), 2);
        assert_eq!(recorder.begun.lock().unwrap().len(), 2);
    }
    #[test]
    fn adapter_cannot_rewrite_the_durable_prefix_or_identity() {
        struct Mutates(u8);
        impl Adapter for Mutates {
            fn provider(&self) -> Provider {
                Provider::Radis
            }
            fn validate(&self, _: &Intent, _: &Target) -> Result<(), AdapterError> {
                Ok(())
            }
            fn call(&self, _: &Intent, _: &Target, attempt: &mut Attempt) {
                match self.0 {
                    0 => attempt.evidence.clear(),
                    1 => {
                        attempt.evidence[0].kind = EvidenceKind::FenceAcknowledged { detail: None }
                    }
                    2 => attempt.id = AttemptId::from_stored("different".into()),
                    3 => attempt.intent_id = crate::IntentId::from_stored("different".into()),
                    4 => attempt.target = Target::new(Provider::Fastly, "other"),
                    _ => attempt.started_at = crate::time::Instant::from_millis(0),
                }
            }
        }
        for mutation in 0..6 {
            let recorder = RememberingRecorder::default();
            let result = execute(
                &Mutates(mutation),
                &recorder,
                &intent(),
                &Target::new(Provider::Radis, "https://edge.example"),
            );
            assert!(
                matches!(result, Err(PipelineError::InvalidAdapterOutput)),
                "mutation {mutation}"
            );
            let begun = recorder.begun.lock().unwrap();
            assert_eq!(begun.len(), 1);
            assert_eq!(
                begun[0].assurance().provider_level(),
                Some(ProviderLevel::Requested)
            );
            assert!(recorder.appended.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn mutated_invalid_intent_is_rejected_before_any_record_or_adapter_call() {
        let mut invalid = intent();
        invalid.groups.clear();
        let recorder = RememberingRecorder::default();
        let adapter = StubAdapter {
            provider: Provider::Radis,
            kind: None,
        };
        assert!(matches!(
            execute(
                &adapter,
                &recorder,
                &invalid,
                &Target::new(Provider::Radis, "https://edge.example")
            ),
            Err(PipelineError::Adapter(AdapterError::InvalidIntent { .. }))
        ));
        assert!(recorder.intents.lock().unwrap().is_empty());
        assert!(recorder.begun.lock().unwrap().is_empty());
    }
}
