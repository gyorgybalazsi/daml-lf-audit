# #87 Joining the values of a fork's branches

Issue: [#87](https://github.com/gyorgybalazsi/daml-lf-audit/issues/87).

This document measures two ways to join the values of a fork's branches, and
finds that neither wins Amulet's transfer, the group #87 was filed for. It
asks György to choose between a small build and parking the issue.

## Problem

#76 found that the largest group of Splice choices dropped with "more than 64
paths" is Amulet's transfer: 14 business choices with `--any-value` and 10 by
default. #87 proposed a remedy: run a loop of updates (`forA`, `mapA`,
`foldlA`) one element at a time, so that #46 can merge each element's fork
before the next element runs.

### The loop already runs one element at a time

A trace of `AmuletRules_Transfer` shows that the evaluator already does this.
Daml-stdlib's `foldlA f x xs = foldl (\acc y -> do v <- acc; f v y) (pure x) xs`
(`DA/Action.daml` in digital-asset/daml, read 2026-12-17) becomes nested
`Block`s. `Gen::block` runs each binding once per path before it runs the next.

The paths multiply because #46 leaves each element's fork unmerged. The trace
was a scratch build that logged every unmerged fork and every failure of
`join_val`. For one element of `summarizeAndConsumeInputs` (the transfer's
summary of its inputs), it showed:

- The `case` on the input's constructor becomes a chain of two-way forks, one
  per constructor.
- The innermost fork has one path per branch, but it stays unmerged.
  `merge_effects` gives up because `join_val` cannot join the two branches'
  values.
- Each fork above it then has one branch with several paths, and #46 never
  merges those. The result is about 10 paths per element.

### Why `join_val` fails

`join_val` joins two values part by part. A part that it cannot split further
it writes as a Quint expression, but only when the part already is one: a
`V::Q`, an `Int` or a `Bool`. The failures were on parts of different forms:

| One branch | Other branch | Example |
|---|---|---|
| a Numeric literal (`V::Num`) | a symbolic amount (`V::Q`) or a conditional (`V::Ite`) | the summary's `0.0` start against a computed amount |
| `[]` (`V::Nil`) | a conditional list | an input list that one constructor adds to |
| a conditional value | a conditional value with other conditions | |

## Two ways to join, measured

Both were built as scratch changes to `join_val` on `main` at 400317d (#89),
and both run inside `merge_effects` only, after its `ok` guard (#46). The
numbers below are the prototypes'. The A prototype wrote a part with
`qv(...).ok()`, which turns every error into "no merge", and had no retry.
The build proposed below differs in both, so its pull request measures again.

**A. Simple join.** Write any part that cannot be split, other than a record,
as a Quint expression with the evaluator's own `qv`, in its branch. It then
joins like a `V::Q` part: each branch's expression becomes an element of the
merged fork's `j` tuple. This is exact for the value, but the value loses its
shape. A list becomes an expression of unknown length, so a later loop over it
is unrolled to `--max-list` and the action is listed as bounded. A `Some` or a
variant becomes an expression the evaluator can no longer look into.

**B. Structure-keeping join.** Keep both branches' shapes under the fork's
condition, as `V::Ite(c, a, b)`. Only the parts that name a branch's `val`s go
out through `j`. Those are scalar parts written with `qv`, one-sided parts
read back with `getOnlyElement()`, or conditions written as booleans. The
value keeps its `Some`/`None` and its list length. Two details mattered:

- The recursion depth had to grow from 8 to 32, or most transfer joins still
  failed.
- A retry was needed. A kept structure makes every later use of the value
  fork again (once per `V::Ite`). Two choices that translate today
  (`ClaimExpiredRewardsV2` in AmuletRules and DsoRules) then met "expression
  too large". The prototype therefore translates an action again without the
  new joins whenever it meets a limit after using one, as #70's sort retry
  does.

**C. A hybrid** was also measured: B for lists and records, A for every other
part. Its results equal B's, so A's gains come from writing lists whole.

### Splice, business choices out of 369

Measured with `cov.py` over the 34 packages, in both modes. The first column
is `main`.

| | `main` | A: simple | B: structure, with retry |
|---|---|---|---|
| translated, default | 239 | 242 | 239 |
| translated, `--any-value` | 252 | 256 | 252 |
| lost | | none | none |
| newly bounded or approximated, among those translated before | | none | none |
| fewer paths, among those translated before (default / any) | | 16 / 17 | 14 / 15 |
| "more than 64 paths", default | 26 | 6 | 27 |
| "translation too large", default | 4 | 29 | 2 |
| "more than 64 paths", `--any-value` | 51 | 21 | 52 |
| "translation too large", `--any-value` | 2 | 30 | 2 |

Gains under A, default: `AmuletRules_ClaimExpiredRewards`,
`DsoRules_ClaimExpiredRewards`, `DsoRules_MergeValidatorLicense`. With
`--any-value` it also gains `DsoRules_GarbageCollectAmuletPriceVotes`. All are
listed as bounded. With `--any-value`, `GarbageCollectAmuletPriceVotes` (a
`<=` on text) and `MergeValidatorLicense` (`EXPLODE_TEXT`) are approximated
too. The argument of each holds a list, which bounds them in any case,
as it already bounds `AmuletRules_ClaimExpiredRewardsV2` on `main`. A lost list
length cannot be told apart from that in the report.

Under A, many choices that pass the path limit meet the next limit: the size
of the action's steps (`50 * MAX_EXPR` characters). That is 18 of 26 by
default and 28 of 54 with `--any-value`.

### What stops the transfer

These are scratch observations on `splice-amulet`, made by raising one limit
at a time. Only the A runs were kept.

- **Under B at depth 32**, every fork in `AmuletRules_Transfer` merges. The
  transfer then stops at the fork count (`16 * MAX_PATHS` = 1,024 forks,
  merged or not, reported as "more than 64 paths"). With that count raised,
  it stops at the action's size. With the size limit raised as well, it
  stops at the step budget. These runs were not recorded.
- **Under A**, with the size limit at `1000 * MAX_EXPR` (recorded), the
  transfer stops at a `<=` on a record expression, the first follow-up below.

So no join on its own is shown to win the transfer group. The likely cause
is that each input's summary is evaluated as nested conditionals, once per
earlier branch. Whether a Quint fold over the loop's step (#57) would win it
is open: #57's own measurement gained nothing on Splice once the
list-argument bound was taken out.

## Options

1. **Build A** (`Part of #87`). The prototype gains +3 default and +4
   `--any-value` choices, all bounded, and loses none. A small change to
   `join_val`. B's retry (translate again without the new joins after a
   limit) is added only if the build's own Splice run loses a choice.
2. **Park #87.** Record this measurement in the issue and leave the transfer
   group for later, with this document's findings.

**Recommendation: option 1, then keep #87 open for the transfer group.** A is exact
in what it writes. Its only cost is precision of later loops, and the report
already shows that cost as "bounded". B keeps more precision but gains
nothing, and it costs a deeper recursion and more forks.

## Departures from Daml

None. A merged fork is the same `if` over the same two branches. The join
changes how the model is written, not what it computes. A list written whole
is still the same list. The model then considers at most `--max-list`
elements of a loop over it, and says so by listing the action as bounded.

## Testing (for option 1)

These follow #46's tests.

- **A fixture of our own Daml** (`daml/joins`). A choice runs `foldlA` over a
  list argument of a variant type. Each alternative updates a summary record
  that holds:
  - a `Numeric` that is a literal in one branch and computed in the other,
  - an `Optional` that is `Some` in one branch and conditional in the other,
  - a list that is `[]` in one branch and grows in the other.

  One alternative ends in `abort`, so a `Fail` branch is covered too.
- **A list written whole is flagged.** A second choice has no list argument,
  so nothing else bounds it. It builds a list inside the choice, `[]` in one
  branch and longer in the other, and then runs `forA` over it. The test
  asserts that the choice is listed as bounded, and a witness property needs
  the longest list the bound allows. Without the join the choice has two
  paths and is not bounded, so the test fails without the change.
- **Merged against unmerged.** The fixture is translated with and without
  `--no-merge`. Witness properties (one per alternative) must be reachable in
  both, and the safety properties that check the summary against Daml's
  results must agree.
- **A unit test of `join_val`** for each new kind of part: `Num` against `Q`,
  `Num` against `Ite`, `Nil` against `Cons`, `None` against `Some`, and two
  variants with different constructors. It also checks that two records with
  different fields still do not join.
- **Limit errors are not swallowed.** The prototype's join wrote a part with
  `self.ev.qv(v).ok()`, which turns a limit met inside `qv` into "no merge".
  The build passes through only errors that `is_limit` accepts. Every other
  `qv` failure (a conditional exception inside an expression, a function
  value, an opaque value) still gives "no merge", as on `main`. One test
  makes `qv` meet the budget inside a join. Another joins a part that `qv`
  refuses and checks that the fork stays unmerged with both paths.
- **Sabotage rows**, each run:
  - `render` that writes nothing: the fixture goes back to several paths.
  - The two branches' elements swapped: the safety properties go red.
  - The `is_limit` filter deleted (every `qv` error passes through): the
    refused-part test goes red.
  - The list case of `render` that keeps the list's shape instead: the
    flagged-list test goes red, because the choice is no longer bounded.
- **Splice** re-measured in both modes. No choice translated before may be
  lost, and the table above is reported again with the paths, bounded and
  approximated changes.
- **Model size.** The largest merged action's size is reported. The Quint
  model of the fixture must typecheck. Splice models are too large to
  typecheck in the cloud sandbox (see the problem log).

## Acceptance criteria (for option 1)

1. The fixture's choice translates with one path, and its properties hold
   both with and without `--no-merge`, in both modes.
2. Every new kind of part `join_val` joins has a unit test, and a record is
   still joined part by part.
3. No choice translated before is lost, and the Splice counts in the PR body
   match the coverage chapter.
4. A limit met inside a join is reported, not turned into an unmerged fork.
   Any other `qv` failure leaves the fork unmerged, as on `main`.
5. The choice that builds its own list is listed as bounded.
6. #87 stays open, with this measurement, for the transfer group.

## Follow-ups, already found

- The `<=` arm of `builtin_raw` judges an operand's type by its first
  character, so it refuses a numeric field read from a record expression
  (`{ ...r, f: x }.amount <= …`). It should decide by the type. The transfer
  under A meets it.
- The fork count counts merged forks too. Whether a merged fork should cost
  less belongs with the transfer work.
