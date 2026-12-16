# Merging paths

An `if` or `case` whose result is an update (`when`,
`unless`, `forA_` on an `Optional`, a `case` whose arms are `do` blocks)
splits a choice into two paths, and the rest of the choice is translated once
per path, so seven of them in a row make 128 paths, past the limit of 64.
When both branches only check something and return a value (no fetch,
create, archive or exercise), the two become one path: the checks become one
guard `if (c) <checks of one branch> else <checks of the other>`, and the
value becomes `if (c) a else b`
([#27](https://github.com/gyorgybalazsi/daml-lf-audit/issues/27); the design
is [docs/design/27-path-merging.md](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/docs/design/27-path-merging.md)). Both
paths allowed the same transactions as this one guard, so the model does not
change what it allows. A branch that reads or changes the ledger still makes
its own path ([#46](https://github.com/gyorgybalazsi/daml-lf-audit/issues/46)).
A merged value is handled less exactly in a few places that the design
lists (sorting a merged list, creating through an interface from a merged
value, a merged record payload under `--any-value`, a failing side, very
large expressions); on Splice none of them cost a choice. `--no-merge`
keeps every fork as two paths, to compare the two models, and `--report` has
`"merge_paths"`.
