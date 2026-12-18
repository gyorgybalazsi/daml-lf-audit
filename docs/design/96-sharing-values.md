# #96 Writing each shared value once

Issue: [#96](https://github.com/gyorgybalazsi/daml-lf-audit/issues/96).

This document profiles Amulet's transfer, the group #87 left open, and finds
that every limit it meets comes from one cause: the Quint model shares
nothing. A value that Daml computes once is written out in full at each place
that uses it. It proposes to write such a value once, as a named `val`, plus
four small fixes found on the way. It asks György to merge the design before
any build.

## Problem

`AmuletRules_Transfer` and the choices that exercise it (`TransferPreapproval_Send`,
`_SendV2`, `_Renew`, `TransferCommand_Send`, `AmuletRules_CreateTransferPreapproval`,
`AmuletRules_CreateExternalPartySetupProposal`) are dropped (`lfaudit quint`
cannot model them and leaves them out of the model). On `main` at dc7d88d
(#97) they are 14 business choices with `--any-value` and 10 by default, out
of 369. The transfer is the choice an audit of Amulet most needs.

## Where the transfer goes, measured

A scratch build of `main` at dc7d88d logged every fork, the step sizes and
every retry, and counted the budget's steps per Daml source line and per
evaluator function. The runs are on `splice-amulet-0.1.26.dar`, with every
other latest Splice DAR as `--with`. Each row's fix was prototyped behind an
environment variable, so the next row's limit could be reached. The diff is
in the project files (`96-prototype/prof96.diff`), not in this pull request.

| # | Limit met (first attempt, with #97's joins) | Cause | Prototype |
|---|---|---|---|
| 1 | translation too large, 3.05 MB of steps at fork 797 | `merge_effects` writes a merged fork's branch twice, in the `ok` val and the `j` val. A nested merge repeats this at every level. | One val per merged fork, `r = if (c) (ok_a, j_a) else (ok_b, j_b)`, then `ok = r._1` and `j = r._2`: 1.02 MB. |
| 2 | translation too large, 1.02 MB | The transfer's `outputs` argument, a list literal of up to 2 records, is written out in 1,080 guards. | Pick the list once (`nondet a_transfer_outputs__list = Set([…].slice(0, len)).oneOf()`). |
| 3 | `<=` on structured values (#95) | `outputs.lock.holders` counted with a `foldl` over a list literal: the operand starts with `[`. | Decide by the other operand: still a guess, #95's typed fix is the real one. |
| 4 | more than 64 paths, at fork 1,025 | The fork cap (16 × 64) counts every fork. 617 of the transfer's 1,016 forks are one-sided: one branch aborts, so the fork only adds a guard. | Cap raised to 64 × 64, to see further. |
| 5 | evaluation budget exhausted, at fork 1,293, with any budget up to 16× | A builtin applied to a joined value (`V::Ite`) is evaluated once per branch (`builtin_raw` lifts through the `if`). A chain of `SUB_NUMERIC`s over joined amounts doubles at each step: in the last 60,000 steps, every step was `SUB_NUMERIC` or `qv`. | For `+ - * < <= > >=`, write a joined operand as one Quint `if` expression instead of lifting. The transfer then needs about 210,000 steps, just over the budget of 200,000. |
| 6 | translation too large (2.4 MB), then expression too large | The same as row 2, for other values: the config looked up for the current time (`getValueAsOf` over `configSchedule`), a 1.1 MB guard, is written at each use of a config field; joined amounts are written inside each later sum. | None: this is what this design proposes. |

With rows 1 to 5 in place and the size limits raised 50× (`--any-value`), the
transfer **translates**, with 21 paths. Its Quint action is **154 MB**.
Compressed with xz it is 83 KB: the action says the same few things about
1,900 times over. By default (without `--any-value`) it is then dropped by
"update over a list of unknown length (builtin NUMERIC_TO_TEXT)": an amount
turned into text inside a loop, at a place not yet found (filed as #98).

Rows 1 to 5 alone, at today's limits, gain little: Splice default 243/369 (from
242), `--any-value` 258/369 (from 256), nothing lost. The transfer group
gains nothing, because row 6 remains.

### What sharing would save

A scratch pass over the steps of the four actions that hit row 6 replaced each
repeated, closed sub-expression (a bracketed sub-expression of 80 characters
or more, occurring twice or more, that uses no lambda parameter or val bound
outside it) by a name:

| Action (first attempt) | Steps | After sharing | Shared vals |
|---|---|---|---|
| `AmuletRules_Transfer` | 2.36 MB | 0.52 MB | 206 |
| `AmuletRules_CreateTransferPreapproval` | 1.60 MB | 0.28 MB | 135 |
| `AmuletRules_CreateExternalPartySetupProposal` | 1.60 MB | 0.28 MB | 135 |
| `TransferPreapproval_Renew` | 1.61 MB | 0.28 MB | 137 |

All four then fit under the limit of 1 MB. That pass works on text, after the
fact. It shows the size that sharing reaches, not that the rest of the action
then translates.

## Proposal

### 1. Write a shared value once (the main change)

The evaluator already shares values: a `Th` (a thunk, a value computed at most
once) is forced once and reused at every place that refers to it. Only
writing (`qv`, `to_q`) loses the sharing, because it writes the value, not the
thunk.

- When `qv` writes a thunk's value and the text is longer than a threshold
  (start at 200 characters), it records `val sN = <text>` and returns `sN`.
  A cache keyed by the thunk (its `Rc` pointer) returns the same name at the
  next use.
- The pending vals join the path's steps before the step that first uses
  them, as `Step::Let`, so they are written in order.
- **Scope.** A name is valid only where its val was written. The cache is
  saved when a fork starts and restored after each branch, so a val written
  inside a branch is not used outside it. A val written inside a merged
  branch's block (`render_branch`) is written inside that block.
- **Lambda parameters.** A value that mentions a lambda parameter (`acc_N`,
  `i_N`, `p`, from a `fold`, `exists` or `forall` that `qv` writes) is not
  closed outside that lambda. Such a value is never named, so a `fold`'s body
  is written as today. The writer knows which parameters are in scope, so
  this is a check on the value, not on its text.
- **Strictness.** A val moved before the guard that protected it may be
  evaluated where its operation is undefined (`head` of `[]`,
  `getOnlyElement` of an empty set). The Rust evaluator on György's Mac skips
  unused vals (#51, checked by hand), but the TypeScript evaluator and
  Apalache must be checked. The build checks both on a fixture. If either
  evaluates eagerly, a val is written only in the step that uses it, not
  before an earlier guard.
- **Limits.** The size limits keep their numbers but measure the written
  steps, with each val counted once. `MAX_EXPR` (20,000 characters per
  expression) counts a name, not the value behind it.

This subsumes row 2 (the argument list is one such value) and makes row 6's
config lookup and joined amounts one val each.

### 2. Four small fixes, from rows 1, 3, 4 and 5

- **One val per merged fork** (row 1). Part of the sharing change, because it
  is the same cause.
- **#95**: decide a comparison's operand type by its Daml type. The build of
  #96 depends on it; #95 stays a separate pull request.
- **Count only forks that keep both branches** toward the fork cap (row 4). A
  one-sided fork adds a guard, not a path. The cap guards evaluation time; a
  guard costs about one step.
- **Write a joined operand of arithmetic and comparison as one `if`
  expression** (row 5), instead of evaluating the builtin once per branch.
  This is exact: `x - (if c a else b)` is the same number as
  `if c (x - a) else (x - b)`. It loses only the chance to decide a later
  comparison on each branch separately; a comparison that the evaluator could
  decide on one branch becomes a Quint guard instead.

### Not proposed now: a Quint library for Daml's loops

György asked whether a hand-written Quint operator for daml-stdlib's loops
over `Update` (`forA`, `mapA`, `foldlA`) would serve. It would make the
model grow with a loop's body, not with its paths. But the profile shows that
the transfer's limits come from repeated values, and the largest repeats (the
config lookup, the argument list) are not inside a loop. Sharing is needed
with or without the library. The library stays the next step if the transfer
still meets the path cap after sharing (rows 4 and 5 counted fewer forks, but
the choices that exercise the transfer meet the 64-path cap on their final
paths: 21 transfer paths times their own).

## Expected gain

- The transfer: translated with `--any-value`, if the 21 paths fit the action
  size after sharing. Measured only up to the first size limit, see above.
- The six choices that exercise it: their size falls in the same way, but
  three met "more than 64 paths" on their final paths. Not expected to gain
  from this design alone.
- Elsewhere: other choices drop with "translation too large", "expression
  too large" or the budget for the same cause (`AdvanceOpenMiningRounds`
  writes 112 MB when its limits are raised). The build measures them.

## Acceptance criteria for the build

- Each val is written once and used by name. A test on a fixture (a value
  computed once and used in two guards and a create) checks that the model
  has one val for it, and that the verdicts are the same with sharing on and
  off (`--no-share`, a test-only switch).
- A test shows that a val written inside a branch is not used after the fork.
- A test with a `fold` over an unknown list shows that a value mentioning the
  fold's parameter is not named.
- The strictness check above, on both Quint backends, recorded in the pull
  request.
- Splice coverage, default and `--any-value`, recorded in the pull request
  and the book, with the size of the transfer's action.

## Daml and limits

Sharing changes how the model is written, not what it says: a Quint `val`
has the value of its expression. The departure to watch is strictness, above.
Daml-LF itself evaluates a `let` once (Speedy's `SELet1General` in
`community/daml-lf/interpreter/src/main/scala/com/digitalasset/daml/lf/speedy/SExpr.scala`
in `digital-asset/canton`, read 2026-12-18), so naming a shared value writes
Daml's own sharing into the model.
