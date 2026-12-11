//! The assurance taxonomy: the intellectual core of this crate.
//!
//! [`ProviderLevel`] names five distinct things a delivery provider can be
//! observed to have done, ordered here by how much they entitle a reader
//! to conclude. That ordering is real — `FenceAcknowledged` genuinely
//! implies more than `Accepted` — but it is **not** a ladder every
//! provider climbs. A provider either exposes evidence for a given level
//! or it does not; nothing in this crate lets an adapter "skip ahead" to a
//! level its provider cannot actually support, and nothing implies a
//! provider that tops out at `Accepted` (Fastly's surrogate-key purge,
//! typically) is somehow deficient for not reaching further. It is
//! reporting honestly what it is capable of showing.
//!
//! [`Assurance::observed_afterwards`] is a second, independent axis, not a
//! sixth rung. It is this process's own subsequent observation, not a
//! claim the provider made, and it can be present — or absent — regardless
//! of which [`ProviderLevel`], if any, the same attempt reached. Keeping
//! it a separate field rather than a `Assurance::max()`-eligible variant is
//! a deliberate type-system choice: nothing in this crate can accidentally
//! collapse "we independently observed something consistent with this
//! afterwards" into "the provider told us so."

use serde::{Deserialize, Serialize};

use crate::evidence::Evidence;

/// A level of assurance a delivery provider's own behavior can support,
/// ordered by what it entitles a reader to conclude.
///
/// Every variant's doc comment states, explicitly, both what the level
/// **does** entitle a reader to claim and what it does **not** — reading
/// only the "does" half is exactly the overclaiming this type exists to
/// prevent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProviderLevel {
    /// We formed the intent, directed this attempt at this target, and
    /// durably recorded that fact — before making any call to the
    /// provider.
    ///
    /// **Entitles:** the claim that this process had decided to dispatch
    /// this operation, at a recorded instant — because
    /// [`crate::pipeline::execute`] durably commits this entry
    /// ([`crate::Recorder::begin_attempt`]) *before* calling
    /// [`crate::Adapter::call`], a crash after that commit but before any
    /// provider response still leaves this much on file. See
    /// `pipeline::execute`'s module docs for the exact sequence; a crash
    /// any earlier than that commit leaves nothing recorded at all.
    ///
    /// **Does not entitle:** any claim whatsoever about the provider's
    /// state. Not that the provider has heard of this request. Not that
    /// it ever will.
    Requested,
    /// The provider's API acknowledged receiving the request.
    ///
    /// **Entitles:** the claim "the provider says it heard us" — an
    /// HTTP `2xx` from a purge call, a queued job id, an accepted
    /// enqueue.
    ///
    /// **Does not entitle:** any claim that the provider has durably
    /// logged the operation, that it will act on it, that it has acted
    /// on it, or that any downstream cache or edge has changed behavior
    /// as a result. Several real providers — Fastly's surrogate-key
    /// purge, notably — never expose evidence beyond this level by
    /// design; see `docs/ASSURANCE-LEVELS.md` for the provider-by-provider
    /// table.
    Accepted,
    /// The provider exposes, and the adapter observed, a durable record
    /// of the operation independent of the immediate API response — for
    /// example an audit-log entry with its own queryable id.
    ///
    /// **Entitles:** the claim "this operation is independently visible
    /// in the provider's own records, not only in what this process
    /// remembers of the API response it got."
    ///
    /// **Does not entitle:** any claim that the operation has actually
    /// been carried out yet — only that it has been logged as requested
    /// or received.
    ProviderRecorded,
    /// The provider reported, through its own status field, that the
    /// operation ran to completion — for example CloudFront's
    /// `InProgress` transitioning to `Completed` on a polled
    /// invalidation.
    ///
    /// **Entitles:** the claim "the provider itself says this specific
    /// operation finished running."
    ///
    /// **Does not entitle:** any claim about what a client observed
    /// afterwards, and does not entitle "every edge or cache instance
    /// behind this provider is now consistent" unless the provider's own
    /// completion semantics say so. This crate trusts a provider's
    /// completion status exactly as far as that provider's own
    /// documentation supports it, no further.
    ProviderCompleted,
    /// The consumer acknowledged, via a status a specification defines to
    /// mean exactly this, that the change was **already applied** before
    /// the acknowledgment was sent. RADIS's exact `204` on
    /// `/.well-known/radis/invalidate` is the case this crate implements
    /// for real (delivery-profile §5.3.1): a conformant consumer MUST
    /// have applied the invalidation before answering `204`: a request
    /// received after that acknowledgment cannot reuse the invalidated
    /// representation without revalidation. This is a cache-reuse fence;
    /// an origin response already in flight may finish its original request.
    ///
    /// **Entitles:** the claim "a conformant consumer says the change was
    /// already in effect at the moment it answered."
    ///
    /// **Does not entitle:** "the underlying bytes were deleted" — a
    /// specification can (and RADIS's does) define the acknowledgment to
    /// mean unservable-without-revalidation, not erased. It also does not
    /// entitle any claim beyond the specific consumer's actual
    /// conformance: this crate trusts the acknowledgment the same way the
    /// specification asks every caller to trust it, with no independent
    /// means of verifying the claim beyond whatever a caller separately
    /// records as [`crate::EvidenceKind::ObservedAfterwards`].
    FenceAcknowledged,
}

impl ProviderLevel {
    /// A short, human-readable name — the same spelling used by
    /// [`serde`]'s `snake_case` rendering, for tools that want one
    /// without reaching for serde.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Accepted => "accepted",
            Self::ProviderRecorded => "provider_recorded",
            Self::ProviderCompleted => "provider_completed",
            Self::FenceAcknowledged => "fence_acknowledged",
        }
    }
}

/// The assurance one [`crate::Attempt`]'s accumulated evidence supports,
/// as of the moment it is computed.
///
/// Always produced by [`Self::from_evidence`] — there is no public
/// constructor that lets a caller assert a level directly. That is the
/// point: the only way to make an `Assurance` say `fence_acknowledged` is
/// to have actually recorded [`crate::EvidenceKind::FenceAcknowledged`]
/// evidence for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Assurance {
    provider: Option<ProviderLevel>,
    observed_afterwards: bool,
}

impl Assurance {
    /// Compute the assurance a slice of [`Evidence`] supports.
    ///
    /// `provider` is the strongest [`ProviderLevel`] any entry
    /// contributes ([`crate::EvidenceKind::provider_level`]), or `None` if
    /// no entry contributes one at all. `observed_afterwards` is `true`
    /// if any entry is an
    /// [`ObservedAfterwards`](crate::EvidenceKind::ObservedAfterwards) —
    /// independent of, and never combined with, the provider ladder.
    #[must_use]
    pub fn from_evidence(evidence: &[Evidence]) -> Self {
        let provider = evidence
            .iter()
            .filter_map(|e| e.kind.provider_level())
            .max();
        let observed_afterwards = evidence
            .iter()
            .any(|e| matches!(e.kind, crate::evidence::EvidenceKind::ObservedAfterwards(_)));
        Self {
            provider,
            observed_afterwards,
        }
    }

    /// The strongest [`ProviderLevel`] the evidence supports, or `None` if
    /// the provider axis has no evidence at all yet (for example, an
    /// attempt whose adapter is not implemented never even produces an
    /// `Attempt` to compute this over — see [`crate::AdapterError`]).
    #[must_use]
    pub const fn provider_level(&self) -> Option<ProviderLevel> {
        self.provider
    }

    /// Whether the evidence includes at least one independent
    /// afterwards-observation. See [`ProviderLevel`]'s module docs for why
    /// this is a separate axis rather than a sixth level.
    #[must_use]
    pub const fn observed_afterwards(&self) -> bool {
        self.observed_afterwards
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{EvidenceKind, Observation};

    fn ev(kind: EvidenceKind) -> Evidence {
        Evidence::now(kind)
    }

    /// Regression: the type docs say "there is no public
    /// constructor that lets a caller assert a level directly". A
    /// `Deserialize` impl is one (autoref-specialization detection, so the
    /// test compiles whether or not the impl exists).
    #[test]
    // The explicit borrows select between the two impls (autoref
    // specialization); removing them, as the lint suggests, breaks it.
    #[allow(clippy::needless_borrow)]
    fn no_public_constructor_can_assert_a_level() {
        struct Probe<T>(std::marker::PhantomData<T>);
        trait ViaDeserialize {
            fn deserializable(&self) -> bool {
                true
            }
        }
        impl<T: for<'de> Deserialize<'de>> ViaDeserialize for Probe<T> {}
        trait Fallback {
            fn deserializable(&self) -> bool {
                false
            }
        }
        impl<T> Fallback for &Probe<T> {}
        // Positive control: the detector sees a type that is Deserialize.
        assert!((&Probe::<ProviderLevel>(std::marker::PhantomData)).deserializable());
        assert!(
            !(&Probe::<Assurance>(std::marker::PhantomData)).deserializable(),
            "Assurance is Deserialize: e.g. {{\"provider\":\"fence_acknowledged\",\"observed_afterwards\":true}} \
             yields fence_acknowledged with no evidence at all"
        );
    }

    #[test]
    fn levels_order_from_requested_up_to_fence_acknowledged() {
        assert!(ProviderLevel::Requested < ProviderLevel::Accepted);
        assert!(ProviderLevel::Accepted < ProviderLevel::ProviderRecorded);
        assert!(ProviderLevel::ProviderRecorded < ProviderLevel::ProviderCompleted);
        assert!(ProviderLevel::ProviderCompleted < ProviderLevel::FenceAcknowledged);
    }

    #[test]
    fn no_evidence_at_all_supports_no_provider_level() {
        let a = Assurance::from_evidence(&[]);
        assert_eq!(a.provider_level(), None);
        assert!(!a.observed_afterwards());
    }

    #[test]
    fn assurance_is_the_strongest_level_present_not_the_last_one_recorded() {
        // FenceAcknowledged recorded before a later, weaker AttemptFailed
        // (a retried or reclassified attempt) must not make the computed
        // assurance regress.
        let evidence = vec![
            ev(EvidenceKind::Requested),
            ev(EvidenceKind::FenceAcknowledged {
                detail: Some("204".into()),
            }),
        ];
        assert_eq!(
            Assurance::from_evidence(&evidence).provider_level(),
            Some(ProviderLevel::FenceAcknowledged)
        );
    }

    #[test]
    fn observed_afterwards_is_independent_of_the_provider_level_reached() {
        // A provider that only ever reaches `accepted` can still carry an
        // afterwards-observation, and an attempt that never got any
        // provider-facing evidence at all (a pure transport failure) can
        // still be observed afterwards by an out-of-band check.
        let accepted_and_observed = vec![
            ev(EvidenceKind::Requested),
            ev(EvidenceKind::Accepted { detail: None }),
            ev(EvidenceKind::ObservedAfterwards(Observation {
                what: "GET returned a fresh ETag".into(),
                detail: None,
            })),
        ];
        let a = Assurance::from_evidence(&accepted_and_observed);
        assert_eq!(a.provider_level(), Some(ProviderLevel::Accepted));
        assert!(a.observed_afterwards());

        let only_observed = vec![
            ev(EvidenceKind::Requested),
            ev(EvidenceKind::AttemptFailed {
                detail: "timed out".into(),
            }),
            ev(EvidenceKind::ObservedAfterwards(Observation {
                what: "GET returned a fresh ETag".into(),
                detail: None,
            })),
        ];
        let b = Assurance::from_evidence(&only_observed);
        assert_eq!(b.provider_level(), Some(ProviderLevel::Requested));
        assert!(b.observed_afterwards());
    }

    #[test]
    fn attempt_failed_never_raises_the_provider_level() {
        let evidence = vec![
            ev(EvidenceKind::Requested),
            ev(EvidenceKind::Accepted { detail: None }),
            ev(EvidenceKind::AttemptFailed {
                detail: "connection reset".into(),
            }),
        ];
        assert_eq!(
            Assurance::from_evidence(&evidence).provider_level(),
            Some(ProviderLevel::Accepted)
        );
    }

    #[test]
    fn an_assurance_snapshot_serializes_to_json() {
        let evidence = vec![ev(EvidenceKind::FenceAcknowledged {
            detail: Some("204".into()),
        })];
        let a = Assurance::from_evidence(&evidence);
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(
            json,
            r#"{"provider":"fence_acknowledged","observed_afterwards":false}"#
        );
    }
}
