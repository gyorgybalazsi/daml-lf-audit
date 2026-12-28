# Auditing Daml from compiled DARs

Can a security review of a Daml application work from the compiled `.dar`
instead of (or in addition to) the source? **Yes.** The `.dalf` files inside a
DAR are the exact program the ledger runs, encoded as protobuf, and they hold
everything an authorization review needs: templates, signatories, observers,
`ensure` clauses, choices, controllers and the full bodies of every
expression. `dpm damlc inspect` is just a pretty printer over that protobuf.

**Documentation:** [the daml-lf-audit book](https://gyorgybalazsi.github.io/daml-lf-audit/)
holds the findings and explains the tool: what a DAR and a `.dalf` contain, how they relate to
`damlc inspect`, the security checks, how `lfaudit quint` turns the compiled choices into a Quint
model, and the results. Its source is under [`docs/book/src/`](docs/book/src/SUMMARY.md).

This repo holds:

* **`daml/sample`**: a small Daml project with a safe `Iou`, an interface, and
  a deliberately vulnerable `SloppyIou` with five planted bugs.
* **`src/`**: `lfaudit` (crate `daml-lf-audit`), a Rust tool built directly on
  the Daml-LF protos. It decodes DARs and `.dalf`s and checks every package
  hash, re-implements `damlc inspect` token for token, runs security checks on
  the compiled code, and generates a **Quint state machine** from the compiled
  choices, so a model checker can look for counterexamples to properties such
  as "no party but the issuer can increase the issuer's supply".
* **`samples/`**: the sample DAR built with Daml SDK 3.7.1, the real
  `damlc inspect` output captured with it, the vault benchmark and the
  generated Quint models, used by the tests.

## Status: an ongoing experiment

This is a research prototype, started in November 2026. In short:

* `lfaudit inspect` reproduces `damlc inspect` token for token on the sample,
  an LF 2.dev build and all of `daml-stdlib`. Only Daml-LF 2 (Daml SDK 3.x) is
  decoded.
* `lfaudit check` finds all five planted bugs at the right source lines, with
  no finding on the safe `Iou`. On real code it maps the attack surface rather
  than deciding what is a bug.
* The generated Quint models turn three of the planted bugs into concrete
  attack traces, and tell the buggy variants of our own vault benchmark apart
  from the correct one.
* In Lean, through Quint's Veil backend, the sample's safe `Iou` is proved
  free of mint and theft in every reachable state of the model, and
  `lfaudit lean` proves that `Iou.Split` keeps every amount.
* On Canton Network's [Splice](https://github.com/canton-network/splice),
  262 of 369 business choices are translated into the model by default so
  far, and 275 with `--any-value`; no properties have been checked on it yet.

[Status](docs/book/src/status.md) in the book gives the details and what is still open,
and the open work is tracked in the
[issues](https://github.com/gyorgybalazsi/daml-lf-audit/issues).

## Quick start

Install [`just`](https://github.com/casey/just), [Nushell](https://www.nushell.sh),
[Bun](https://bun.sh) and Rust (on a Mac: `brew install just nushell oven-sh/bun/bun` plus
[rustup](https://rustup.rs)), then:

```
just demo                                    # setup, build, check and quint, with a summary
just test                                    # 116 tests; plain `cargo test` skips the Quint ones
cargo run --release -- check samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar
cargo run --release -- quint samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar -o model.qnt
```

[Getting started](docs/book/src/guide/getting-started.md) explains what the demo does,
[Running an audit](docs/book/src/guide/audit.md) gives the rules, limits and parameters to read
before an audit, and
[Command line](docs/book/src/reference/command-line.md) lists every subcommand. `just docs serve` previews
the book locally (it needs [mdBook](https://rust-lang.github.io/mdBook/) 0.4).

## License

Apache-2.0 ([LICENSE](LICENSE)). The Daml-LF protos and the Daml standard
library inside the sample DARs are Digital Asset's, under the same license;
see [NOTICE](NOTICE).
