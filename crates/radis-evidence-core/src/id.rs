//! Time-sortable identifiers for [`crate::Intent`] and [`crate::Attempt`].
//!
//! Both id types share one shape: 48 bits of millisecond timestamp
//! followed by 80 random bits, rendered as 26 Crockford base32
//! characters. Sortable-by-time matters because an evidence log is read
//! as a chronology, the same way the prototype's receipt log was.
//! Written out by hand rather than pulled from a crate: the whole
//! implementation is the encoder below, and a durable-evidence crate is a
//! bad place to widen the dependency surface for twenty lines of code.

use std::fmt;

use serde::{Deserialize, Serialize};

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Encode 16 bytes as 26 Crockford base32 characters, most significant bit
/// first.
fn encode_crockford(bytes: &[u8; 16]) -> String {
    let mut out = String::with_capacity(26);
    // 26 characters * 5 bits = 130 bits; the 128-bit value is right-aligned
    // in that space, so the first character has two zero bits and three
    // payload bits.
    let value = u128::from_be_bytes(*bytes);
    for i in (0..26).rev() {
        let shift = i * 5;
        let index = if shift >= 128 {
            0
        } else {
            ((value >> shift) & 0x1f) as usize
        };
        out.push(CROCKFORD[index] as char);
    }
    out
}

/// Generate a fresh 26-character time-sortable identifier for an event at
/// `unix_millis`.
///
/// # Errors
///
/// Returns an error if the operating system's randomness source is
/// unavailable. An identifier this crate could not source real randomness
/// for is not a failure worth papering over with a predictable one.
fn generate(unix_millis: u64) -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 16];
    bytes[..6].copy_from_slice(&unix_millis.to_be_bytes()[2..]);
    getrandom::fill(&mut bytes[6..])?;
    Ok(encode_crockford(&bytes))
}

macro_rules! sortable_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(String);

        impl $name {
            /// Generate a fresh identifier for an event at `unix_millis`.
            ///
            /// # Errors
            ///
            /// Returns an error if the operating system's randomness
            /// source is unavailable.
            pub fn generate(unix_millis: u64) -> Result<Self, getrandom::Error> {
                Ok(Self(generate(unix_millis)?))
            }

            /// The identifier as it is stored and printed.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Rebuild an identifier read back out of storage. Does not
            /// validate the shape of `s`: a store that hands back
            /// something other than what it was given is a store bug, not
            /// something this type should mask.
            #[must_use]
            pub fn from_stored(s: String) -> Self {
                Self(s)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

sortable_id!(
    IntentId,
    "Identifies one [`crate::Intent`] — the application's statement of what changed."
);
sortable_id!(
    AttemptId,
    "Identifies one [`crate::Attempt`] — one directed action against one [`crate::Target`]."
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_sort_by_time() {
        let early = IntentId::generate(1_000).unwrap();
        let late = IntentId::generate(2_000).unwrap();
        assert!(early < late, "{early} should sort before {late}");
    }

    #[test]
    fn ids_are_twenty_six_crockford_characters() {
        let id = AttemptId::generate(1_000).unwrap();
        assert_eq!(id.as_str().len(), 26);
        assert!(id.as_str().bytes().all(|b| CROCKFORD.contains(&b)));
    }

    #[test]
    fn ids_at_the_same_millisecond_still_differ() {
        let a = AttemptId::generate(42).unwrap();
        let b = AttemptId::generate(42).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn intent_ids_and_attempt_ids_are_distinct_types_even_with_identical_bytes() {
        // A compile-time property as much as a runtime one: nothing in
        // this crate can pass an AttemptId where an IntentId is expected,
        // even though both are 26-character Crockford strings underneath.
        let raw = "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_string();
        let intent = IntentId::from_stored(raw.clone());
        let attempt = AttemptId::from_stored(raw);
        assert_eq!(intent.as_str(), attempt.as_str());
    }

    #[test]
    fn an_id_serializes_as_a_plain_string_and_round_trips() {
        let id = IntentId::generate(1_000).unwrap();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{id}\""));
        let back: IntentId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, id);
    }
}
