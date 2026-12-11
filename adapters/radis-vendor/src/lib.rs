//! `radis-evidence-adapter-radis-vendor`: honest translation from
//! `radis-vendor`'s outcome types into `radis-evidence` [`Evidence`](radis_evidence_core::Evidence).
//!
//! # Why this crate has no vendor HTTP client
//!
//! `radis-vendor` is the sibling project that already owns every vendor
//! CDN's control-plane API — Cloudflare, Fastly, CloudFront, Akamai, Bunny, Myra, and an
//! operator-configured `custom` endpoint. This crate does not reimplement
//! any of that, and never will: it consumes `radis-vendor-core`'s
//! [`PurgeOutcome`] and [`ConfirmedPurgeOutcome`] — the types a
//! `radis_vendor_core::VendorAdapter` already returned after actually
//! talking to a vendor — and maps each variant onto the [`EvidenceKind`]
//! it honestly supports. If you are looking for the code that calls
//! Cloudflare's or Fastly's purge API, it is not here; it is in
//! `radis-vendor`.
//!
//! # How a caller wires this in
//!
//! This crate cannot implement `radis_evidence_core::Adapter`: that trait's
//! `call` half is where the provider call happens, and the provider call
//! here already happened, elsewhere, before this crate ever sees an
//! outcome. Instead, a caller preserves the same ordering law
//! `radis_evidence_core::pipeline::execute` enforces — intent recorded,
//! attempt durably begun with `Requested`, *then* the provider call, then
//! the resulting evidence durably appended — by hand:
//!
//! ```ignore
//! recorder.record_intent(&intent)?;
//! let mut attempt = Attempt::new(&intent, target)?;   // Requested, in memory
//! recorder.begin_attempt(&attempt)?;                  // Requested, durable — before the call
//! let outcome = vendor_adapter.purge(request).await;  // the real radis-vendor call
//! radis_evidence_adapter_radis_vendor::record_purge_outcome(&mut attempt, &outcome);
//! let latest = attempt.evidence.last().expect("record_purge_outcome always appends");
//! recorder.append_evidence(&attempt.id, latest)?;     // durable, only after the call
//! ```
//!
//! # The one honesty rule this crate exists to enforce
//!
//! [`PurgeOutcome::AcceptedOperatorClaimedSynchronous`] is **not** the same
//! fact as [`ConfirmedPurgeOutcome::Confirmed`], even though both describe
//! a vendor purge an operator believes finished synchronously. The former
//! is an operator's own configuration claim about an endpoint this
//! software cannot independently verify (see `radis-vendor-core`'s docs on
//! the `custom` adapter); the latter is this software directly observing
//! the vendor's own completion signal. Both map to [`EvidenceKind`]
//! variants that carry a `detail` string, and it would be trivial —
//! silently wrong — to fold the two into the same
//! [`ProviderLevel::ProviderCompleted`](radis_evidence_core::ProviderLevel::ProviderCompleted).
//! This crate refuses to: [`evidence_from_purge_outcome`] maps
//! `AcceptedOperatorClaimedSynchronous` to
//! [`EvidenceKind::Accepted`]
//! — the same [`ProviderLevel::Accepted`](radis_evidence_core::ProviderLevel::Accepted)
//! as an ordinary `Accepted` outcome — with a `detail` string that says,
//! in words, that the stronger claim is an operator declaration and was
//! never observed. Only [`ConfirmedPurgeOutcome::Confirmed`], which only a
//! `ConfirmingVendorAdapter` can construct after directly observing the
//! vendor's own signal, reaches
//! [`ProviderLevel::ProviderCompleted`](radis_evidence_core::ProviderLevel::ProviderCompleted)
//! here — see [`evidence_from_confirmed_purge_outcome`].
//!
//! # The mapping, in full
//!
//! | `radis-vendor-core` outcome | `EvidenceKind` recorded | `ProviderLevel` reached |
//! | --- | --- | --- |
//! | [`PurgeOutcome::Accepted`] | [`EvidenceKind::Accepted`] | `accepted` |
//! | [`PurgeOutcome::AcceptedOperatorClaimedSynchronous`] | [`EvidenceKind::Accepted`], detail names it an operator claim | `accepted` — never `provider_completed` |
//! | [`PurgeOutcome::Rejected`] | [`EvidenceKind::AttemptFailed`] | none |
//! | [`PurgeOutcome::TransportFailed`] | [`EvidenceKind::AttemptFailed`] | none |
//! | [`ConfirmedPurgeOutcome::Accepted`] | [`EvidenceKind::Accepted`] | `accepted` |
//! | [`ConfirmedPurgeOutcome::Confirmed`] | [`EvidenceKind::ProviderCompleted`] | `provider_completed` |
//! | [`ConfirmedPurgeOutcome::Rejected`] | [`EvidenceKind::AttemptFailed`] | none |
//! | [`ConfirmedPurgeOutcome::TransportFailed`] | [`EvidenceKind::AttemptFailed`] | none |
//!
//! Note what is missing from this table on purpose:
//! `fence_acknowledged`. Nothing `radis-vendor` returns can produce it —
//! that level is reserved for RADIS's own exact-`204` acknowledgment (see
//! `adapters/radis`), which no vendor purge API defines. A vendor CDN
//! purge tops out at `provider_completed`, honestly, no further.
//!
//! Both outcome enums are `#[non_exhaustive]` in `radis-vendor-core`: a
//! variant this crate does not yet recognize is mapped to
//! [`EvidenceKind::AttemptFailed`]
//! rather than guessed at — the same "unrecognized response never claims a
//! level" rule `radis_evidence_core::Adapter`'s own contract documents.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use radis_evidence_core::{Attempt, EvidenceKind};
use radis_vendor_core::{ConfirmedPurgeOutcome, PurgeOutcome, Rejection};

/// A short, human-readable label for `radis-vendor-core`'s `Rejection`,
/// consistent with its own [`std::fmt::Display`] impl, but not relying on
/// `radis-vendor-core` staying string-for-string identical.
fn rejection_detail(rejection: &Rejection) -> String {
    match rejection {
        Rejection::RefusedLocally { .. } => "refused-locally",
        Rejection::RefusedByProvider { .. } => "refused-by-provider",
        _ => "unrecognized-refusal",
    }
    .into()
}

/// Fold an optional free-text `detail` and an optional vendor
/// `provider_reference` into the single `detail` string every
/// [`EvidenceKind`] provider-facing variant carries.
fn combine(detail: Option<&str>, provider_reference: Option<&str>) -> Option<String> {
    match (detail, provider_reference) {
        (Some(d), Some(r)) => Some(format!("{d} (provider_reference={r})")),
        (Some(d), None) => Some(d.to_string()),
        (None, Some(r)) => Some(format!("provider_reference={r}")),
        (None, None) => None,
    }
}

/// Failed outcomes retain categorical reasons only; untrusted provider text
/// is not copied into failure evidence. Accepted receipt details remain explicit.
///
/// Map one [`PurgeOutcome`] — the result of a `radis_vendor_core::VendorAdapter::purge`
/// call — onto the [`EvidenceKind`] it honestly supports.
///
/// See the module docs' mapping table, and in particular the note on
/// [`PurgeOutcome::AcceptedOperatorClaimedSynchronous`]: it is recorded at
/// [`EvidenceKind::Accepted`], the same as a bare `Accepted`, with a
/// `detail` string that says plainly the stronger claim is an operator
/// declaration, never an observation. It never becomes
/// [`EvidenceKind::ProviderCompleted`].
#[must_use]
pub fn evidence_from_purge_outcome(outcome: &PurgeOutcome) -> EvidenceKind {
    match outcome {
        PurgeOutcome::Accepted {
            detail,
            provider_reference,
        } => EvidenceKind::Accepted {
            detail: combine(detail.as_deref(), provider_reference.as_deref()),
        },
        PurgeOutcome::AcceptedOperatorClaimedSynchronous { detail } => EvidenceKind::Accepted {
            detail: Some(format!(
                "vendor accepted; an operator's own configuration additionally claims this \
                 endpoint applies purges synchronously — that claim is an operator \
                 declaration, not something this software observed, and must not be read as \
                 provider_completed{}",
                detail
                    .as_deref()
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default()
            )),
        },
        PurgeOutcome::Rejected(rejection) => EvidenceKind::AttemptFailed {
            detail: rejection_detail(rejection),
        },
        PurgeOutcome::TransportFailed { .. } => EvidenceKind::AttemptFailed {
            detail: "transport-failed".into(),
        },
        // `PurgeOutcome` is `#[non_exhaustive]`: a future variant this
        // crate does not yet recognize must never be guessed at a
        // provider level it may not support.
        _ => EvidenceKind::AttemptFailed {
            detail: "radis-vendor reported a PurgeOutcome variant this crate does not yet \
                      recognize; recorded as a failed attempt rather than guessed at a level"
                .to_string(),
        },
    }
}

/// Map one [`ConfirmedPurgeOutcome`] — the result of a
/// `radis_vendor_core::ConfirmingVendorAdapter::purge_confirming` call —
/// onto the [`EvidenceKind`] it honestly supports.
///
/// [`ConfirmedPurgeOutcome::Confirmed`] is the only `radis-vendor` outcome
/// that reaches
/// [`ProviderLevel::ProviderCompleted`](radis_evidence_core::ProviderLevel::ProviderCompleted)
/// here — it is only constructible after a `ConfirmingVendorAdapter`
/// directly observed the vendor's own completion signal (see
/// `radis-vendor-core`'s docs), which is exactly what that level entitles a
/// reader to conclude.
#[must_use]
pub fn evidence_from_confirmed_purge_outcome(outcome: &ConfirmedPurgeOutcome) -> EvidenceKind {
    match outcome {
        ConfirmedPurgeOutcome::Accepted {
            detail,
            provider_reference,
        } => EvidenceKind::Accepted {
            detail: combine(detail.as_deref(), provider_reference.as_deref()),
        },
        ConfirmedPurgeOutcome::Confirmed { provider_reference } => {
            EvidenceKind::ProviderCompleted {
                detail: combine(
                    Some("radis-vendor directly observed the vendor's own completion signal"),
                    provider_reference.as_deref(),
                ),
            }
        }
        ConfirmedPurgeOutcome::Rejected(rejection) => EvidenceKind::AttemptFailed {
            detail: rejection_detail(rejection),
        },
        ConfirmedPurgeOutcome::TransportFailed { .. } => EvidenceKind::AttemptFailed {
            detail: "transport-failed".into(),
        },
        // See the matching arm in `evidence_from_purge_outcome`.
        _ => EvidenceKind::AttemptFailed {
            detail: "radis-vendor reported a ConfirmedPurgeOutcome variant this crate does not \
                      yet recognize; recorded as a failed attempt rather than guessed at a level"
                .to_string(),
        },
    }
}

/// Append the [`Evidence`](radis_evidence_core::Evidence)(radis_evidence_core::Evidence) [`PurgeOutcome`]
/// `outcome` supports to `attempt`. A thin convenience over
/// [`evidence_from_purge_outcome`] plus
/// [`Attempt::record`](radis_evidence_core::Attempt::record) — see the
/// module docs for why `attempt` must already exist (constructed with
/// `Attempt::new` before the `radis-vendor` call this outcome came from)
/// rather than being built by this crate.
pub fn record_purge_outcome(attempt: &mut Attempt, outcome: &PurgeOutcome) {
    attempt.record(evidence_from_purge_outcome(outcome));
}

/// Append the [`Evidence`](radis_evidence_core::Evidence)(radis_evidence_core::Evidence)
/// [`ConfirmedPurgeOutcome`] `outcome` supports to `attempt`. See
/// [`record_purge_outcome`].
pub fn record_confirmed_purge_outcome(attempt: &mut Attempt, outcome: &ConfirmedPurgeOutcome) {
    attempt.record(evidence_from_confirmed_purge_outcome(outcome));
}

#[cfg(test)]
mod tests {
    #[test]
    fn failure_evidence_is_categorical_and_never_copies_provider_text() {
        for outcome in [
            PurgeOutcome::TransportFailed {
                reason: "sentinel-secret".into(),
            },
            PurgeOutcome::Rejected(Rejection::RefusedByProvider {
                reason: "sentinel-secret".into(),
            }),
            PurgeOutcome::Rejected(Rejection::RefusedLocally {
                reason: "sentinel-secret".into(),
            }),
        ] {
            let evidence = super::evidence_from_purge_outcome(&outcome);
            assert!(!format!("{evidence:?}").contains("sentinel-secret"));
            assert!(matches!(
                evidence,
                radis_evidence_core::EvidenceKind::AttemptFailed { .. }
            ));
        }
        let outcome = ConfirmedPurgeOutcome::TransportFailed {
            reason: "sentinel-secret".into(),
        };
        assert!(
            !format!(
                "{:?}",
                super::evidence_from_confirmed_purge_outcome(&outcome)
            )
            .contains("sentinel-secret")
        );
    }

    use super::*;
    use radis_evidence_core::{Intent, Origin, Provider, ProviderLevel, Target};

    fn intent() -> Intent {
        Intent::new(
            Origin::parse("https://shop.example").unwrap(),
            vec!["product:42".into()],
        )
        .unwrap()
    }

    fn attempt() -> Attempt {
        Attempt::new(&intent(), Target::new(Provider::Cloudflare, "zone-123")).unwrap()
    }

    #[test]
    fn a_bare_accepted_outcome_reaches_the_accepted_level() {
        let outcome = PurgeOutcome::Accepted {
            detail: None,
            provider_reference: Some("req-1".into()),
        };
        let kind = evidence_from_purge_outcome(&outcome);
        assert_eq!(kind.provider_level(), Some(ProviderLevel::Accepted));
    }

    #[test]
    fn operator_claimed_synchronous_reaches_accepted_never_provider_completed() {
        // The load-bearing property this crate exists to guarantee: an
        // operator's own claim of synchronous application is not the same
        // fact as radis-vendor having observed completion, and must not be
        // representable as such.
        let outcome = PurgeOutcome::AcceptedOperatorClaimedSynchronous {
            detail: Some("operator config: sync=true".into()),
        };
        let kind = evidence_from_purge_outcome(&outcome);
        assert_eq!(kind.provider_level(), Some(ProviderLevel::Accepted));
        match &kind {
            EvidenceKind::Accepted { detail } => {
                let detail = detail.as_deref().unwrap_or_default();
                assert!(detail.contains("operator"));
                assert!(detail.contains("not something this software observed"));
            }
            other => panic!("expected Accepted, got {other:?}"),
        }
    }

    #[test]
    fn only_a_confirmed_outcome_reaches_provider_completed() {
        let confirmed = ConfirmedPurgeOutcome::Confirmed {
            provider_reference: Some("inv-42".into()),
        };
        let kind = evidence_from_confirmed_purge_outcome(&confirmed);
        assert_eq!(
            kind.provider_level(),
            Some(ProviderLevel::ProviderCompleted)
        );

        // The still-pending case of a *confirming* adapter's own outcome
        // type must not be conflated with Confirmed.
        let pending = ConfirmedPurgeOutcome::Accepted {
            detail: None,
            provider_reference: None,
        };
        let kind = evidence_from_confirmed_purge_outcome(&pending);
        assert_eq!(kind.provider_level(), Some(ProviderLevel::Accepted));
    }

    #[test]
    fn a_rejection_or_transport_failure_reaches_no_provider_level_at_all() {
        for outcome in [
            PurgeOutcome::Rejected(Rejection::RefusedByProvider {
                reason: "401".into(),
            }),
            PurgeOutcome::TransportFailed {
                reason: "connection reset".into(),
            },
        ] {
            let kind = evidence_from_purge_outcome(&outcome);
            assert_eq!(kind.provider_level(), None);
        }
    }

    #[test]
    fn nothing_radis_vendor_returns_ever_reaches_fence_acknowledged() {
        // The strongest level any radis-vendor outcome can produce is
        // provider_completed; fence_acknowledged is reserved for RADIS's
        // own exact-204 acknowledgment (adapters/radis), which no vendor
        // purge API defines.
        let outcomes_and_levels = [
            (
                evidence_from_purge_outcome(&PurgeOutcome::Accepted {
                    detail: None,
                    provider_reference: None,
                }),
                Some(ProviderLevel::Accepted),
            ),
            (
                evidence_from_confirmed_purge_outcome(&ConfirmedPurgeOutcome::Confirmed {
                    provider_reference: None,
                }),
                Some(ProviderLevel::ProviderCompleted),
            ),
        ];
        for (kind, expected) in outcomes_and_levels {
            assert_eq!(kind.provider_level(), expected);
            assert_ne!(
                kind.provider_level(),
                Some(ProviderLevel::FenceAcknowledged)
            );
        }
    }

    #[test]
    fn recording_a_purge_outcome_appends_to_an_already_started_attempt() {
        // Mirrors the ordering law: the caller is expected to have already
        // called Attempt::new (recording Requested) before the radis-vendor
        // call this outcome came from. This function only ever appends.
        let mut a = attempt();
        assert_eq!(a.evidence.len(), 1);
        record_purge_outcome(
            &mut a,
            &PurgeOutcome::Accepted {
                detail: None,
                provider_reference: None,
            },
        );
        assert_eq!(a.evidence.len(), 2);
        assert_eq!(
            a.assurance().provider_level(),
            Some(ProviderLevel::Accepted)
        );
    }
}
