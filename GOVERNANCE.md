# Governance

`radis-evidence` does not have its own governance process. It is part of
OpenRADIS, and it is governed by
[OpenRADIS's governance document](https://github.com/openradis/radis-spec/blob/main/docs/GOVERNANCE.md),
not by a separate policy of its own. An earlier draft of this project
described itself as independent, with its own governance boundary from
RADIS; that framing no longer applies, because it is no longer true, and a
project built on being honest about what it observed should not carry a
stale claim about itself.

The one section of OpenRADIS's governance worth restating here, because it
bears directly on this project: **products consume the contract; products
do not own it.**

- A RADIS implementation, or a product built on RADIS — `radis-evidence`
  included — earns no authority over the delivery profile, not by being
  maintained by the same person who edits the spec, and not by recording
  evidence about RADIS-conformant infrastructure.
- Funding implementation work grants no authority over the RADIS wire
  contract. Profile changes follow OpenRADIS's public process.
- `radis-evidence` records what happened; `radis-check` evaluates the consumer behavioral
  suite. A full profile claim also requires parsing evidence and all applicable
  normative obligations. See the root [`README.md`](README.md) for
  why keeping those two jobs separate matters, and why an evidence record
  is never a conformance credential.

## What this project decides for itself

What it records evidence about, which providers get an evidence-mapping
adapter, and what lands in a release. A delivery backend's specification
tells this project what a given acknowledgment *means*; it does not tell
this project what to build.

## The one rule whose violation would make this project worthless

**Represent a record as proof.** See `docs/THREAT-MODEL.md`. Everything
else here is a design choice; this one is a boundary.
