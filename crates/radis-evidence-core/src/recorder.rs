//! [`Recorder`]: durable storage for an [`Intent`]'s [`Attempt`]s, and the
//! ordering law it exists to make possible.
//!
//! Three methods, not one, because the thing being recorded is not a
//! single snapshot — it is a lifecycle. [`crate::pipeline::execute`] calls
//! them in a fixed order — [`Self::record_intent`], then
//! [`Self::begin_attempt`], then [`Self::append_evidence`] for whatever
//! [`crate::Adapter::call`] observed — and a caller recording an
//! [`Evidence`] entry that arrives later still (a provider's own audit log,
//! observed minutes afterward; an independent afterwards-check, observed
//! later still) calls [`Self::append_evidence`] again, on its own, with no
//! method on this trait that lets it edit or replace anything already
//! written. That is what "evidence accumulates" means at the storage
//! layer. The pipeline separately checks preservation of the begun attempt.

use crate::attempt::Attempt;
use crate::evidence::Evidence;
use crate::id::AttemptId;
use crate::intent::Intent;

/// Durably record an [`Intent`]'s [`Attempt`]s and their accumulating
/// [`Evidence`], one append at a time.
///
/// Returning `Ok` from any method here is what licenses a caller to treat
/// that piece of the record as durable — and nothing else does. This is
/// the generic form of the law the prototype behind this design enforced
/// end-to-end: *no acknowledgment upstream without a committed record, and
/// no committed record without whatever happened downstream actually
/// having happened.* [`crate::pipeline::execute`] is what wires this trait
/// together with [`crate::Adapter`] in that order — see its docs for the
/// ordering itself.
///
/// A `Recorder` may under-report: if a call here fails, the caller
/// (correctly) cannot treat that piece of the record as durable, even
/// though the fact it describes may have genuinely happened. It must never
/// over-report: implementations must return an error if the requested
/// record was not durably written. This trait defines that obligation;
/// it cannot verify a third-party recorder's storage or an adapter's claims.
pub trait Recorder {
    /// Durably record `intent`, once, before any [`Attempt`] against it is
    /// begun.
    ///
    /// Idempotent: [`crate::pipeline::execute`] calls this on every
    /// attempt, including a fan-out that directs the same `Intent` at
    /// several [`crate::Target`]s through several `execute` calls, so an
    /// implementation must tolerate being asked to record the same
    /// `intent.id` with identical content more than once without erroring
    /// or duplicating rows. Reusing an ID for different content must fail.
    ///
    /// # Errors
    ///
    /// Returns [`RecordError`] if `intent` could not be committed durably.
    fn record_intent(&self, intent: &Intent) -> Result<(), RecordError>;

    /// Durably begin `attempt` — its identity, [`crate::Target`], and
    /// start time, plus its initial [`crate::EvidenceKind::Requested`]
    /// entry (`attempt.evidence`, at this point, holds exactly that one
    /// entry).
    ///
    /// Called *before* [`crate::Adapter::call`] makes any provider call.
    /// This is the seam that makes the ordering law precise: a crash after
    /// this returns `Ok`, but before the matching [`Self::append_evidence`]
    /// call, leaves a durable record that this process had decided to
    /// dispatch the operation — and says nothing about whether the
    /// provider ever saw it.
    ///
    /// # Errors
    ///
    /// Returns [`RecordError`] if `attempt` could not be committed
    /// durably, or if `attempt.id` was already begun.
    fn begin_attempt(&self, attempt: &Attempt) -> Result<(), RecordError>;

    /// Durably append one more [`Evidence`] entry to `attempt_id`, an
    /// attempt already begun.
    ///
    /// This is the operation that makes the whole model honest: evidence
    /// that only exists minutes (or longer) after the initial attempt — a
    /// provider's own audit-log record, an independently observed
    /// afterwards-check — is appended exactly this way, at whatever later
    /// moment it was actually observed, without ever touching (still less
    /// replacing) an entry already on file. Nothing implementing this
    /// trait may update or delete a previously appended entry.
    ///
    /// # Errors
    ///
    /// Returns [`RecordError`] if `evidence` could not be committed
    /// durably.
    fn append_evidence(
        &self,
        attempt_id: &AttemptId,
        evidence: &Evidence,
    ) -> Result<(), RecordError>;
}

/// Why a [`Recorder`] could not durably commit part of the record.
#[derive(Debug)]
pub struct RecordError(pub(crate) String);

impl RecordError {
    /// Construct an error from a description. Public so implementations
    /// outside this crate (a caller's own [`Recorder`], not only the ones
    /// this workspace ships) can report their own failures through the
    /// same type.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "could not durably commit the record: {}", self.0)
    }
}

impl std::error::Error for RecordError {}
