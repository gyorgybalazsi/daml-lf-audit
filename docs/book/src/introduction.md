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

## How this book is organised

* [Status](status.md) says what the experiment has shown so far and what is
  still open, and [Why](motivation.md) explains the idea: generate the code
  side of an audit from the DAR, and leave only the business rules to people.
* **Guide**: [Getting started](guide/getting-started.md) runs the demo, and
  [Reproducing the sample](guide/reproducing.md) rebuilds the sample DAR with
  the Daml SDK.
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
