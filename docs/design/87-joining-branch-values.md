# #87 Joining the values of a fork's branches

Issue: [#87](https://github.com/gyorgybalazsi/daml-lf-audit/issues/87).

## Problem

#76 found that the largest group of Splice choices dropped with "more than 64
paths" is Amulet's transfer: 14 business choices with `--any-value` and 10 by
default. #87 proposed a remedy: run a loop of updates (`forA`, `mapA`,
`foldlA`) one element at a time, so that #46 can merge each element's fork
before the next element runs.

A trace of `AmuletRules_Transfer` disproves the premise behind that remedy. The
evaluator already runs such a loop one element at a time. Daml-stdlib's
`foldlA f x xs = foldl (\acc y -> do v <- acc; f v y) (pure x) xs` (in
`DA/Action.daml`, digital-asset/daml, read 2026-12-17) becomes nested
`Block`s, and `Gen::block` runs each binding once per path before it runs the
next. The paths multiply because #46 leaves each element's fork unmerged.

The trace was a scratch build that logged every unmerged fork whose two
branches both return paths, and every failure of `join_val`. Here is what it
showed for one element of `summarizeAndConsumeInputs` (Amulet's transfer input
summary):

- The `case` on the input's constructor becomes a chain of two-way forks,
  `if (match input { | InputAmulet(_) => true | _ => false })`, one per
  constructor.
- The innermost fork has one path per branch, but it stays unmerged
  ("1+1 SHAPE"): `merge_effects` gives up because `join_val` cannot join the
  two branches' values.
- Each fork above it then has one branch with several paths, which #46 never
  merges. That gives 10 paths per element, and about 100 for two elements.

`join_val` fails on the summary record `TransferInputsSummary`, not on the
record itself but on single fields that differ in form between the branches.
Over the transfer's run, the failures were:

| Branch values | Failures |
|---|---|
| a Numeric literal (`V::Num`) and a symbolic value (`V::Q`) | 16 |
| a Numeric literal and a conditional value (`V::Ite`) | 14 |
| an empty list (`V::Nil`) and a conditional list | 10 |
| two conditional values | 6 |

`join_val` joins two values part by part. A part it cannot split further it
writes as a Quint expression, but only when the part is already one: a `V::Q`,
an `Int` or a `Bool`. A Numeric literal such as `0.0`, the initial amount of
every summary field, is none of these, so neither is a conditional value or
`[]`.

## Idea

A part that `join_val` cannot split, other than a record, is written as a
Quint expression with the evaluator's own `qv`, in its branch. It then joins
like any `V::Q` part: each branch's expression becomes an element of the
merged fork's `j` tuple, which is written inside that branch, after the
branch's `val`s.

This is exact. `qv` is how the evaluator writes every value into the model.
The expression is written and read in the branch that computed it, where the
branch's `val`s are in scope. It is read only after the merged fork's `ok`
guard, as every `j` element is today (#46).

Records keep their part-by-part join. A record written whole would lose the
fields' structure, which later code reads. Writing records whole was tried,
and `AmuletRules_Transfer` then stopped at a comparison of such a value.

## Measurements (Splice, `main` at #88, scratch build)

Stage 1 alone, measured with `cov.py` over the 34 packages:

| | default | `--any-value` |
|---|---|---|
| business choices translated | 231 → 233 | 252 → 256 |
| dropped at "more than 64 paths" | 26 → 6 | 46 → 16 |
| dropped at "translation too large" | 2 → 27 | 2 → 30 |
| lost | none | none |

Translated by default: `AmuletRules_ClaimExpiredRewards` and
`DsoRules_ClaimExpiredRewards`. With `--any-value`, the same two plus
`DsoRules_GarbageCollectAmuletPriceVotes` and `DsoRules_MergeValidatorLicense`.

Most choices that pass the path limit now meet the next one, the size of the
action's steps (`50 * MAX_EXPR` characters). Amulet's transfer is among them.
Raising that limit to `1000 * MAX_EXPR` in the scratch build gained nothing on
`splice-amulet`. The transfer then stopped at a comparison of a record field
whose expression starts with `{` (`{ ...r, f: x }.amount <= …`): the `<=` arm
of `builtin_raw` refuses any operand that starts with `{` or `[`. Some others
returned to "more than 64 paths". So the transfer group (14/10) is not won by
this stage; it moves to the size limit.

## Plan

1. **Stage 1 (this issue's build, `Closes #87`):** in `join_val`, write any
   unsplittable part except a record with `qv`, in its branch. Tests and
   Splice re-measured as below.
2. **Filed as follow-ups, not built here:**
   - The `<=` arm judges an operand's type by its first character, so it
     refuses a numeric field read from a record expression. Decide by the
     type instead.
   - The size of merged actions: find what grows (a joined part written
     again in each enclosing fork, or the branches' `val`s repeated), and
     whether the limit or the repetition should change. Measure the Quint
     model's size and simulation speed before raising any limit.

The original idea of #87, a summary of `mapA`/`forA`/`foldlA` in the Update
applicative, is not needed, because the loop already runs one element at a
time. It is dropped.

## Departures from Daml

None. The merge changes how the model is written, not what it computes.
Daml's semantics is unchanged: a merged fork is the same `if` over the same
two branches.

## Testing

- **A fixture of our own Daml** (`daml/joins`). A choice runs a `foldlA` over
  a list argument whose elements are a variant. Each alternative returns a
  summary record that holds a `Numeric` literal in one branch and a computed
  amount in the other, an `Optional` that is `Some` in one branch and
  conditional in the other, and a list that is `[]` in one branch and
  conditional in the other. Without the change the choice has more than one
  path per element, and with it, one path. Quint properties check the
  summary's fields against Daml's results for every alternative.
- A unit test of `join_val` for each new kind of part: `Num` against `Q`,
  `Num` against `Ite`, `Nil` against `Ite`, and `Ite` against `Ite`. It also
  checks that two records with different field names still do not join.
- Sabotage rows:
  - `render` that writes nothing (the test goes red).
  - `render` that also writes records (the record-structure test goes red).
  - The order of the two branches' elements swapped (the Quint property goes
    red).
- Splice re-measured in both modes; no translated choice may be lost.

## Acceptance criteria

1. The fixture's choice translates with one path, and its Quint properties
   hold, in both modes.
2. Every new kind of part `join_val` joins has a unit test, and a record is
   still joined part by part.
3. The Splice counts in the PR body match the coverage chapter, and nothing
   translated before is lost.
4. The two follow-ups are filed as issues.
