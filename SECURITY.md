# Security policy

## Scope

`radis-evidence` is a library workspace: a domain model, a set of
delivery-system adapters, and a durable evidence store. It has no network
listener of its own and no authentication or authorization layer — those
are properties of whatever embeds it. Please keep that scope in mind when
deciding whether something is a security issue in this project versus in
your own deployment of it.

Things that *are* in scope for a security report here:

- A `Recorder` (in particular `radis-evidence-store`'s `SqliteRecorder`)
  returning `Ok` from `record_intent`, `begin_attempt`, or
  `append_evidence` without the data actually being durably written under
  the guarantees its own documentation describes.
- `SqliteRecorder::begin_attempt` committing an attempt's `Requested`
  entry *after* the matching `Adapter::call` has already made its
  provider call, rather than strictly before — the ordering
  `pipeline::execute` exists to guarantee.
- The `RadisAdapter` treating a response as `fence_acknowledged` when it
  was not an exact `204` from the configured target, including via a
  followed redirect.
- `adapters/radis-vendor` mapping `PurgeOutcome::AcceptedOperatorClaimedSynchronous`
  to anything other than `accepted`, or letting it become indistinguishable
  from `ConfirmedPurgeOutcome::Confirmed` in the recorded evidence.
- Any adapter fabricating `Evidence` for an attempt it did not actually
  make, or claiming a stronger `ProviderLevel` than the evidence it
  recorded supports.
- Memory-safety issues, despite `#![forbid(unsafe_code)]` being present in
  every crate in this workspace — a soundness hole in a safe-Rust
  abstraction, or in a dependency, is still worth reporting.
- Credential handling: any code path in this workspace that logs, stores,
  or otherwise persists a bearer token or other credential outside of
  using it to make the one request it was configured for.

Things that are explicitly out of scope, because this workspace makes no
claim about them (see `docs/THREAT-MODEL.md` for the full picture):

- Tamper-evidence, or the lack of it, in a `Recorder`'s storage. There is
  no cryptographic integrity mechanism here to have a vulnerability in.
- A provider lying about its own state (e.g. a compromised or
  misconfigured downstream returning a `204` for an invalidation it did
  not actually apply). `radis-evidence` trusts a provider's claim up to the
  level it reaches, by design — that is not a bug to report, it is the
  documented trust boundary.
- A vendor CDN's control-plane API itself. That surface belongs to
  [`radis-vendor`](https://github.com/openradis/radis-vendor) — report
  issues with a vendor purge call, or with `radis-vendor-core`'s own
  types, there.
- Denial of service against a caller-embedded service built on top of this
  workspace, unless the vulnerability is in code this workspace itself
  ships.

## Reporting a vulnerability

Please report security issues privately rather than opening a public
issue. Open a
[private security advisory](https://github.com/openradis/radis-evidence/security/advisories/new)
on the repository once it exists, or email **security@openradis.org** with
`radis-evidence` in the subject line.

Please include:

- Which crate(s) are affected.
- A minimal reproduction, ideally as a failing test against this
  workspace's own test harness.
- What you believe the correct behavior should be, and why — for this
  project in particular, "the record claims more than the evidence
  supports" is itself a valid class of vulnerability, not just memory
  safety or credential leakage.

We will acknowledge reports as promptly as we can and aim to have a fix,
or a public explanation of why something is working as intended, before
any public disclosure.
