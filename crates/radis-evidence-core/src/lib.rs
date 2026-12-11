//! `radis-evidence-core`: the provider-neutral domain model `radis-evidence`
//! is built on.
//!
//! # Two planes
//!
//! RADIS is an **intent plane**: a specification for what an application
//! means when it says content changed, and what conformant delivery
//! infrastructure must do about it. `radis-evidence` is an **evidence
//! plane**: a record of what a piece of delivery infrastructure was
//! actually observed to do, independent of whether that infrastructure
//! speaks RADIS at all. The two are deliberately separate crates in
//! separate repositories, even though both now live under the OpenRADIS
//! umbrella. RADIS defines a contract; `radis-evidence` does not police
//! that contract or decide who conforms to it — it is a generic tool for
//! recording evidence about *any* delivery system, and RADIS's consumer
//! endpoint happens to be the one specification precise enough to
//! implement a real adapter against on day one (see `adapters/radis`).
//! Cloudflare, Fastly, CloudFront, and Akamai never spoke RADIS, and this
//! crate never speaks to them directly either: evidence about a vendor
//! CDN purge comes from translating `radis-vendor`'s own outcome types
//! (see `adapters/radis-vendor`), not from an HTTP client this crate
//! carries itself.
//!
//! # The model
//!
//! ```text
//! Intent   — what the application says changed
//!              (an id, an Origin, opaque group/tag identifiers)
//!                       │
//!                       │ directed at, by an Adapter
//!                       ▼
//! Target   — which delivery system one Attempt is aimed at
//!                       │
//!                       ▼
//! Attempt  — one directed action against one Target
//!              (an id, the Intent it is for, accumulated Evidence)
//!                       │
//!                       │ Recorder::begin_attempt, then Adapter::call and
//!                       │ Recorder::append_evidence append...
//!                       ▼
//! Evidence — one timestamped, typed observation
//!              (Requested, Accepted, ProviderRecorded, ProviderCompleted,
//!               FenceAcknowledged, ObservedAfterwards, AttemptFailed)
//!                       │
//!                       │ Assurance::from_evidence derives, never stores...
//!                       ▼
//! Assurance— the strongest level the accumulated Evidence supports,
//!              plus a separate, independent observed-afterwards flag
//! ```
//!
//! [`Assurance`] is deliberately not something an [`Adapter`] can set
//! directly. It is always computed from [`Attempt::evidence`]
//! ([`Assurance::from_evidence`]), so the only way to make an attempt say
//! it reached [`ProviderLevel::FenceAcknowledged`] is to have actually
//! recorded [`EvidenceKind::FenceAcknowledged`] evidence for it. The five
//! [`ProviderLevel`]s describe different provider guarantees; a provider
//! need not expose every level. [`Assurance::observed_afterwards`] is a
//! separate axis for independent observation, not a sixth provider level.
//!
//! # The ordering law
//!
//! [`pipeline::execute`] generalizes an earlier prototype's law —
//! *no acknowledgment upstream without a committed receipt, and no
//! committed receipt without the acknowledged event having actually
//! happened downstream* — into provider-neutral terms, and makes it exact
//! about *when* each fact becomes durable: validate, begin the attempt
//! (durably recording [`EvidenceKind::Requested`] before any provider
//! call), call the provider, then durably append whatever that call
//! observed. See [`pipeline::execute`]'s docs for the full six-step
//! sequence. A caller of `execute` may under-report (a failure to record
//! means the corresponding fact is not on file, even if it genuinely
//! happened at the provider); it may never over-report (there is no path
//! that returns `Ok` without every fact it describes having been durably
//! recorded first).
//!
//! # What this crate is not
//!
//! - **Not proof of anything.** Every level in [`ProviderLevel`], and
//!   [`EvidenceKind::ObservedAfterwards`] alongside it, is evidence — a
//!   record of what was observed, worth showing a colleague debugging an
//!   incident. None of it is cryptographic, none of it is tamper-evident,
//!   and none of it should be represented as proof to anyone who does not
//!   already trust whoever operates the [`Recorder`]. See
//!   `docs/THREAT-MODEL.md`.
//! - **Not a policy engine.** This crate records what an [`Adapter`]
//!   observed; it does not decide when to attempt something, how many
//!   times, or with what backoff. See [`Adapter`]'s docs on "no hidden
//!   retries."
//! - **Not a conformance credential.** `radis-evidence` records what
//!   happened; `radis-check` decides whether a consumer obeys the
//!   delivery profile. Those are different jobs, on purpose: an evidence
//!   record produced here — even one that reaches
//!   [`ProviderLevel::FenceAcknowledged`] — is not, and must never be
//!   treated as, a certificate that its subject conforms to anything.
//!   Conformance requires no permission from anyone, including from
//!   whoever operates this crate (delivery-profile §8.6); nothing here
//!   grants or gatekeeps it.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod adapter;
mod assurance;
mod attempt;
mod evidence;
mod id;
mod intent;
mod origin;
pub mod pipeline;
mod recorder;
mod target;
mod time;

pub use adapter::{Adapter, AdapterError};
pub use assurance::{Assurance, ProviderLevel};
pub use attempt::Attempt;
pub use evidence::{Evidence, EvidenceKind, Observation};
pub use id::{AttemptId, IntentId};
pub use intent::{Intent, IntentError};
pub use origin::{Origin, OriginError};
pub use pipeline::PipelineError;
pub use recorder::{RecordError, Recorder};
pub use target::{Provider, Target};
pub use time::Instant;
