# Contributing to radis-evidence

Thanks for considering a contribution. `radis-evidence` is a young, small
project, and the bar for a change is less about code volume and more about
whether it keeps the project's honesty guarantees intact.

## Before you write code

If you are proposing a new adapter, a new evidence kind, or anything that
touches `Assurance`, please open an issue first describing what evidence
the provider or mechanism you have in mind actually exposes, and where
that is documented. See "The rule that matters most" below for why.

If your proposal is about a vendor CDN's purge API specifically, it
probably belongs in [`radis-vendor`](https://github.com/openradis/radis-vendor),
not here — this workspace carries no vendor HTTP client, on purpose (see
`adapters/radis-vendor`'s module docs). Open the issue there instead; a
new `PurgeOutcome`-producing capability in that project is automatically
usable here once `adapters/radis-vendor` maps it.

## The rule that matters most

**A record must never assert a level the evidence does not support.**

Concretely:

- Never add a way to construct `Assurance` other than
  `Assurance::from_evidence`. If you find yourself wanting to set an
  assurance level directly somewhere, the fix is almost always to record
  the `Evidence` that actually justifies it instead.
- Never make an adapter claim a `ProviderLevel` it did not genuinely
  observe. If you are not sure whether a provider's API response actually
  supports a given level, say so in the doc comment as an open question. A
  confidently wrong doc comment is worse than an honestly uncertain one.
- Never use the word "proof" as a claim about what a record establishes.
  This project's records are evidence, not proof — see
  `docs/THREAT-MODEL.md`.
- Never let an adapter retry internally. One `Adapter::attempt` call makes
  exactly one attempt; see `radis_evidence_core::Adapter`'s documentation
  for why.
- Never let a `Recorder` implementation return `Ok` from `record_intent`,
  `begin_attempt`, or `append_evidence` without the data actually having
  been durably written. If your recorder cannot guarantee that (an
  in-memory cache used only for tests, say), document that limitation
  loudly at the type's definition, not just in a code comment somewhere
  inside it.
- Never let `begin_attempt` durably record anything beyond an attempt's
  initial `Requested` entry, and never call it after the matching
  `Adapter::call` has already made its provider call — the whole point of
  splitting `Recorder` into `record_intent` / `begin_attempt` /
  `append_evidence` is that `Requested` becomes durable *before* any
  provider call, not alongside or after it.
- Never fold an operator's own claim about a system into something this
  workspace actually observed. `adapters/radis-vendor`'s treatment of
  `PurgeOutcome::AcceptedOperatorClaimedSynchronous` versus
  `ConfirmedPurgeOutcome::Confirmed` is the worked example: same rough
  shape of claim, deliberately different `ProviderLevel`, because only one
  of them is something this software watched happen.
- Never let a record double as a conformance credential. This crate
  answers "what happened"; whether something conforms to the RADIS
  delivery profile is `radis-check`'s question, not this project's to
  answer or imply an answer to. See the root `README.md`.

## Implementing a new adapter

An adapter must document what evidence its provider (or, for
`adapters/radis-vendor`, its upstream outcome type) genuinely exposes, and
must not claim an assurance level that evidence cannot reach.

1. Confirm, against current public documentation (or a real account,
   ideally both), exactly what evidence is actually available.
2. Write dense module documentation stating what you confirmed, citing
   where you confirmed it.
3. Map each real outcome to the correct `EvidenceKind` — resist the urge
   to reach for a stronger level than the evidence justifies just because
   it would make the adapter look more capable.
4. Write tests named as sentences stating the law they pin (see the
   existing `radis` and `radis-vendor` adapters' tests for the house
   style), not just "it works" tests.

## Style

- Dense doc comments that explain *why*, not just *what*. Every public
  type and function needs one (`#![deny(missing_docs)]` is enforced
  workspace-wide).
- `#![forbid(unsafe_code)]` in every crate. There is no part of this
  workspace's job that needs `unsafe`.
- Test names are sentences: `a_recorder_failure_is_reported_even_though_the_attempt_itself_succeeded`,
  not `test_recorder_failure`.

## Running the checks locally

```console
$ cargo fmt --all --check
$ cargo clippy --workspace --all-targets --all-features -- -D warnings
$ cargo test --workspace --all-features
```

All three must pass before a change is merged.

When developing with a Cargo patch pointing `radis-vendor-core` to a local
checkout, `cargo fmt --all --check` can also traverse that workspace. Scope
the check to this repository's crates when reviewing an independent change:

```console
$ cargo fmt -p radis-evidence-core -p radis-evidence-store \
    -p radis-evidence-cli -p radis-evidence-adapter-radis \
    -p radis-evidence-adapter-radis-vendor --check
```

## Licensing

By contributing, you agree your contribution is licensed under both the
MIT license and the Apache License, Version 2.0 — the same dual license as
the rest of the project (see `LICENSE-MIT` and `LICENSE-APACHE`).
