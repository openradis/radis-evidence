//! Evidence: one timestamped, typed observation about an [`crate::Attempt`].
//!
//! An [`Attempt`](crate::Attempt) accumulates evidence over its lifetime —
//! never edits or removes it. Each [`Evidence`] entry is one fact this
//! process actually observed, at the instant it observed it. [`Assurance`]
//! is always computed fresh from the accumulated evidence
//! ([`crate::Assurance::from_evidence`]) rather than stored as a separate
//! claim, precisely so a record can never drift from what it is a record
//! *of*: there is no code path anywhere in this crate that lets an
//! `Attempt` assert a stronger assurance than its own evidence supports.

use serde::{Deserialize, Serialize};

use crate::assurance::ProviderLevel;
use crate::time::Instant;

/// One fact this process observed about an [`crate::Attempt`], and when it
/// observed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// When this process made the observation — not when whatever it
    /// describes actually happened at the provider. See
    /// [`EvidenceKind::FenceAcknowledged`] for why that distinction is
    /// load-bearing for the strongest level.
    pub observed_at: Instant,
    /// What was observed.
    pub kind: EvidenceKind,
}

impl Evidence {
    /// Record an observation made right now.
    #[must_use]
    pub fn now(kind: EvidenceKind) -> Self {
        Self {
            observed_at: Instant::now(),
            kind,
        }
    }
}

/// What one piece of [`Evidence`] says was observed.
///
/// The five provider-facing variants correspond to [`ProviderLevel`]'s
/// five levels and carry identical documentation — see that type for the
/// exhaustive "what this does and does not entitle you to conclude" for
/// each. [`Self::ObservedAfterwards`] and [`Self::AttemptFailed`] are not
/// part of that ladder at all:
///
/// - [`Self::ObservedAfterwards`] is this process's own independent
///   observation, not a provider claim — see [`Observation`].
/// - [`Self::AttemptFailed`] is a record that something was tried and did
///   not succeed. It contributes no [`ProviderLevel`] whatsoever, but it
///   is still worth keeping: a receipt log with no row for a failed
///   attempt would look identical to one where nothing was ever tried,
///   and those are different facts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EvidenceKind {
    /// We formed this intent, directed it at this target, and recorded
    /// that fact — before making any call to the provider. See
    /// [`ProviderLevel::Requested`].
    Requested,
    /// The provider's API acknowledged receiving the request. See
    /// [`ProviderLevel::Accepted`].
    Accepted {
        /// A short, adapter-specific description of what was observed
        /// (e.g. an HTTP status, a queued-job id). Never a caller's raw,
        /// unbounded response body.
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The provider exposes, and this adapter observed, a durable record
    /// of the operation independent of the API response itself. See
    /// [`ProviderLevel::ProviderRecorded`].
    ProviderRecorded {
        /// A short, adapter-specific description of the record observed.
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The provider reported, through its own status field, that the
    /// operation finished. See [`ProviderLevel::ProviderCompleted`].
    ProviderCompleted {
        /// A short, adapter-specific description of the completion
        /// status observed.
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The consumer acknowledged, via a status a specification defines to
    /// mean this, that the change was already applied before the
    /// acknowledgment was sent. See [`ProviderLevel::FenceAcknowledged`].
    FenceAcknowledged {
        /// A short, adapter-specific description of the acknowledgment
        /// observed (e.g. "downstream answered exactly 204").
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// We independently observed something afterwards, from our own
    /// vantage point, consistent with the intent having taken effect.
    /// This is not a provider claim — see [`Observation`].
    ObservedAfterwards(Observation),
    /// The attempt did not reach any provider-facing level beyond
    /// whatever evidence preceded this entry: a timeout, a connection
    /// failure, or a response the adapter does not recognize as any of
    /// the levels above. Recording this is what distinguishes "we tried
    /// and it did not work" from "we never tried" in the log.
    AttemptFailed {
        /// A short, categorical description of what went wrong. Never the
        /// full text of a transport error, which can embed request
        /// details this crate has no business persisting.
        detail: String,
    },
}

impl EvidenceKind {
    /// The [`ProviderLevel`] this single piece of evidence contributes, if
    /// any. [`Self::ObservedAfterwards`] and [`Self::AttemptFailed`]
    /// contribute none — see the type docs for why.
    #[must_use]
    pub const fn provider_level(&self) -> Option<ProviderLevel> {
        match self {
            Self::Requested => Some(ProviderLevel::Requested),
            Self::Accepted { .. } => Some(ProviderLevel::Accepted),
            Self::ProviderRecorded { .. } => Some(ProviderLevel::ProviderRecorded),
            Self::ProviderCompleted { .. } => Some(ProviderLevel::ProviderCompleted),
            Self::FenceAcknowledged { .. } => Some(ProviderLevel::FenceAcknowledged),
            Self::ObservedAfterwards(_) | Self::AttemptFailed { .. } => None,
        }
    }
}

/// One independent observation made by this process after the fact, from
/// wherever it happened to be standing, at one moment.
///
/// This is evidence, not proof: it cannot speak for a delivery path it
/// did not ask, or for a request served a microsecond earlier or through
/// a different path entirely. It is recorded as an observation and named
/// like one — never upgraded, on its own, into a claim about what the
/// provider did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    /// What was observed, in adapter- or caller-defined terms (e.g. "GET
    /// of the invalidated URL returned a fresh ETag").
    pub what: String,
    /// A short, structured detail if one is available (a status code, a
    /// cache-status field value). Never an unbounded response body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_five_provider_facing_kinds_each_contribute_their_matching_level() {
        assert_eq!(
            EvidenceKind::Requested.provider_level(),
            Some(ProviderLevel::Requested)
        );
        assert_eq!(
            EvidenceKind::Accepted { detail: None }.provider_level(),
            Some(ProviderLevel::Accepted)
        );
        assert_eq!(
            EvidenceKind::ProviderRecorded { detail: None }.provider_level(),
            Some(ProviderLevel::ProviderRecorded)
        );
        assert_eq!(
            EvidenceKind::ProviderCompleted { detail: None }.provider_level(),
            Some(ProviderLevel::ProviderCompleted)
        );
        assert_eq!(
            EvidenceKind::FenceAcknowledged { detail: None }.provider_level(),
            Some(ProviderLevel::FenceAcknowledged)
        );
    }

    #[test]
    fn observed_afterwards_and_attempt_failed_contribute_no_provider_level() {
        assert_eq!(
            EvidenceKind::ObservedAfterwards(Observation {
                what: "GET returned a fresh ETag".into(),
                detail: None,
            })
            .provider_level(),
            None
        );
        assert_eq!(
            EvidenceKind::AttemptFailed {
                detail: "timed out".into()
            }
            .provider_level(),
            None
        );
    }

    #[test]
    fn evidence_serializes_with_a_tagged_kind_and_round_trips() {
        let e = Evidence::now(EvidenceKind::FenceAcknowledged {
            detail: Some("downstream answered exactly 204".into()),
        });
        let json = serde_json::to_string(&e).unwrap();
        assert!(json.contains("\"kind\":\"fence_acknowledged\""));
        let back: Evidence = serde_json::from_str(&json).unwrap();
        assert_eq!(back, e);
    }
}
