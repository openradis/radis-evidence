# Architecture

## Two planes, and why the boundary is a repository boundary

Delivery infrastructure — CDNs, edge caches, purge and invalidation APIs —
sits between an application and the people it serves. Two different
questions can be asked about it, and they have different owners, different
audiences, and different failure modes if conflated:

1. **What does the application mean, and what must conformant
   infrastructure do about it?** This is an **intent plane**. It is a
   specification: a contract that infrastructure implements and that
   applications can rely on. [RADIS](https://github.com/openradis) is one
   such specification. Getting this wrong looks like: infrastructure that
   claims conformance but does not behave as specified, or a specification
   vague enough that "conformant" stops meaning anything in particular.

2. **What did a piece of infrastructure actually do, as observed from
   outside it?** This is an **evidence plane**. It is a record: a durable
   log of attempts and observations, kept by whoever needs to answer "did
   this actually happen" later — during an incident, an audit, or a
   customer escalation. Getting this wrong looks like: a record that
   claims more than it actually observed, or no record at all for a
   provider that never promised one.

radis-evidence is the second thing, on purpose, and deliberately not the
first. It lives in its own repository under the OpenRADIS project, with a
separate audience from the specification itself: RADIS is read by people
implementing or evaluating conformant infrastructure, radis-evidence by
people who need to know what actually happened, on any infrastructure,
conformant to any specification or none. The repository boundary survives
even though both now share a maintainer and a project name, because the
distinction it protects has nothing to do with organizational ownership: a
specification does not need to know how evidence about it is stored, and
an evidence-recording tool must not need a provider to conform to any
particular specification before it can honestly record what that provider
did. See the crate root docs' "Not a conformance credential" for the
sharpest form of this: an evidence record produced here is never a
certificate that its subject obeys the profile, regardless of who
maintains either project.

This separation is why RADIS is *one adapter* in this workspace rather
than the architecture radis-evidence is built around. The RADIS adapter is
implemented "for real" (see `adapters/radis`) because RADIS's delivery
profile happens to define its acknowledgment precisely enough to
code against without vendor credentials — not because RADIS occupies any
special position in the type system. `radis-evidence-core` has no RADIS-
specific types, no RADIS-specific error variants, and no dependency on any
RADIS crate. A caller who never touches the RADIS adapter loses nothing:
the domain model, the ordering law, and the durable store all work
identically for a provider RADIS has never heard of.

Evidence about a vendor CDN purge (Cloudflare, Fastly, CloudFront, Akamai)
follows the same "no special position" rule, by a different route:
`adapters/radis-vendor` does not speak to any vendor's API. It translates
the `PurgeOutcome` / `ConfirmedPurgeOutcome` values a *sibling* project,
`radis-vendor`, already produced by actually calling one — see that
adapter's own module docs for the mapping, and in particular for how it
keeps an operator's own claim of synchronous completion
(`PurgeOutcome::AcceptedOperatorClaimedSynchronous`) from silently becoming
something `radis-vendor` itself observed
(`ConfirmedPurgeOutcome::Confirmed`). `radis-evidence-core` carries no
vendor HTTP client and never will; §9 of RADIS's delivery profile is
explicit that no compliant implementation bundles one, and this workspace
follows the same discipline even though it is not itself a delivery-profile
implementation.

## The model

```text
Intent   — what the application says changed
Target   — which delivery system one Attempt is aimed at
Attempt  — one directed action against one Target
Evidence — one timestamped, typed observation about that Attempt,
           appended durably as it is observed — not necessarily all at
           the same moment
Assurance— the strongest level the accumulated Evidence supports, as of
           whenever it is asked
```

### `Intent`

An `Intent` names an `Origin` (a normalized URI origin — see
`radis-evidence-core::origin`) and a set of opaque group/tag identifiers,
scoped to that origin. It carries no delivery-system detail: the same
intent can be directed, by any number of separate `Attempt`s, at any
number of `Target`s, and none of that fan-out is `Intent`'s concern. Its
`groups` are stored exactly as given — never deduplicated, reordered, or
rewritten — because "exact intent" is a design law here, not an accident:
a record that quietly changed what was asked for would no longer describe
what actually happened, which defeats the entire purpose of an evidence
plane.

### `Target` and `Provider`

A `Target` names which `Provider` (RADIS, Cloudflare, Fastly, CloudFront,
Akamai, ...) an `Attempt` is directed at, and an adapter-defined `locator`
— a URL for RADIS, a zone id for Cloudflare, a distribution id for
CloudFront. This is deliberately untyped beyond a string: forcing one
shape onto "where to act" across five unrelated APIs would either lose
information or invent structure this crate has no business inventing.

### `Attempt` and `Adapter`

An `Attempt` is one directed action against one `Target`, made through one
`Adapter` implementation. Every `Attempt` begins, in memory, with a
`Requested` evidence entry — this is baked into `Attempt::new` itself, not
left to individual adapters to remember. Whether that entry survives a
crash depends on what happens next: see "`Recorder` and the ordering law"
below for exactly when it becomes durable, and "Crash semantics" for the
precise claim a durable `Requested` entry does and does not support.

`Adapter` is split into two methods, not one, for the same reason:
`Adapter::validate` decides whether an attempt can even begin — no network
call, no `Attempt` constructed yet — and `Adapter::call` makes the one
provider call this attempt consists of, given an `Attempt` the caller has
already begun. Splitting the trait this way gives `pipeline::execute` a
real seam to durably record `Requested` *between* the two, which a single
`attempt(intent, target) -> Result<Attempt, AdapterError>` method (this
crate's original shape) could never expose: everything `validate` and
`call` together would have done was invisible to a caller until the whole
thing returned.

An `Adapter` makes **exactly one** provider call per `Adapter::call`
invocation: no hidden retries. Retrying is a policy decision — how many
times, with what backoff, on which failures — that belongs to whatever
calls the adapter, which can see the resulting evidence and decide. An
adapter that retried internally would hide that decision somewhere no
caller could see or configure, and would make "one attempt" in the
evidence log mean something different from one actual network call.

`Adapter::call` always appends evidence for essentially every real-world
outcome — including a timeout, a connection failure, or a response the
adapter does not recognize as any assurance level at all. Those are
recorded as `AttemptFailed` evidence, never silently dropped: a failed
attempt is itself a fact worth a durable record. `Adapter::validate`'s
`Err` is reserved for the cases where no attempt should be made at all — a
misrouted `Target`, an intent this adapter's wire format cannot encode, or
(see `AdapterError::NotImplemented`) an adapter that documents itself as
unable to make a real attempt at all yet. Conflating "we tried and it
failed" with "we never tried" would make a caller's error handling unable
to tell the two apart, which is exactly the ambiguity an evidence plane
exists to remove.

### `Evidence` and `Assurance`

`Evidence` is a timestamped, typed observation appended to an `Attempt`.
It is append-only in both senses that matter: nothing in this workspace
edits or removes an entry once recorded in memory, and
`radis-evidence-store` persists that append-only shape all the way to
disk — see "Three append-only-shaped tables" below. `Assurance` is always
*computed* from the accumulated evidence (`Assurance::from_evidence`) —
there is no constructor that lets an adapter, or anyone else, assert an
assurance level directly. This is the single most load-bearing design
decision in the crate: the only way to make an `Attempt` say it reached
`fence_acknowledged` is to have actually recorded `FenceAcknowledged`
evidence for it, and — because evidence can accumulate long after the
first commit — an attempt's assurance can *grow* over its lifetime as
later evidence (a provider's audit log, an independent afterwards-check)
is appended, never by anything asserting a stronger claim outright. See
`docs/ASSURANCE-LEVELS.md` for the taxonomy itself.

### `Recorder` and the ordering law

A `Recorder` durably records an `Intent`'s `Attempt`s and their
accumulating `Evidence`, one append at a time — three methods, not one:
`record_intent` (idempotent, called once per intent even across a fan-out
to several targets), `begin_attempt` (the attempt's identity plus its
initial `Requested` entry), and `append_evidence` (every entry after
that, including ones observed long after the first two calls returned).
`radis_evidence_core::pipeline::execute` wires an `Adapter` and a
`Recorder` together in one fixed, six-step order:

1. `Adapter::validate` — nothing recorded yet.
2. `Attempt::new` — `Requested`, in memory.
3. `Recorder::record_intent`, then `Recorder::begin_attempt` — `Requested`
   becomes durable. **Still before any provider call.**
4. `Adapter::call` — the one provider call, appending evidence in memory.
5. `Recorder::append_evidence` — each entry step 4 produced becomes
   durable.
6. Return the attempt.

This is the provider-neutral form of the rule an earlier, RADIS-specific
prototype enforced end-to-end — *no acknowledgment upstream without a
committed record, and no committed record without whatever happened
downstream actually having happened* — made more precise than that
prototype's own two-step shape, because a `Recorder` here is no longer
one snapshot commit but a sequence of durable appends. A crash between
step 3 and step 5 loses the evidence step 4 would have produced, not the
attempt's real-world effect; a caller that sees no successful return can
safely retry the whole intent, because under-reporting is recoverable and
over-reporting is not. Concretely: `execute` returns `Ok` only if every
`Recorder` call along the way actually succeeded — an attempt that
reached `fence_acknowledged` but whose final `append_evidence` call
failed is reported to the caller as a failure, exactly as if that
evidence had never been observed, because as far as anything durable is
concerned, it has not.

Evidence recorded independently of `pipeline::execute` — `adapters/radis-vendor`'s
manual wiring (see its module docs), or a later `append_evidence` call
for a provider's own audit-log record or an out-of-band afterwards-check —
follows the same shape by hand: `record_intent` and `begin_attempt` before
any provider call happens, `append_evidence` for whatever is observed,
whenever it is actually observed. Nothing requires that later append to
happen soon; the whole point of the append-only schema is that it need
not.

### Three append-only-shaped tables

`radis-evidence-store` persists this model as three tables —
`intents(id, origin, created_at_ms, record)`,
`attempts(id, intent_id, provider, started_at_ms, target)`,
`evidence(seq, attempt_id, observed_at_ms, kind, record)` — rather than
one row per `Attempt`. An earlier version of this store wrote an entire
`Attempt` as one immutable JSON row and rejected committing the same
attempt id twice; that could not represent a `provider_recorded` audit-log
entry or an `observed_afterwards` check arriving after the fact, because
both are *inherently* later evidence and a snapshot store has nowhere to
put them. `evidence` rows are strictly append-only — a fresh row per
`Recorder::append_evidence` call, `seq` auto-incrementing, nothing ever
updated or deleted — and every read (`recent`, `attempts_for_intent`,
`attempt_by_id`) reconstructs an `Attempt` by joining its evidence rows
back in and handing back the plain type, so `Attempt::assurance` still
recomputes from exactly what is durably on file. No cached `ProviderLevel`
or `observed_afterwards` column exists anywhere in this schema.

## What "admission bounds" means here, for an embedder

An earlier, RADIS-specific prototype of this idea ran as a standing HTTP
service and bounded how many invalidations it would admit concurrently,
refusing to accept more work than it could durably commit — a form of
backpressure, not a queue. `radis-evidence-core` is a library, not a service:
it has no listener and no inbound request concurrency of its own to bound.
The concern does not disappear, though; it moves to whoever embeds this
workspace behind a service boundary. If you call `pipeline::execute` from
request-handling code, apply the same discipline the prototype did:

- bound how many concurrent `execute` calls you admit, and refuse
  (immediately, not by queueing) once that bound is reached, rather than
  letting an unbounded burst of callers each launch their own network call
  and fsync;
- if a `Recorder`'s commit involves a blocking I/O operation (as
  `radis-evidence-store`'s fsync-backed commit does) and you are calling
  `execute` from an async runtime, run the commit off the runtime's own
  worker threads (Tokio's `spawn_blocking`, or equivalent) so one slow
  fsync cannot starve unrelated work sharing that thread.

Neither of these is `radis-evidence-core`'s job to enforce, because neither
is expressible generically: what "too much concurrency" means, and what
async runtime (if any) a caller uses, are properties of the embedding
service, not of the evidence model.

## Crash semantics

Because `pipeline::execute` durably records in the six-step order "`Recorder`
and the ordering law" describes above, and because
`radis-evidence-store`'s writes are `synchronous = FULL` (fsynced before
each call returns — see that crate's documentation), the possible failure
windows line up with those steps precisely:

- **Crash before `Adapter::validate` returns, or before `Attempt::new`
  runs.** Nothing is recorded. If the underlying delivery action
  nonetheless took effect at the provider, that fact is unrecorded until
  the intent is retried (or never, if it is not). This is a real gap, and
  no evidence — not even `Requested` — exists yet to close it, because
  nothing durable has happened yet.
- **Crash after `Recorder::begin_attempt` returns `Ok`, but before
  `Adapter::call` runs (or before its resulting `Recorder::append_evidence`
  call returns).** A `Requested` entry is durably on file. This is the
  entry `Attempt::new` records immediately, in memory, and
  `pipeline::execute` commits *before* touching the network — so a crash
  here says exactly one thing: this process had decided to dispatch the
  operation. It does not say the provider ever saw it, and no earlier
  draft of this document (or of `ProviderLevel::Requested`'s own doc
  comment) should be read as claiming otherwise. Whether the provider
  acted on the request anyway is unknown until the intent is retried.
- **Crash between `Adapter::call` returning and its evidence's
  `Recorder::append_evidence` call returning `Ok`.** The provider call's
  real-world effect happened, but the evidence describing it is lost —
  `Requested` alone remains on file. This is the prototype's original
  crash window, unchanged in shape: under-reporting, never over-reporting.
- **Crash during any individual `Recorder` write.** SQLite's own
  crash-safety guarantees under `synchronous = FULL` apply to each write
  independently: either that row is durable or it is as if it never
  started, never a torn or partial row — and because `evidence` rows are
  independent, a crash during one write can never corrupt or roll back a
  `Requested` (or any other) entry an earlier write already committed.

In every window, what can be lost is *evidence of* something that
happened — never a false record of something that did not.
