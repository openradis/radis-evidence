//! [`Adapter`]: the trait every delivery-system integration implements.
//!
//! Split into [`Adapter::validate`] and [`Adapter::call`] — rather than one
//! method that both decides whether an attempt can even begin and makes the
//! provider call — so that [`crate::pipeline::execute`] has a real seam to
//! durably record [`crate::EvidenceKind::Requested`] *between* the two: no
//! attempt is recorded for something [`Adapter::validate`] refuses (a
//! misrouted target, an unencodable intent), but once an attempt begins,
//! its `Requested` evidence is durable before [`Adapter::call`] ever
//! touches the network. See [`crate::pipeline::execute`]'s docs for the
//! six-step sequence this makes possible.

use crate::attempt::Attempt;
use crate::intent::Intent;
use crate::target::{Provider, Target};

/// One directed action against one delivery system.
///
/// An implementation makes **exactly one** attempt per call — no hidden
/// retries. A retry is a policy decision (how many, with what backoff, on
/// which failures) that belongs to whatever calls this trait, which can
/// see the resulting [`Evidence`](crate::Evidence) and decide; an adapter
/// that retried internally would hide that decision inside a place no
/// caller could see or configure, and would make "one attempt" in the
/// evidence log mean something different from one actual network call.
///
/// # The contract
///
/// [`Self::call`] always appends evidence for every outcome this crate
/// considers a genuine attempt — including a transport failure, a timeout,
/// or a response the adapter does not recognize as any assurance level at
/// all. Those are recorded as
/// [`EvidenceKind::AttemptFailed`](crate::EvidenceKind::AttemptFailed), not
/// as a refusal to record anything: a failed attempt is itself a fact
/// worth a durable record, the same way the prototype behind this design
/// durably recorded a downstream `503` rather than silently discarding it.
/// [`Self::validate`]'s `Err` is reserved for the cases where no attempt
/// should be made at all — see [`AdapterError`].
pub trait Adapter {
    /// Which delivery system this adapter integrates with.
    fn provider(&self) -> Provider;

    /// Decide whether an attempt against `target` on behalf of `intent`
    /// could even begin — without making any provider call and without an
    /// [`Attempt`] existing yet to record.
    ///
    /// Called by [`crate::pipeline::execute`] *before* [`Attempt::new`]:
    /// every [`AdapterError`] variant means there is nothing to record, so
    /// this must reject anything that would make a `Requested` entry
    /// misleading (a misrouted target, an intent this adapter's wire
    /// format cannot represent) before any evidence is durably written.
    ///
    /// # Errors
    ///
    /// See [`AdapterError`].
    fn validate(&self, intent: &Intent, target: &Target) -> Result<(), AdapterError>;

    /// Make the one provider call this attempt consists of, appending
    /// whatever was observed to `attempt` — which [`crate::pipeline::execute`]
    /// has already constructed (via [`Attempt::new`]) and durably begun
    /// before calling this method.
    ///
    /// Preserve the attempt's identity, target, start time and existing
    /// evidence. Append new observations with [`Attempt::record`]. The
    /// pipeline rejects output that violates this contract.
    ///
    /// Returns no error value: by the time this runs, [`Self::validate`] has already
    /// ruled out every case where no attempt should exist at all, so every
    /// remaining outcome — success, an unrecognized response, a transport
    /// failure — is itself evidence worth appending via
    /// [`Attempt::record`], never a reason to report nothing happened.
    fn call(&self, intent: &Intent, target: &Target, attempt: &mut Attempt);
}

/// Why [`Adapter::validate`] refused an attempt, or its identity could not
/// be constructed before calling the provider.
///
/// Every variant here means **no** [`Attempt`] exists to record — this is
/// distinct from, and must never be confused with, a failed attempt (which
/// is a successfully returned `Attempt` carrying
/// [`EvidenceKind::AttemptFailed`](crate::EvidenceKind::AttemptFailed)
/// evidence). Conflating the two would make "not implemented" and "we
/// tried and the network failed" indistinguishable in a caller's error
/// handling, which is exactly the kind of ambiguity this crate exists to
/// remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterError {
    /// The provider-specific locator cannot name the required endpoint.
    InvalidTarget {
        /// A description that does not include URL credentials or query data.
        reason: String,
    },
    /// `target.provider` does not match this adapter's own
    /// [`Adapter::provider`]. A misrouted call is a caller bug, not a
    /// delivery outcome, and must not be recorded as one.
    WrongTarget {
        /// What this adapter integrates with.
        expected: Provider,
        /// What the target actually named.
        got: Provider,
    },
    /// This adapter is a skeleton: it compiles, documents what evidence
    /// its provider actually exposes, and refuses to fabricate an
    /// attempt it cannot really make. See each skeleton adapter's crate
    /// documentation for what is missing and why.
    NotImplemented {
        /// Which provider this is.
        provider: Provider,
        /// A short explanation of what is not yet implemented.
        reason: &'static str,
    },
    /// `intent`'s `groups` or `origin` could not be encoded into this
    /// adapter's wire format at all (for example: a group string outside
    /// the character set the provider's API accepts). This is a
    /// validation failure on input this crate already accepted more
    /// loosely than one specific provider requires, not a delivery
    /// outcome.
    InvalidIntent {
        /// A short explanation of what was invalid.
        reason: String,
    },
    /// An [`Attempt`] could not even be constructed — the operating
    /// system's randomness source is unavailable, so no identifier could
    /// be generated. Vanishingly rare, and never worth an attempt that
    /// records evidence under a predictable id instead.
    Identifier(String),
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidTarget { reason } => write!(f, "invalid target: {reason}"),
            Self::WrongTarget { expected, got } => {
                write!(
                    f,
                    "target names provider {got}, but this adapter integrates with {expected}"
                )
            }
            Self::NotImplemented { provider, reason } => {
                write!(f, "the {provider} adapter is not implemented: {reason}")
            }
            Self::InvalidIntent { reason } => {
                write!(f, "intent could not be encoded for this provider: {reason}")
            }
            Self::Identifier(why) => write!(f, "could not construct an attempt: {why}"),
        }
    }
}

impl std::error::Error for AdapterError {}

impl From<getrandom::Error> for AdapterError {
    fn from(e: getrandom::Error) -> Self {
        Self::Identifier(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_errors_render_a_readable_message() {
        let e = AdapterError::WrongTarget {
            expected: Provider::Radis,
            got: Provider::Fastly,
        };
        assert_eq!(
            e.to_string(),
            "target names provider fastly, but this adapter integrates with radis"
        );
    }
}
