# radis-evidence


The SQLite store and the CLI require Rust 1.89 or later. They use bundled
SQLite from the patched 3.54 series or later. The evidence model and HTTP
adapters retain their Rust 1.85 minimum. Existing database files use the
same schema.

> **Experimental / unreleased.** Source for inspection and local experiments;
> there is no stable tag or published crate yet. Evidence
> produced here is not a conformance credential.

> **Evidence for what happened after content changed.**

`radis-evidence` is a provider-neutral Rust workspace, part of
[OpenRADIS](https://github.com/openradis), for recording honest evidence
about delivery infrastructure — CDNs, edge caches, invalidation APIs —
after an application says something changed. It does not tell
infrastructure what to do; it durably records what a piece of
infrastructure was actually observed to do, and it is exact about the
difference between "the provider told us so" and "we independently
observed something consistent with it."

## Experimental API boundary (October 4 review)

Evidence is an observation reported by a trusted adapter, not proof that the
remote event happened. A recorder implementation is responsible for durable
writes. The pipeline now rejects adapter changes to the begun identity or
existing evidence; it cannot verify whether newly appended observations are
truthful. An adapter-contract error may follow a real provider action: the
initial `Requested` record remains, and callers must not infer rollback.

Intent IDs may be retried only with identical content. Reusing an ID for a
different intent fails. Public-field edits are validated before execution and
SQLite recording, and deserialization validates groups and origins. Invalid
historical serialized records now fail to load rather than silently bypassing
those checks; retain the original file and investigate instead of deleting it.
Origin parsing preserves URI authority spelling apart from scheme/host case
and default ports; it does not apply URL navigation or abbreviated-IPv4
normalization. Submit internationalized hosts in their ASCII URI form.


## Building experimental sources

Check out [radis-vendor](https://github.com/openradis/radis-vendor)
beside `radis-evidence`. Cargo resolves the whole workspace, including the
vendor adapter, even when building just the CLI. The lockfile uses
[radis-core 0.1.0](https://crates.io/crates/radis-core/0.1.0) from crates.io.
Only the experimental `radis-vendor-core` needs a local override.

Run from the root of `radis-evidence` and record both Git revisions with
any results. The override applies only to the command that supplies it.

```sh
cargo build --locked -p radis-evidence-cli \
  --config 'patch.crates-io.radis-vendor-core.path="../radis-vendor/crates/radis-vendor-core"'
```

## What this is, and what it is not, inside OpenRADIS

`radis-evidence` is part of OpenRADIS. There is no separate brand, no
separate organization, and no claim of independence — that claim would be
false, and a project whose whole point is honest evidence has no business
making a false claim about itself. Everything here is open source; nothing
is withheld behind a commercial tier. Its records describe observations;
they do not authorize an action, certify conformance or establish a business
outcome.

Being part of OpenRADIS creates exactly the kind of risk this project
exists to be honest about, so it is worth saying plainly rather than
leaving implicit: **`radis-evidence` records what happened; [`radis-check`](https://github.com/openradis/radis-check)
evaluates the profile's behavioral suite against a consumer.** A complete
Consumer Profile claim also requires the implementation's own parsing evidence,
the same build and effective configuration, and all applicable normative
obligations. Those are
different jobs, done by different tools, and conflating them would open a
back door for exactly the kind of gatekeeping this workspace's own honesty
rules exist to prevent. An evidence record produced here — even one that
reaches `fence_acknowledged`, the strongest level this taxonomy models —
is **not a conformance credential**. It says what one process observed,
nothing about whether its subject satisfies the profile's normative
requirements, and conformance requires no permission from anyone,
including from whoever operates this software (delivery-profile §8.6:
"nothing here requires permission, registration, or coordination").
Nothing in how this project is funded, or in who maintains it alongside
the specification, changes that.

## Two planes

- **The intent plane** is a specification for what an application means
  when it says content changed, and what conformant delivery
  infrastructure must do about it. [RADIS](https://github.com/openradis)
  is one such specification.
- **The evidence plane** is a record of what delivery infrastructure was
  actually observed to do, independent of whether that infrastructure
  speaks any particular specification at all. `radis-evidence` is the
  evidence plane.

The two are deliberately separate crates in separate repositories, even
under one project. RADIS defines a contract; `radis-evidence` does not
police that contract, extend it, or decide who satisfies it. It is a
generic tool for recording evidence about the named providers and operator-defined
custom delivery systems. `Provider::Bunny`, `Provider::Myra` and `Provider::Custom`
retain those identities in each target and stored attempt; custom target locators
must identify the actual endpoint or operator-defined scope. Naming a provider
does not install an adapter or establish its completion semantics. RADIS's
out-of-band invalidation endpoint happens to be the one specification
precise enough to implement a real adapter against without vendor
credentials — see [`adapters/radis`](adapters/radis) — but it is one
adapter among several, not the architecture. Cloudflare, Fastly,
CloudFront, and Akamai never spoke RADIS and never need to for this
workspace to record honest evidence about them; see
[`adapters/radis-vendor`](adapters/radis-vendor) for how.

## The model

```text
Intent   — what the application says changed
              (an id, an origin, opaque group/tag identifiers)
Target   — which delivery system one Attempt is aimed at
Attempt  — one directed action against one Target
Evidence — one timestamped, typed observation about that Attempt
Assurance— the strongest level the accumulated Evidence supports
```

An `Attempt` accumulates `Evidence` and never edits or discards it — and
that accumulation is not only an in-memory property: `radis-evidence-store`
persists `intents`, `attempts`, and `evidence` as three append-only-shaped
tables, so evidence that only exists minutes (or longer) after the initial
attempt — a provider's own audit-log record, an independently observed
afterwards-check — can be durably appended without ever touching a row
already on file. `Assurance` is always *computed* from that evidence, never
asserted directly and never cached — there is no code path anywhere in this
workspace that lets an adapter claim a stronger level than what it actually
recorded. See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the full
model and [`docs/ASSURANCE-LEVELS.md`](docs/ASSURANCE-LEVELS.md) for the
taxonomy in depth.

## The assurance taxonomy

| Level | What it means | What it does *not* entitle |
| --- | --- | --- |
| `requested` | We formed the intent, directed an attempt at a target, and recorded that fact. | No claim about the provider at all. |
| `accepted` | The provider's API acknowledged receiving the request. | Not that it was logged, acted on, or completed. |
| `provider_recorded` | The provider exposes, and we observed, a durable record of the operation independent of the API response. | Not that the operation was actually carried out yet. |
| `provider_completed` | The provider's own status field reported the operation finished. | Not what a client observed afterwards, and not "every edge is now consistent" unless the provider says so. |
| `fence_acknowledged` | The consumer acknowledged, via a status a specification defines to mean this, that the change was **already applied** before the acknowledgment was sent. | Not that bytes were deleted — a specification can define this to mean unservable-without-revalidation, not erased. |

`observed_afterwards` is a **separate axis**, not a sixth rung: it is our
own independent, subsequent observation, never a provider claim, and it
can be present or absent regardless of which level (if any) a provider
reached. These levels are also **not a single ladder every provider
climbs** — a provider either exposes evidence for a given level or it does
not. Fastly's surrogate-key purge is documented to top out at `accepted`
*by design*, and that is not a deficiency; it is the clearest reason this
workspace exists. See `docs/ASSURANCE-LEVELS.md` for the full
provider-by-provider reachability table.

## Workspace layout

```text
crates/
  radis-evidence-core   provider-neutral domain model: Intent, Target,
                         Attempt, Evidence, Assurance, Adapter, Recorder,
                         and the ordering-law pipeline
  radis-evidence-store   a durable, fsynced SQLite Recorder, backed by
                         three append-only-shaped tables
  radis-evidence-cli     the `radis-evidence` binary — record, observe,
                         show, recent; see "Try it" below
adapters/
  radis                  implemented for real — see "Why RADIS" below
  radis-vendor            translates radis-vendor's PurgeOutcome /
                          ConfirmedPurgeOutcome into evidence — no vendor
                          HTTP client of its own, ever
```

## Why RADIS is implemented for real, and vendor CDNs are not

Implementing an adapter honestly requires knowing exactly what a provider
promises, in public documentation precise enough to code against without
vendor credentials. RADIS's delivery profile defines its out-of-band
invalidation endpoint's acknowledgment unusually precisely: an exact `204`
means the invalidation was applied before the acknowledgment (§5.3.1):
later reuse of an affected response needs successful validation, although
a response already in flight may still finish. That bar is
implementable and testable without an account anywhere, so
[`adapters/radis`](adapters/radis) speaks the wire protocol directly.

Cloudflare, Fastly, CloudFront, and Akamai each have real, useful purge
APIs, but this workspace does not carry a client for any of them — that
work belongs to [`radis-vendor`](https://github.com/openradis/radis-vendor),
a sibling project whose entire job is vendor control-plane integration.
[`adapters/radis-vendor`](adapters/radis-vendor) consumes the outcome
types `radis-vendor` already produced (`PurgeOutcome`,
`ConfirmedPurgeOutcome`) and maps each variant onto the assurance level it
honestly supports — including keeping an operator's own claim of
synchronous completion (`PurgeOutcome::AcceptedOperatorClaimedSynchronous`)
distinct from `radis-vendor` actually having observed completion
(`ConfirmedPurgeOutcome::Confirmed`), so the stronger claim can never
silently become the weaker one's evidence.

## The ordering law

`radis_evidence_core::pipeline::execute` generalizes the rule
`radis-evidence` is built around, and is exact about *when* each fact
becomes durable: validate, durably begin the attempt (recording
`Requested` — **before** any provider call is made), call the provider,
then durably append whatever that call observed. A crash between "durably
begin" and "durably append" leaves exactly one thing on file — this
process had decided to dispatch the operation — and says nothing about
whether the provider ever saw it. A caller may under-report (a failure to
record means the corresponding fact is not on file, even if it genuinely
happened at the provider); it may never over-report (there is no path
that returns success without every fact it describes having been durably
recorded first). See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)'s
"Crash semantics" for the full breakdown.

## Try it

`radis-evidence-cli` is the smallest usable CLI over this workspace: no
dashboard, no server, four subcommands, JSON on stdout. Record an attempt
against a **real RADIS-conformant consumer** — the reference edge:

```console
$ cargo install --locked --path crates/radis-evidence-cli \
    --config 'patch.crates-io.radis-vendor-core.path="../radis-vendor/crates/radis-vendor-core"'

$ radis-edge \
    --listen 127.0.0.1:8099 \
    --origin 127.0.0.1:3000 \
    --auth-token demo-secret \
    --invalidate-origin http://127.0.0.1:8099 &

$ radis-evidence record \
    --db ./evidence.sqlite3 \
    --origin http://127.0.0.1:8099 \
    --group product:42 \
    --provider radis \
    --token demo-secret \
    --locator http://127.0.0.1:8099/.well-known/radis/invalidate
{
  "intent": { "id": "...", "origin": "http://127.0.0.1:8099", "groups": ["product:42"], ... },
  "attempt": { "id": "01M0...", "evidence": [ ... ], ... },
  "assurance": {
    "provider_level": "fence_acknowledged",
    "provider_level_basis": [ { "observed_at": "...", "kind": { "kind": "fence_acknowledged", ... } } ],
    "observed_afterwards": false,
    "observed_afterwards_basis": []
  }
}
```

The `--origin` you record must be allowed by the edge's
`--invalidate-origin` allowlist. A well-formed request naming a forbidden
origin receives `403`, not a fence acknowledgment. Separately, an allowed
origin can still name the wrong cache namespace: for example, an allowed
`https` origin cannot match responses stored by an edge configured with
`--external-scheme http`. That authorized invalidation can truthfully return
`204` while matching no stored content. `radis-edge` warns at startup about
such a scheme mismatch. Verify the next read as well as the acknowledgment;
the status alone cannot establish that the intended content was affected.

### What `fence_acknowledged` does and does not mean

The RADIS adapter validates an absolute HTTP(S) locator with the exact
`/.well-known/radis/invalidate` path and no userinfo, query or fragment. It does
not follow redirects. An arbitrary `/noop` endpoint returning 204 is therefore
rejected before recording a requested attempt or making a network call.

It means: **we observed an endpoint return the status whose specified
semantics are a fence.** That conclusion is exactly as trustworthy as the
endpoint's conformance, and no more. `radis-evidence` records what was
observed; it cannot verify that a consumer did what its status code claims.

This is why the primary example above uses a real edge, and why the
following is *not* offered as the quickstart:

```console
$ python3 -c '
import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.send_response(204); self.end_headers()
http.server.HTTPServer(("127.0.0.1", 8099), H).serve_forever()
' &
```

**Protocol-shape-only test server. It does not apply an invalidation and
therefore does not demonstrate a fence.** It exists solely to exercise the
adapter's status mapping. Pointed at this, the CLI will still report
`fence_acknowledged` — which is the point, and the most useful thing in this
README: a server that returns `204` without touching a cache is the perfect
false-acknowledgment implementation, and no amount of evidence *about the
response* can tell it apart from a conformant one. Only two things can:
evidence that the consumer passes the behavioral suite (`radis-check`)
together with its other conformance evidence, or observing the effect
independently afterwards (`observe`, below) — which is precisely why that
second axis is separate from the provider ladder rather than the top of it.

```console
$ radis-evidence observe --db ./evidence.sqlite3 01M0... \
    --what "GET returned a fresh ETag" --detail "curl -I"
$ radis-evidence show --db ./evidence.sqlite3 01M0...
$ radis-evidence recent --db ./evidence.sqlite3 --limit 10
```

Point `--locator` at something that does *not* answer exactly `204` — a
plain web server, an unreachable port — to see `attempt_failed` evidence
with assurance remaining at `requested`, not `accepted` or
`fence_acknowledged`. Keep the required invalidation path in the locator;
an invalid locator is rejected before an attempt is recorded. This is the same honesty
`ASSURANCE-LEVELS.md` describes: the CLI shows you whatever evidence was
actually observed, never what you might have expected.

The `observe` step is the one CHANGE this CLI exists to demonstrate: it
appends an independent afterwards-observation to an attempt already
durably on file, without touching anything recorded by `record` — the
exact "evidence keeps arriving" lifecycle `radis-evidence-store`'s schema
is shaped around. `show` afterward prints the full, growing evidence chain
and the assurance recomputed from all of it, paired with exactly which
entries produced it.

## What this is not

- **Not proof of anything.** Every assurance level, and every
  `observed_afterwards` observation, is evidence — a record of what was
  observed, worth showing a colleague debugging an incident. None of it is
  cryptographic, none of it is tamper-evident. See
  [`docs/THREAT-MODEL.md`](docs/THREAT-MODEL.md).
- **Not a policy engine.** This workspace records what an adapter
  observed; it does not decide when to attempt something, how many times,
  or with what backoff. Adapters make exactly one attempt per call — no
  hidden retries.
- **Not a conformance credential.** See "What this is, and what it is
  not, inside OpenRADIS" above.

## Building

Use the [same sibling checkout](#building-experimental-sources) for workspace checks.

```sh
vendor='patch.crates-io.radis-vendor-core.path="../radis-vendor/crates/radis-vendor-core"'
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features --config "$vendor" -- -D warnings
cargo test --locked --workspace --all-features --config "$vendor"
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for checks scoped to this repository.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at
your option.

Recorded instants use whole milliseconds since the Unix epoch. Serialization
and SQLite recording reject timestamps outside the RFC 3339 renderer's range;
they never substitute 1970 for an unrepresentable value. Deserialization rejects
negative or sub-millisecond instants. A recorder error leaves durability
unconfirmed; it does not prove that a write was absent.
