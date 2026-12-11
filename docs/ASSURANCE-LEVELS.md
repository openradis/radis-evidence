# Assurance levels

This is the taxonomy `radis_evidence_core::ProviderLevel` and
`radis_evidence_core::Assurance` implement, in depth. If you read nothing
else in this document, read the rule at the top: **every level below
states both what it entitles you to conclude, and what it does not.**
Reading only the "entitles" half of any row is exactly the overclaiming
this taxonomy exists to prevent.

## The five provider levels are not a ladder every provider climbs

Ordering these five levels by strength is useful — `fence_acknowledged`
really does entitle more than `accepted` — but the ordering describes what
a level *would* entitle a reader to conclude if reached, not a sequence
every provider is expected to pass through. A provider either exposes
evidence for a given level or it does not, permanently, by the shape of
its own API. Fastly's surrogate-key purge is documented to be unlogged by
default; no amount of retrying, waiting, or clever polling will make it
produce `provider_recorded` evidence, because the evidence to observe
simply does not exist. That is not this adapter failing to reach further —
it is this adapter reporting honestly what its provider is capable of
showing.

## `observed_afterwards` is a second axis, not a sixth rung

`Assurance` carries `observed_afterwards` as an independent boolean-shaped
field, never as a value the five-level enum can take. This is a
type-system decision, not a documentation nicety: it makes it structurally
impossible to collapse "we independently observed something consistent
with this afterwards" into "the provider told us so." An attempt that
never got any provider-facing evidence beyond `requested` (a pure
transport failure, say) can still carry an afterwards-observation from an
out-of-band check, and an attempt that reached `fence_acknowledged` can
carry one too — the two facts are unrelated and both worth keeping.

## The levels

### `requested`

**Entitles:** the claim that this process had decided to dispatch this
operation, at a recorded instant — nothing more. `Attempt::new` records
this evidence immediately, in memory, and `pipeline::execute` durably
commits it (`Recorder::begin_attempt`) *before* making any call to the
provider, so a crash after that commit but before any provider response
still leaves this much on file. A crash any earlier — before that commit
completes — leaves nothing recorded at all; see `docs/ARCHITECTURE.md`'s
"Crash semantics" for the full breakdown of windows.

**Does not entitle:** any claim whatsoever about the provider's state. Not
that the provider has heard of this request. Not that it ever will.

### `accepted`

**Entitles:** the claim "the provider says it heard us" — an HTTP `2xx`
from a purge or invalidate call, a queued job id, an accepted enqueue.

**Does not entitle:** any claim that the provider has durably logged the
operation, that it will act on it, that it has acted on it, or that any
downstream cache or edge instance has changed behavior as a result.

**Providers that are expected to top out here:** Fastly's surrogate-key
purge, by design — see below.

### `provider_recorded`

**Entitles:** the claim "this operation is independently visible in the
provider's own records, not only in what this process remembers of the
API response it got" — for example, an audit-log entry with its own
queryable id, separate from the immediate purge-call response.

**Does not entitle:** any claim that the operation has actually been
carried out yet — only that it has been logged as requested or received.

### `provider_completed`

**Entitles:** the claim "the provider itself says this specific operation
ran to completion" — for example, CloudFront's `InProgress` transitioning
to `Completed` on a polled `GetInvalidation` call.

**Does not entitle:** any claim about what a client observed afterwards,
and does not entitle "every edge or cache instance behind this provider is
now consistent" unless the provider's own completion semantics say so.
This taxonomy trusts a provider's completion status exactly as far as that
provider's own documentation supports it, no further.

### `fence_acknowledged`

**Entitles:** the claim "a conformant consumer says the change was already
in effect at the moment it answered" — the strongest level this taxonomy
models, and the one RADIS's delivery profile defines precisely enough to
implement for real: an exact `204` on `/.well-known/radis/invalidate`
means the consumer had already applied the invalidation before writing
that status.

**Does not entitle:** "the underlying bytes were deleted" — RADIS's
delivery profile deliberately allows an invalidated representation to
remain stored for revalidation; "unservable without revalidation" is the
promise, "purged" is not. It also does not entitle any claim beyond the
specific consumer's actual conformance: this taxonomy trusts the
acknowledgment the same way the specification asks every caller to trust
it, with no independent verification beyond whatever a caller separately
records as `observed_afterwards`.

## Provider-by-provider reachability

| Provider | How evidence reaches this workspace | Reachable levels | Notes |
| --- | --- | --- | --- |
| RADIS-conformant consumer | `adapters/radis` speaks the wire protocol directly | `requested`, `fence_acknowledged` (exact `204`); `accepted`/`provider_recorded`/`provider_completed` are not distinguished by this adapter, since the profile's acknowledgment is binary — either exactly `204`, or not a fence at all | The one adapter this workspace implements against a real wire protocol. |
| Cloudflare | `adapters/radis-vendor` translates a `radis-vendor` `PurgeOutcome` | `accepted` only, **by provider design** | `radis-vendor` acknowledges receipt only — see its `docs/PROVIDER-TRUTH.md` for the cited current-documentation basis. |
| Fastly | `adapters/radis-vendor` translates a `radis-vendor` `PurgeOutcome` | `accepted` only, **by provider design** | Fastly's own documentation states surrogate-key purges are not logged by default. This is the clearest case for why a caller needs its own durable evidence log: Fastly's own systems may have nothing to say about a purge after the fact. |
| CloudFront | `adapters/radis-vendor` translates a `radis-vendor` `ConfirmedPurgeOutcome` | `accepted`; `provider_completed` genuinely reachable, because `radis-vendor`'s CloudFront adapter is the one `ConfirmingVendorAdapter` that polls `GetInvalidation` to `Completed` | The one non-RADIS provider with a real, directly-observed completion state — see `radis-vendor`'s docs for the polling contract. |
| Akamai | `adapters/radis-vendor` translates a `radis-vendor` `PurgeOutcome` | `accepted` only | `radis-vendor`'s Akamai adapter acknowledges receipt only; see its `docs/PROVIDER-TRUTH.md`. |
| Bunny | `adapters/radis-vendor` translates `PurgeOutcome`; target uses `Provider::Bunny` | `accepted` only | Locator identifies the Pull Zone; local stubs do not prove live propagation. |
| Myra | `adapters/radis-vendor` translates `PurgeOutcome`; target uses `Provider::Myra` | `accepted` only | Locator identifies the configured domain; resource selection and read verification remain separate. |
| Custom (operator-configured) | `adapters/radis-vendor` translates a `radis-vendor` `PurgeOutcome` | `accepted` always; an operator-declared claim of synchronous completion is recorded *as* an operator claim, at `accepted` — never `provider_completed` | See `adapters/radis-vendor`'s own docs for why `PurgeOutcome::AcceptedOperatorClaimedSynchronous` must never be read as `ConfirmedPurgeOutcome::Confirmed`. |

This workspace carries no vendor HTTP client of its own for any vendor
row below RADIS: what a vendor purge API actually returns, and the
verification status of each claim, is `radis-vendor`'s to document (its
`docs/PROVIDER-TRUTH.md`) and this crate's `adapters/radis-vendor` only
ever maps the outcome types that project's own adapters already produced.
None of these vendor mappings reach `fence_acknowledged` — no vendor purge API defines
an acknowledgment as strong as RADIS's exact `204`, which is the entire
reason `adapters/radis` exists as this workspace's one direct wire-protocol
implementation.

## What none of this is

None of the above is proof of anything, in the sense a court or an
adversarial counterparty would require. It is evidence in the ordinary
operational sense: something you would show a colleague debugging an
incident, recorded honestly about what this process actually observed.
See `docs/THREAT-MODEL.md` for exactly what that does, and does not,
protect against.

Provider identity is independent of assurance. Use `Provider::Custom` with an
explicit locator for an operator-defined endpoint; do not label it as RADIS just
because it returned a numeric 204. New identities serialize as `bunny`, `myra`
and `custom`; existing provider spellings are unchanged. Older readers that do
not know these variants will reject them, so upgrade evidence readers before
recording the new identities. The CLI still dispatches only the RADIS adapter;
vendor outcomes are recorded through the embedding API after the actual call.
