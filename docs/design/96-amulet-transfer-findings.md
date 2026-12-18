# #96 Amulet's transfer: where it fails, and why sharing does not fix it

Issue: [#96](https://github.com/gyorgybalazsi/daml-lf-audit/issues/96).

**Status: findings, no build.** This document profiles Amulet's transfer, the
group #87 left open. Every limit the transfer meets comes from one cause: the
Quint model is written path by path, and a value that Daml computes once is
written out in full wherever it is used. The document then measures the
obvious fix, writing each repeated value once as a named `val`, and finds that
it cannot win the transfer: it shrinks the transfer 5 to 6 times, and the
transfer needs about 150 times (its full action is 154 MB, against a
limit of 1 MB). György parked #96 on 2026-12-18 on these
findings. The sections below keep the sharing design that was measured, as a
record, not as a plan.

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
Rows 1 and 2's sizes and the 1,080 count come from the first profiling runs
of this thread (2026-12-18 morning), whose logs were not kept; the other
numbers are in the kept logs.

| # | Limit met (first attempt, with #97's joins) | Cause | Prototype |
|---|---|---|---|
| 1 | translation too large, 3.05 MB of steps at fork 797 | `merge_effects` writes a merged fork's branch twice, in the `ok` val and the `j` val. A nested merge repeats this at every level. | One val per merged fork: `r = if (c) <branch a's steps, ending in (true, Set(j_a))> else <branch b's, ending in (true, Set(j_b))>`, where a failed guard ends a branch in `(false, Set())`; then `ok = r._1`, and `j = r._2.getOnlyElement()` only after the guard on `ok`. The set keeps a failed branch from building its tuple (the QNT507 crash #51 avoided by keeping `ok` and `j` apart). 1.02 MB. |
| 2 | translation too large, 1.02 MB | The transfer's `outputs` argument, a list literal of up to 2 records, is written out in 1,080 guards. | Pick the list once (`nondet a_transfer_outputs__list = Set([…].slice(0, len)).oneOf()`). |
| 3 | `<=` on structured values (#95) | `outputs.lock.holders` counted with a `foldl` over a list literal: the operand starts with `[`. | Decide by the other operand: still a guess, #95's typed fix is the real one. |
| 4 | more than 64 paths, at fork 1,025 | The fork cap (16 × 64) counts every fork. 617 of the transfer's 1,016 forks are one-sided: one branch aborts, so the fork only adds a guard. | Cap raised to 64 × 64, to see further. |
| 5 | evaluation budget exhausted, at fork 1,293, with any budget up to 16× | A builtin applied to a joined value (`V::Ite`) is evaluated once per branch (`builtin_raw` lifts through the `if`). A chain of `SUB_NUMERIC`s over joined amounts doubles at each step: in the last 60,000 steps, every step was `SUB_NUMERIC` or `qv`. | For `+ - * < <= > >=`, write a joined operand as one Quint `if` expression instead of lifting. In the run where the transfer translates (below), it then uses about 310,000 steps, 1.55 times the budget of 200,000. |
| 6 | translation too large (2.4 MB), then expression too large | The same as row 2, for other values: the config looked up for the current time (`getValueAsOf` over `configSchedule`) is written at each use of a config field (a 1.1 MB guard in `CreateExternalPartySetupProposal`, which runs the same code); joined amounts are written inside each later sum. | None: this is what this design proposes. |

With rows 1 to 5 in place and the size limits raised 50× (`--any-value`), the
transfer **translates**, with 21 paths. It took 1,498 forks, of which 875 keep
both branches (627 effect merges, 246 guard merges, 2 splits): under today's
cap of 1,024 if only those count. Its Quint action is **154 MB**.
Compressed with xz (`-6 -T1`) it is 83 KB, a ratio of about 1,900. By default (without `--any-value`) it is then dropped by
"update over a list of unknown length (builtin NUMERIC_TO_TEXT)": an amount
turned into text inside a loop, at a place not yet found (filed as #98; it
matters only once something lets the transfer reach that point).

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

All four then fit under the 1 MB limit on an action's steps. They do not fit
`MAX_EXPR`, the limit of 20,000 characters on one expression: the largest
expression left is 222,000 to 229,000 characters, a merged fork's `r` val
whose text is unique. That pass works on text, after the fact. It shows the
size that sharing reaches, not that the rest of the action then translates.

## Outcome: sharing falls short

The table above measures the first attempt only, cut off at the first size
limit. Two later measurements decided the issue:

- **The whole transfer is 154 MB.** With rows 1 to 5 in place and the size
  limits raised 50×, `--any-value` translates the transfer (21 paths) into a
  154 MB Quint action. xz compresses it to 83 KB, so it is almost all
  repetition, but **near-repetition**: the same text with different val names
  and slightly different conditions, which a named `val` cannot merge.
- **Limits raised 5×, about the gain sharing gives.** With all five prototype
  rows (1 to 5) on and every size limit raised 5× (`MAX_EXPR`, the action limit and the budget
  4×), the transfer still drops with `--any-value`: its first attempt reaches
  7.3 MB of steps. The same textual pass shrinks those 7.3 MB to 1.39 MB, and
  to 1.14 MB with every val name made equal (`r123` read as `r#`). So exact
  sharing gains 5 to 6 times on that cut-off prefix, where the whole action
  (154 MB) would need about 150 times to fit the 1 MB limit.
- **Splice, default mode, at the 5× limits:** 246/369 business choices (from
  242), nothing lost. The gains are `AmuletRules_UpdateExternalPartyConfigStates`,
  `DsoRules_UpdateExternalPartyConfigStates`, `OTCTrade_RequestAllocations`,
  `AllocationRequest_Reject` and `BatchedMarkersProxy_CreateMarkersV2`, all
  bounded (the last was already gained by the five rows alone). The
  `--any-value` run at 5× did not finish in the sandbox (a run with the limits
  fully lifted needed more than 13 GB for one package and was killed); in
  `splice-amulet` alone it gained `UpdateExternalPartyConfigStates` and
  `AmuletAllocation…Allocation_Cancel`, and the transfer group stayed dropped.

So, taking 5× headroom as a stand-in for sharing (not shown to be equal), a
build of this design would gain about +3 choices by default beyond the five
rows alone, and leave the transfer dropped. The remaining `--any-value` drops for "more than 64
paths" (49) and the budget (40) are mostly the transfer, the choices that
exercise it, and the allocation and transfer-instruction flows on top of it;
the rest are config and bootstrap choices (`AmuletRules_SetConfig`,
`DsoRules_AddSv`, `DsoBootstrap_Bootstrap` and others) that exhaust the budget
within a few forks.
What would reach them is a different translation, not cheaper paths: one Quint
`pure def` per Daml-LF definition, with an update as a function from state to
(ok, result, state), so that the model grows with the code and not with its
paths. That would be an issue of its own, starting with a spike on the
transfer, if György takes it up.

The five rows together gave +1 by default and +2 with `--any-value` at
today's limits. Rows 1, 4 and 5 are filed as #100, row 3 is #95, and row 2
(naming the argument list once) needs the sharing above. #100 narrows row 5
to `+`, `-` and `MUL_INT64`, where the prototype also rewrote comparisons, so
its own gain is unmeasured.

## The sharing design that was measured

### 1. Write a shared value once (the main change)

The evaluator shares values while it computes: a `Th` (a thunk, a value
computed at most once) is forced once. But a symbolic value is already text
when it is built: `proj` writes `s.field` around the record's text, and
`builtin_raw` writes its operands' text into the result (`qx`). So a config
field holds the whole config lookup's text, and no thunk is left to share by
the time a step is written. Sharing therefore keys on the text:

- When a `V::Q` longer than 200 characters is built (in `proj`, `bin`/`bin2`,
  and `qv` of a record, list or `if`), the text is looked up in a cache keyed
  by its hash. A new text records `val sN = <text>` and the value becomes
  `V::Q("sN")`; a known text returns its name. This is what the estimate
  above models, at 80 characters (the estimate counted a sub-expression only
  where naming it saves at least 200 characters; the build measures both
  thresholds).
- The pending vals join the path's steps, as `Step::Let`, before the step that
  first uses them.
- **Scope.** A name is valid only where its val was written. The cache is
  emptied at the start of each action and of each attempt (`retry_unjoined`),
  and saved and restored around each branch of a fork, so a val written inside
  a branch is not used outside it. Cached globals (`ev.globals`) outlive an
  action in the default mode; their values hold names only from the action
  that named them, so the cache also covers names inside cached globals: a
  global's value that holds a name is cleared with the cache. A val written
  inside a merged branch is written inside that branch's block of the one `r`
  val (row 1), once.
- **Lambda parameters.** A text that mentions a parameter of a lambda the
  writer is inside (`acc_N`, `i_N`, `p`, from a `fold`, `exists` or `forall`)
  is not closed outside it, and is never named. The writer knows the
  parameters in scope, so this is a check on the value, not on its text.
- **Strictness.** A named value leaves the place where it was guarded. That
  place may be a guard step before it, or an `if` inside one expression (`if
  (j._18.size() == 0) 0 else j._18.getOnlyElement()`, where the value is only
  defined in one branch). A val is safe only if Quint evaluates it when it is
  used, not when it is declared. The Rust evaluator on György's Mac skips
  unused vals (#51, checked by hand), but that is not enough for a val used
  in only one branch of an `if`, and the TypeScript evaluator and Apalache are
  unchecked. **The build's first step checks this on both backends** with a
  fixture whose named value is undefined on the untaken branch. If either
  evaluates eagerly, the text cache cannot tell which values are guarded, and
  the design goes back to György before any more is built.
- **Limits.** The limit on an action's steps (50 × `MAX_EXPR`) counts each
  val once. `MAX_EXPR` applies to each val's own text. The estimate shows
  that the merged forks' `r` vals still pass it by 11 times, so the build
  measures the transfer both with `MAX_EXPR` as it is and with it raised for
  `r` vals only, and the pull request reports both.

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
- **Write a joined operand of `+`, `-` and `MUL_INT64` as one `if`
  expression** (row 5), instead of evaluating the builtin once per branch.
  This is exact: `x - (if c a else b)` is the same number as
  `if c (x - a) else (x - b)`, and `ADD_NUMERIC`/`SUB_NUMERIC` keep the scale
  of their operands. `MUL_NUMERIC` keeps lifting, because its rounding needs
  a known scale. Comparisons keep lifting too, unless both operands are
  numbers: the prototype also rewrote `< <= > >=`, and its `(if` text gets
  past the structured-value check, so `<` on joined records would give
  ill-typed Quint. The cost: a later comparison the evaluator could decide on
  one branch becomes a Quint guard instead.

### Not proposed now: a Quint library for Daml's loops

György asked whether a hand-written Quint operator for daml-stdlib's loops
over `Update` (`forA`, `mapA`, `foldlA`) would serve. It would make the
model grow with a loop's body, not with its paths. But the profile shows that
the transfer's limits come from repeated values, and the largest repeats (the
config lookup, the argument list) are not inside a loop. Sharing is needed
with or without the library.

Working from Daml-LF does not stand in the library's way. The compiler keeps
the stdlib loop as a reference to its definition: the transfer's loop over
its inputs is `$$sc_summarizeAndConsumeInputs_26`, a specialised helper whose
body is `DA.Action:foldlA @Update … $fActionUpdate` in daml-stdlib (package
27c6c2fa… in splice-amulet 0.1.26, read with `lfaudit inspect`). So a library
operator can be matched by package, module and name one definition down (the
by-package check of #84), with the stdlib's package id taken per SDK. It
still needs the loop body as a pure Quint function, and it does not remove
the repeats outside loops, so it stays second to sharing. The library stays the next step if the transfer
still meets the path cap after sharing (rows 4 and 5 counted fewer forks, but
the choices that exercise the transfer meet the 64-path cap on their final
paths: 21 transfer paths times their own).

## Expected gain (before the outcome above)

- The transfer: translated with `--any-value`, if the 21 paths fit the action
  size after sharing. Measured only up to the first size limit, see above.
- The six choices that exercise it: their size falls in the same way, but
  three met "more than 64 paths" on their final paths. Not expected to gain
  from this design alone.
- Elsewhere: other choices drop with "translation too large", "expression
  too large" or the budget for the same cause (`AdvanceOpenMiningRounds`
  writes 112 MB when its limits are raised). The build measures them.

## Acceptance criteria a build would have had

- Each val is written once and used by name. A test on a fixture (a value
  computed once and used in two guards and a create) checks that the model
  has one val for it, and that the verdicts are the same with sharing on and
  off (`--no-share`, a test-only switch).
- A test shows that a val written inside a branch is not used after the fork.
- A test with a `fold` over an unknown list shows that a value mentioning the
  fold's parameter is not named.
- A test of one global used by two actions shows that the second action does
  not use the first action's names.
- A merged fork whose failed branch would crash a tuple (QNT507) still runs
  (`noFollowStale` and the joins fixture's Quint test).
- Row 5: a fixture with a joined amount in a sum, with verdicts equal to
  lifting, and a sabotage row that lets `<` on joined records through.
- Target: the transfer translates with `--any-value`, or the pull request
  names the limit it meets next.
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
