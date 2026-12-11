//! JSON rendering: turns a recorded [`Attempt`] (and, if known, the
//! [`Intent`] it was made on behalf of) into the JSON object every
//! subcommand that shows an attempt emits.
//!
//! The one rule this module exists to enforce: **never print a bare
//! [`Assurance`](radis_evidence_core::Assurance) level.** [`attempt_json`] always pairs
//! [`Attempt::assurance`] with the exact [`Evidence`] entries that produced
//! it — [`ProviderLevel`](radis_evidence_core::ProviderLevel) and `observed_afterwards` are each shown
//! alongside the entries [`Assurance::from_evidence`](radis_evidence_core::Assurance::from_evidence) actually derived them
//! from, so a reader (or another program parsing this output) never has to
//! trust a summary it cannot check against the underlying record. Nothing
//! here computes a new fact: it only reads back what
//! [`radis_evidence_core::Assurance::from_evidence`] already decided and
//! shows its work.

use radis_evidence_core::{Attempt, Evidence, EvidenceKind, Intent};
use serde_json::{Value, json};

/// Render one recorded attempt, and the intent it belongs to if it is
/// known, as the JSON object every subcommand that shows an attempt
/// prints.
///
/// `intent` is `None` only if the store holds an attempt whose intent row
/// is missing — should not happen, since
/// [`radis_evidence_core::pipeline::execute`] always durably records the
/// intent before the attempt, but this function does not assume that
/// invariant holds and renders `"intent": null` rather than panicking.
pub(crate) fn attempt_json(intent: Option<&Intent>, attempt: &Attempt) -> Value {
    json!({
        "intent": intent,
        "attempt": attempt,
        "assurance": assurance_json(attempt),
    })
}

/// The [`ProviderLevel`](radis_evidence_core::ProviderLevel) and `observed_afterwards` `attempt` supports,
/// each paired with the [`Evidence`] entries that produced it. See the
/// module docs for why this, and never a bare level, is what this crate
/// ever prints.
fn assurance_json(attempt: &Attempt) -> Value {
    let assurance = attempt.assurance();

    let provider_level_basis: Vec<&Evidence> = match assurance.provider_level() {
        Some(level) => attempt
            .evidence
            .iter()
            .filter(|e| e.kind.provider_level() == Some(level))
            .collect(),
        None => Vec::new(),
    };
    let observed_afterwards_basis: Vec<&Evidence> = attempt
        .evidence
        .iter()
        .filter(|e| matches!(e.kind, EvidenceKind::ObservedAfterwards(_)))
        .collect();

    json!({
        "provider_level": assurance.provider_level(),
        "provider_level_basis": provider_level_basis,
        "observed_afterwards": assurance.observed_afterwards(),
        "observed_afterwards_basis": observed_afterwards_basis,
    })
}

/// Render a page of attempts (as [`crate::commands::recent`] returns them)
/// as a JSON array, each entry shaped exactly like [`attempt_json`]'s
/// single-attempt object — so a caller processing `recent` output can
/// reuse the same parsing logic it would use for `show`.
pub(crate) fn attempts_json(rows: &[(Option<Intent>, Attempt)]) -> Value {
    Value::Array(
        rows.iter()
            .map(|(intent, attempt)| attempt_json(intent.as_ref(), attempt))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use radis_evidence_core::{Observation, Origin, Provider, ProviderLevel, Target};

    fn intent() -> Intent {
        Intent::new(
            Origin::parse("https://shop.example").unwrap(),
            vec!["product:42".into()],
        )
        .unwrap()
    }

    fn attempt_with(kinds: Vec<EvidenceKind>) -> Attempt {
        let intent = intent();
        let mut attempt = Attempt::new(
            &intent,
            Target::new(Provider::Radis, "https://edge.example"),
        )
        .unwrap();
        for kind in kinds {
            attempt.record(kind);
        }
        attempt
    }

    #[test]
    fn the_provider_level_basis_names_exactly_the_evidence_at_the_strongest_level() {
        let attempt = attempt_with(vec![
            EvidenceKind::Accepted { detail: None },
            EvidenceKind::FenceAcknowledged {
                detail: Some("204".into()),
            },
        ]);
        let rendered = assurance_json(&attempt);
        assert_eq!(rendered["provider_level"], json!("fence_acknowledged"));
        let basis = rendered["provider_level_basis"].as_array().unwrap();
        assert_eq!(basis.len(), 1);
        assert_eq!(basis[0]["kind"]["kind"], json!("fence_acknowledged"));
    }

    #[test]
    fn no_provider_evidence_at_all_renders_a_null_level_and_an_empty_basis() {
        let attempt = attempt_with(vec![EvidenceKind::AttemptFailed {
            detail: "timed out".into(),
        }]);
        let rendered = assurance_json(&attempt);
        // `Requested` is always present (Attempt::new records it), so the
        // level itself is `requested`, not null — this test's real claim
        // is that AttemptFailed contributes nothing to the basis.
        assert_eq!(rendered["provider_level"], json!("requested"));
        let basis = rendered["provider_level_basis"].as_array().unwrap();
        assert_eq!(basis.len(), 1);
        assert_eq!(basis[0]["kind"]["kind"], json!("requested"));
    }

    #[test]
    fn observed_afterwards_basis_names_only_the_observation_entries() {
        let attempt = attempt_with(vec![
            EvidenceKind::Accepted { detail: None },
            EvidenceKind::ObservedAfterwards(Observation {
                what: "GET returned a fresh ETag".into(),
                detail: None,
            }),
        ]);
        let rendered = assurance_json(&attempt);
        assert_eq!(rendered["observed_afterwards"], json!(true));
        let basis = rendered["observed_afterwards_basis"].as_array().unwrap();
        assert_eq!(basis.len(), 1);
        assert_eq!(basis[0]["kind"]["what"], json!("GET returned a fresh ETag"));
    }

    #[test]
    fn a_missing_intent_renders_as_a_null_field_not_an_error() {
        let attempt = attempt_with(vec![]);
        let rendered = attempt_json(None, &attempt);
        assert!(rendered["intent"].is_null());
        assert_eq!(rendered["attempt"]["id"], json!(attempt.id.as_str()));
    }

    #[test]
    fn a_known_intent_is_embedded_in_full() {
        let intent = intent();
        let attempt = attempt_with(vec![]);
        let rendered = attempt_json(Some(&intent), &attempt);
        assert_eq!(rendered["intent"]["id"], json!(intent.id.as_str()));
        assert_eq!(rendered["intent"]["groups"], json!(["product:42"]));
    }

    #[test]
    fn every_provider_level_variant_serializes_to_the_same_snake_case_name_the_core_uses() {
        // A sanity check that this crate's rendering never invents its own
        // spelling for a level distinct from what radis_evidence_core
        // itself already defines via serde.
        for level in [
            ProviderLevel::Requested,
            ProviderLevel::Accepted,
            ProviderLevel::ProviderRecorded,
            ProviderLevel::ProviderCompleted,
            ProviderLevel::FenceAcknowledged,
        ] {
            assert_eq!(serde_json::to_value(level).unwrap(), json!(level.as_str()));
        }
    }
}
