//! [`Attempt`]: one directed action against one [`Target`], and the
//! evidence it accumulates.

use serde::{Deserialize, Serialize};

use crate::assurance::Assurance;
use crate::evidence::{Evidence, EvidenceKind};
use crate::id::{AttemptId, IntentId};
use crate::intent::Intent;
use crate::target::Target;
use crate::time::Instant;

/// One directed action against one [`Target`], and everything observed
/// about it.
///
/// [`Self::record`] appends evidence. The fields remain public for record
/// inspection and reconstruction; callers must preserve existing entries
/// and identity. [`crate::pipeline::execute`] checks this contract after
/// an adapter returns. [`Self::assurance`] is computed from the current
/// evidence rather than cached. An `Attempt` cannot be made to say more than its
/// own evidence supports, because nothing in this crate ever writes an
/// assurance level directly — see [`Assurance::from_evidence`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    /// Identifies this attempt.
    pub id: AttemptId,
    /// The [`Intent`] this attempt was made on behalf of.
    pub intent_id: IntentId,
    /// Which delivery system this attempt was directed at.
    pub target: Target,
    /// When this attempt began — before any provider was contacted. Equal
    /// to the `observed_at` of the first, [`EvidenceKind::Requested`],
    /// entry in `evidence`.
    pub started_at: Instant,
    /// Every observation made about this attempt, in the order it was
    /// recorded. Adapters must not edit or remove existing entries.
    pub evidence: Vec<Evidence>,
}

impl Attempt {
    /// Begin a new attempt directed at `target` on behalf of `intent`.
    ///
    /// Immediately records [`EvidenceKind::Requested`] as the first
    /// evidence entry, in memory, before any adapter makes a network call.
    /// [`crate::pipeline::execute`] durably commits this entry
    /// ([`crate::Recorder::begin_attempt`]) before calling
    /// [`crate::Adapter::call`] — that durable commit, not this
    /// constructor by itself, is what lets a crash between the two still
    /// leave a record that the attempt was directed, even if nothing
    /// further is ever known about it. See `pipeline::execute`'s module
    /// docs for the exact sequence.
    ///
    /// # Errors
    ///
    /// Returns an error if an identifier could not be generated — the
    /// operating system's randomness source is unavailable.
    pub fn new(intent: &Intent, target: Target) -> Result<Self, getrandom::Error> {
        let started_at = Instant::now();
        let id = AttemptId::generate(started_at.as_millis())?;
        Ok(Self {
            id,
            intent_id: intent.id.clone(),
            target,
            started_at,
            evidence: vec![Evidence {
                observed_at: started_at,
                kind: EvidenceKind::Requested,
            }],
        })
    }

    /// Append one observation to this attempt's evidence, timestamped
    /// now.
    pub fn record(&mut self, kind: EvidenceKind) {
        self.evidence.push(Evidence::now(kind));
    }

    /// The assurance this attempt's accumulated evidence currently
    /// supports. Recomputed from `evidence` on every call — never a
    /// stored, and therefore driftable, field.
    #[must_use]
    pub fn assurance(&self) -> Assurance {
        Assurance::from_evidence(&self.evidence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assurance::ProviderLevel;
    use crate::origin::Origin;
    use crate::target::Provider;

    fn intent() -> Intent {
        Intent::new(
            Origin::parse("https://shop.example").unwrap(),
            vec!["product:42".into()],
        )
        .unwrap()
    }

    #[test]
    fn a_new_attempt_already_carries_requested_evidence() {
        let intent = intent();
        let attempt = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        assert_eq!(attempt.evidence.len(), 1);
        assert_eq!(attempt.evidence[0].kind, EvidenceKind::Requested);
        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::Requested)
        );
    }

    #[test]
    fn recording_evidence_never_replaces_earlier_evidence() {
        let intent = intent();
        let mut attempt = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        attempt.record(EvidenceKind::Accepted { detail: None });
        attempt.record(EvidenceKind::FenceAcknowledged {
            detail: Some("204".into()),
        });
        assert_eq!(attempt.evidence.len(), 3);
        assert_eq!(attempt.evidence[0].kind, EvidenceKind::Requested);
        assert_eq!(
            attempt.evidence[1].kind,
            EvidenceKind::Accepted { detail: None }
        );
    }

    #[test]
    fn assurance_reflects_the_strongest_evidence_recorded_so_far() {
        let intent = intent();
        let mut attempt = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::Requested)
        );
        attempt.record(EvidenceKind::FenceAcknowledged {
            detail: Some("204".into()),
        });
        assert_eq!(
            attempt.assurance().provider_level(),
            Some(ProviderLevel::FenceAcknowledged)
        );
    }

    #[test]
    fn an_attempt_names_the_intent_it_was_made_on_behalf_of() {
        let intent = intent();
        let attempt = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        assert_eq!(attempt.intent_id, intent.id);
    }

    #[test]
    fn an_attempt_round_trips_through_json_including_its_evidence() {
        let intent = intent();
        let mut attempt = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        attempt.record(EvidenceKind::FenceAcknowledged {
            detail: Some("204".into()),
        });
        let json = serde_json::to_string(&attempt).unwrap();
        let back: Attempt = serde_json::from_str(&json).unwrap();
        assert_eq!(back, attempt);
    }
}
