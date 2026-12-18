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
change what it allows.

When a branch reads or changes the ledger (fetch, create, archive, exercise),
the two branches still become one path when each is one path without a
`nondet`
([#46](https://github.com/gyorgybalazsi/daml-lf-audit/issues/46)). Two `val`s
replace the fork: `ok`, which checks the taken branch's guards in order, each
guarding the reads after it, and `j`, a tuple of the contract maps the taken
branch leaves and the parts of its value that name things the branch read.
The path checks `ok` before it reads `j`, so `j` is built only when the
branch's checks hold, and reads only what the unmerged path would read.
(A tuple cannot carry the check itself: Quint builds every element of a
tuple, so a read of a missing contract would stop the run with an error
instead of disabling the action.) Since
[#100](https://github.com/gyorgybalazsi/daml-lf-audit/issues/100), a branch
that both checks and changes the ledger is written once: a `val r` is
`if (c) <branch a> else <branch b>`, each branch ending in
`(true, Set(<its tuple>))`, or `(false, Set())` where one of its checks
fails. `ok` is `r._1`, and `j` is `r._2.getOnlyElement()`, read only after
the path checks `ok`, so it never meets the empty set and no check sits
inside a tuple. The branch with fewer creates skips the
contract ids the other one uses: ids only need to be new, but a merged model's
ids can differ from an unmerged one's. Where the two values have the same
shape (a record, `Some`, a constructor, a list cell), they are joined part by
part. Where a part that names something a branch read has different forms on
the two sides (a Numeric literal against a computed amount, `None` against
`Some`, `[]` against a longer list, two constructors), each side is written
whole as a Quint expression in its branch
([#87](https://github.com/gyorgybalazsi/daml-lf-audit/issues/87)). That is
exact, but a list written so has a length the translation no longer knows, so
a later loop over it is unrolled to the list bound and the action is listed as
bounded. Two records with different fields, and a part no Quint expression
writes (a function), keep two paths. An action that fails after a fork tried to write a
part whole (a limit met while writing it or later, or an operation that
needs a concrete value, such as text concatenation) is translated again
without such joins. With `--any-value`, such an operation approximates
instead of failing, so a part written whole can make an exact action
approximated; on Splice none is. Before #100 a merged action wrote each branch's reads twice, in `ok` and
in `j` (twice again per enclosing merged fork); either way the rest of the choice is written once
instead of once per path: of the 21 Splice packages whose default model
changes, 20 shrink (by up to 68%) and one grows by 20 bytes.
A merged value is handled less exactly in a few places that the design
lists (sorting a merged list, creating through an interface from a merged
value, a merged record payload under `--any-value`, a failing side, very
large expressions); on Splice none of them cost a choice. `--no-merge`
keeps every fork as two paths, to compare the two models, and `--report` has
`"merge_paths"`.
