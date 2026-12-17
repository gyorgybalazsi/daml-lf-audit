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
and both run inside `merge_effects` only, after its `ok` guard (#46).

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
| "translation too large", default | 4 | 29 | 4 |
| "more than 64 paths", `--any-value` | 51 | 21 | 52 |
| "translation too large", `--any-value` | 2 | 30 | 2 |

Gains under A, default: `AmuletRules_ClaimExpiredRewards`,
`DsoRules_ClaimExpiredRewards`, `DsoRules_MergeValidatorLicense`. With
`--any-value` it also gains `DsoRules_GarbageCollectAmuletPriceVotes`. All are
listed as bounded. Their argument holds a list, which bounds them in any case,
as it already bounds `AmuletRules_ClaimExpiredRewardsV2` on `main`. A lost list
length cannot be told apart from that in the report.

Under A, most choices that pass the path limit meet the next limit: the size
of the action's steps (`50 * MAX_EXPR` characters).

### What stops the transfer

With B at depth 32, every fork in `AmuletRules_Transfer` merges. The transfer
then stops at three more limits, one after another, each measured on
`splice-amulet` by raising the one before it in a scratch build:

1. **The fork count** (`16 * MAX_PATHS` = 1,024 forks, merged or not), which
   reports "more than 64 paths". The transfer stops there before it has 64
   paths, because every element still forks once per constructor and once
   per later use of a kept structure.
2. **The action's size** ("translation too large"), with the fork count
   raised to 256 × 64.
3. **The step budget** ("evaluation budget exhausted") with the size limit at
   `2000 * MAX_EXPR`.

So no join on its own wins the transfer group. The transfer evaluates each
input's whole summary as nested conditionals. Winning it needs that work to
leave the evaluator: one Quint function for the loop's step, applied by a
Quint fold, so that each input is translated once rather than once per
earlier branch. That is #57's design (parked 2026-12-17), and #57's
measurement gave at most about 18 choices for it.

## Options

1. **Build A, with B's retry** (`Part of #87`). This gains +3 default and +4
   `--any-value` choices, all bounded, and loses none. A small change to
   `join_val` and to the two retry loops.
2. **Park #87.** Record this measurement in the issue and move the transfer
   group to #57, which would then be revived with the transfer as its first
   target.

**Recommendation: option 1, then park the rest of #87 under #57.** A is exact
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
  The build passes a limit error through, and a test makes `qv` meet the
  budget inside a join.
- **Sabotage rows**, each run:
  - `render` that writes nothing: the fixture goes back to several paths.
  - The two branches' elements swapped: the safety properties go red.
  - The retry deleted: the Splice run loses the two `ClaimExpiredRewardsV2`
    choices. This needs Splice; a fixture alone does not show it.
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
5. #87 stays open, with this measurement, for the transfer group under #57.

## Follow-ups, already found

- The `<=` arm of `builtin_raw` judges an operand's type by its first
  character, so it refuses a numeric field read from a record expression
  (`{ ...r, f: x }.amount <= …`). It should decide by the type.
  `DsoRules_GarbageCollectAmuletPriceVotes` drops there by default.
- The fork count counts merged forks too. Whether a merged fork should cost
  less belongs with the transfer work under #57.
