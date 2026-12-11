//! [`Intent`]: what the application says changed.
//!
//! An intent is the fact this whole crate exists to attach evidence to. It
//! says nothing about delivery infrastructure — that is [`crate::Target`]
//! and [`crate::Attempt`]'s job — and it is recorded exactly as given.
//! "Exact intent" is a deliberate design law, not an accident of what was
//! easiest to implement: an intent's `groups` are stored as the caller
//! provided them, never silently deduplicated, reordered, or rewritten,
//! because a record that quietly changed what was asked for would no
//! longer describe what actually happened.

use serde::{Deserialize, Serialize};

use crate::id::IntentId;
use crate::origin::Origin;
use crate::time::Instant;

/// What the application says changed.
///
/// `groups` are opaque tag identifiers scoped to `origin` — see
/// [`Origin`]'s docs for why the origin is not decoration. An intent
/// carries no delivery-system detail at all: the same intent can be
/// directed at any number of [`crate::Target`]s by any number of
/// [`crate::Attempt`]s, and none of that fan-out is this type's concern.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Intent {
    /// Identifies this intent.
    pub id: IntentId,
    /// The scope the `groups` below belong to.
    pub origin: Origin,
    /// Opaque group or tag identifiers naming what changed, exactly as
    /// given — never deduplicated, reordered, or rewritten.
    pub groups: Vec<String>,
    /// When this intent was formed.
    pub created_at: Instant,
}

/// Why an [`Intent`] could not be formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentError {
    /// No groups were named. An intent that names nothing changed is not
    /// a statement worth recording.
    NoGroups,
    /// A named group was empty, or contained a byte outside visible ASCII
    /// (`0x20..=0x7E`) — the same grammar RADIS's delivery profile
    /// requires of a group name, applied here generically so that every
    /// adapter can assume a group string is safe to place in whatever
    /// wire format it needs, without re-validating it itself.
    InvalidGroup {
        /// The rejected value.
        group: String,
    },
    /// The identifier could not be generated — the operating system's
    /// randomness source is unavailable.
    Identifier(String),
}

impl std::fmt::Display for IntentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoGroups => write!(f, "an intent must name at least one group"),
            Self::InvalidGroup { group } => {
                write!(
                    f,
                    "invalid group {group:?}: must be non-empty visible ASCII"
                )
            }
            Self::Identifier(why) => write!(f, "could not generate an intent id: {why}"),
        }
    }
}

impl std::error::Error for IntentError {}

fn is_valid_group(g: &str) -> bool {
    !g.is_empty() && g.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

fn validate_groups(groups: &[String]) -> Result<(), IntentError> {
    if groups.is_empty() {
        return Err(IntentError::NoGroups);
    }
    if let Some(bad) = groups.iter().find(|g| !is_valid_group(g)) {
        return Err(IntentError::InvalidGroup { group: bad.clone() });
    }
    Ok(())
}

impl<'de> Deserialize<'de> for Intent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Fields {
            id: IntentId,
            origin: Origin,
            groups: Vec<String>,
            created_at: Instant,
        }
        let fields = Fields::deserialize(deserializer)?;
        let intent = Self {
            id: fields.id,
            origin: fields.origin,
            groups: fields.groups,
            created_at: fields.created_at,
        };
        intent.validate().map_err(serde::de::Error::custom)?;
        Ok(intent)
    }
}

impl Intent {
    /// Check group invariants again after public-field edits or reconstruction.
    ///
    /// # Errors
    /// Returns an error for an empty group list or a group outside the
    /// non-empty visible-ASCII grammar accepted by [`Self::new`].
    pub fn validate(&self) -> Result<(), IntentError> {
        validate_groups(&self.groups)
    }

    /// Form a new intent, timestamped now.
    ///
    /// # Errors
    ///
    /// Returns [`IntentError::NoGroups`] if `groups` is empty,
    /// [`IntentError::InvalidGroup`] if any entry is empty or contains a
    /// byte outside visible ASCII, and [`IntentError::Identifier`] if an
    /// identifier could not be generated.
    pub fn new(origin: Origin, groups: Vec<String>) -> Result<Self, IntentError> {
        validate_groups(&groups)?;
        let now = Instant::now();
        let id = IntentId::generate(now.as_millis())
            .map_err(|e| IntentError::Identifier(e.to_string()))?;
        Ok(Self {
            id,
            origin,
            groups,
            created_at: now,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin() -> Origin {
        Origin::parse("https://shop.example").unwrap()
    }

    #[test]
    fn an_intent_stores_groups_exactly_as_given() {
        let groups = vec!["price-list:eu".to_string(), "product:42".to_string()];
        let intent = Intent::new(origin(), groups.clone()).unwrap();
        assert_eq!(
            intent.groups, groups,
            "no reordering, no dedup, no rewriting"
        );
    }

    #[test]
    fn an_intent_needs_at_least_one_group() {
        assert_eq!(Intent::new(origin(), vec![]), Err(IntentError::NoGroups));
    }

    #[test]
    fn an_intent_rejects_an_empty_group_string() {
        assert_eq!(
            Intent::new(origin(), vec![String::new()]),
            Err(IntentError::InvalidGroup {
                group: String::new()
            })
        );
    }

    #[test]
    fn an_intent_rejects_a_group_with_a_control_character() {
        let bad = "product:42\n".to_string();
        assert_eq!(
            Intent::new(origin(), vec![bad.clone()]),
            Err(IntentError::InvalidGroup { group: bad })
        );
    }

    #[test]
    fn two_intents_formed_moments_apart_get_distinct_ids() {
        let a = Intent::new(origin(), vec!["a".into()]).unwrap();
        let b = Intent::new(origin(), vec!["a".into()]).unwrap();
        assert_ne!(a.id, b.id);
    }
    #[test]
    fn deserialization_does_not_bypass_group_validation() {
        let valid = Intent::new(origin(), vec!["g".into()]).unwrap();
        let mut wire = serde_json::to_value(valid).unwrap();
        for groups in [vec![], vec![""], vec!["bad\nvalue"]] {
            wire["groups"] = serde_json::json!(groups);
            assert!(serde_json::from_value::<Intent>(wire.clone()).is_err());
        }
    }
}
