# Auditing Daml from compiled DARs

Can a security review of a Daml application work from the compiled `.dar`
instead of (or in addition to) the source? **Yes.** The `.dalf` files inside a
DAR are the exact program the ledger runs, encoded as protobuf, and they hold
everything an authorization review needs: templates, signatories, observers,
`ensure` clauses, choices, controllers and the full bodies of every
expression. `dpm damlc inspect` is just a pretty printer over that protobuf.

This repo shows it with:

* **`daml/sample`**: a small Daml project with a safe `Iou`, an interface, and
  a deliberately vulnerable `SloppyIou` with five planted bugs.
* **`src/`**: `lfaudit` (crate `daml-lf-audit`), a Rust tool built directly on the Daml-LF protos. It
  - decodes DARs and `.dalf`s and checks every package hash,
  - re-implements `damlc inspect`; its output is **token-for-token identical**
    to damlc's (checked on the sample package at detail levels 0 and 1, on an
    LF 2.dev build, and on the whole 110k-token `daml-stdlib`),
  - runs security checks on the compiled code, with no access to source,
  - generates a **Quint state machine** from the compiled choices, so a model
    checker can look for counterexamples to properties such as "no party but
    the issuer can increase the issuer's supply" ([From the DAR to a Quint model](quint/translation.md)).
* **`samples/sdk-3.7.1`**: the DAR built with Daml SDK 3.7.1 (`dpm` 1.1.1) and
  the real `damlc inspect` / `inspect-dar` output captured on the same machine,
  used by the tests.

The source is at
[github.com/gyorgybalazsi/daml-lf-audit](https://github.com/gyorgybalazsi/daml-lf-audit),
and the open work is tracked in its
[issues](https://github.com/gyorgybalazsi/daml-lf-audit/issues).

## The core challenge: a finite model of an infinite ledger

Quint's checkers (its simulator and the Apalache model checker) explore a
finite state machine, but a Daml model is not one. Its state is unbounded in four directions: the values in a contract
(integers, text, parties, times), the number of active contracts, the length
of a list, and the length of a run. Quint's language can describe such a
system, because its integers are unbounded, but its checkers cannot explore
all of it. The simulator that `lfaudit`'s demos use, `quint run`, samples random
traces up to a fixed number of steps (`--max-steps`; one step is one create
or exercise). Apalache, which checks every trace up to
a fixed depth, needs bounded integers before it can run on these models
([#3](https://github.com/gyorgybalazsi/daml-lf-audit/issues/3); see
[Properties and results](quint/properties.md)).

So `lfaudit quint` chooses a small, representative part of the ledger states:

* values come from small domains (`PARTIES`, `AMOUNTS`, `NUMS`, `TIMES`),
* lists are cut at a few elements, which `--max-list` sets
  ([Command line](reference/command-line.md)),
* the step bound limits the length of a run and so, indirectly, the number
  of contracts.

The bet behind this is the *small-scope hypothesis*: most bugs already show
up with two parties, a handful of contracts and lists of length 0, 1 or 2.

A second challenge comes before the first: the Daml code has to be translated
into Quint at all. Some of it `lfaudit`'s evaluator (a symbolic evaluator of
the compiled Daml-LF) cannot compute, such as hashes, sorting a list of
unknown length, text building and values of recursive data types. Each such
value becomes an unknown value ([Approximating unknown values](quint/any-value.md)) or an
approximation, or its choice is left out of the model
([What can't be translated](quint/limits.md)). Most of the work on coverage
is on this side.

The generated module's header states the domains and list bounds, and lists
the actions that were bounded ("Bounded"), approximated ("Approximated", with
`--any-value`) or left out ("Not translated"). A clean run therefore means
"no violation within these bounds and runs", never "safe". In short,
`lfaudit` turns the Daml model into a finite, sometimes approximated state
machine, and says what it left out.

## How this book is organised

* [Status](status.md) says what the experiment has shown so far and what is
  still open, and [Why](motivation.md) explains the idea: generate the code
  side of an audit from the DAR, and leave only the business rules to people.
* **Guide**: [Getting started](guide/getting-started.md) runs the demo,
  [Running an audit](guide/audit.md) gives the rules, limits and parameters
  to read before an audit, and [Reproducing the sample](guide/reproducing.md)
  rebuilds the sample DAR with the Daml SDK.
* **Inside a DAR**: what a DAR and a `.dalf` contain, and how the `.dalf`
  relates to `dpm damlc inspect`.
* **Security checks**: the static rules `lfaudit check` runs on the compiled
  code, and what they find in the sample and in Splice.
* **Quint models**: how `lfaudit quint` turns the compiled choices into a
  Quint state machine, the approximations it makes, the properties and their
  results, the vault benchmark, and how much of Splice it translates.
* **Reference**: the command line.

## License

Apache-2.0 ([LICENSE](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/LICENSE)). The
Daml-LF protos and the Daml standard library inside the sample DARs are Digital Asset's, under
the same license; see [NOTICE](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/NOTICE).
