# Threat model

This document says, plainly, what an radis-evidence record is evidence of,
what it is not, and who it trusts. If you are deciding whether radis-evidence
is the right tool for a given use case, this is the document to read
before any other.

## What a record is evidence of

A recorded `Attempt`, with its accumulated `Evidence`, is evidence that
**this process** observed a specific sequence of things at specific
instants, and durably committed that observation before reporting success
to anything upstream of it. That is the entire claim. It is evidence in
the ordinary operational sense — something worth showing a colleague
debugging an incident, or consulting during a postmortem — not evidence in
the cryptographic or legal sense.

## What a record is not evidence of

- **Not proof of anything.** The word does not appear anywhere in this
  workspace as a claim about what a record establishes, and it should not
  appear that way in anything built on top of it either. Evidence of an
  acknowledgment is not proof that whatever it describes is permanent,
  correct, or complete.
- **Not tamper-evidence.** `radis-evidence-store`'s durable SQLite file (or
  any other `Recorder` implementation) has no signature, no hash chain, no
  append-only enforcement, and no tamper-detection of any kind. Anyone
  with write access to the store — the operator, or anyone who compromises
  the host it runs on — can insert, edit, or delete rows without this
  workspace ever noticing. This is a deliberate scope boundary. Adding
  cryptographic tamper-evidence would be a meaningful project of its own,
  layered on top of a `Recorder`, not a feature this one provides.
- **Not proof the provider was telling the truth.** Every level in
  `ProviderLevel` is *trust extended to the provider's own claim* — an
  HTTP status, a completion flag, an audit-log entry the provider itself
  produced. If the provider is misconfigured, lies about its own state, or
  is itself compromised, evidence recorded here can honestly describe an
  acknowledgment that turns out not to correspond to reality. This
  workspace has no independent means of verifying a provider's claim
  beyond whatever a caller separately records via
  `EvidenceKind::ObservedAfterwards` — itself one observation from one
  vantage point at one moment, not a second source of ground truth.
- **Not durable against untrusted storage.** `synchronous = FULL`
  (`radis-evidence-store`'s pragma) promises a committed row survives a power
  cut on a correctly functioning local durable filesystem that honors
  flush semantics. It says nothing about storage that lies about having
  flushed, a corrupted disk, or a host that loses its underlying storage
  entirely.
- **Not a substitute for the provider's own audit trail**, where one
  exists and is trustworthy. radis-evidence is a second, independent record
  from the caller's own vantage point — valuable precisely because some
  providers (Fastly's surrogate-key purge, notably) offer no trustworthy
  trail of their own to substitute for.

## Who is trusted

- **The operator of the `Recorder`.** Whoever runs the process that calls
  `Recorder::record_intent`, `Recorder::begin_attempt`, or
  `Recorder::append_evidence`, and whoever has filesystem (or equivalent) access to
  wherever it stores data, is fully trusted. A record is only as
  trustworthy as its operator. If you need evidence that survives an
  untrusted or adversarial operator, this is the wrong tool as it stands —
  it would need to be built on top of this one (append-only storage,
  signing, external attestation), not instead of it.
- **The provider, up to the level actually reached.** Trusting an
  `accepted` claim means trusting that the provider's API response was
  honest about having received the request. Trusting `fence_acknowledged`
  means trusting that the provider actually implements the specification
  its acknowledgment claims to conform to. This workspace extends exactly
  that much trust, and no more — see `docs/ASSURANCE-LEVELS.md` for what
  each level does and does not entitle a reader to conclude.
- **The adapter's own honesty.** Nothing prevents a badly written
  third-party `Adapter` implementation from recording `EvidenceKind`
  values that misrepresent what it actually observed — the type system
  prevents an `Assurance` from claiming more than the *recorded* evidence
  supports, but it cannot verify that the recorded evidence itself is
  true. Adapters in this workspace are written to record only what they
  actually observed, and are reviewed accordingly; an adapter you bring in
  from elsewhere carries whatever trust you extend to its author.

## What is explicitly out of scope

- Cryptographic signing, hashing, or any tamper-evidence mechanism.
- Authentication or authorization of who may call any `Recorder` method —
  that is a property of whatever embeds this workspace, not of the
  workspace itself.
- Detecting or compensating for a lying storage layer.
- Verifying a provider's claim independently of the provider's own
  response — beyond the caller-driven, best-effort
  `EvidenceKind::ObservedAfterwards` path.
- Retention, redaction, or export policy for stored evidence. A
  `Recorder` records; what happens to old records is the embedder's
  decision.

None of these are omissions this workspace intends to fill later inside
its own scope. They are the boundary of what "an honest, durable record of
observed delivery evidence" means, stated so nobody has to discover it the
hard way.
