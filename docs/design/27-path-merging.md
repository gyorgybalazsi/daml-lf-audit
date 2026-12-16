# #27 Merging paths in `lfaudit quint`

Issue: [#27](https://github.com/gyorgybalazsi/daml-lf-audit/issues/27). Status: accepted by György on
2026-12-16 (stage 1 under #27, stage 2 as its own issue, with the `--no-merge` switch).

## Problem

`lfaudit quint` turns a choice into one Quint action whose body is a disjunction of *paths*
(`any { … }`). A path is one way through the choice's update: its guards, its `val`s and the
contract maps it leaves behind (`struct Tx` in `src/quint.rs`). A *fork* is an `if` or `case`
in update position (`V::Ite` in `Gen::run`). Today every fork copies the path, evaluates both
branches, and then evaluates *everything after the fork* once per copy (`Gen::block`). Sequential
forks therefore multiply: seven `when`s in a row give 128 paths and 128 evaluations of the rest of
the choice. At more than 64 paths the choice is dropped ("more than 64 paths"), and the repeated
evaluation is also what spends the evaluation budget (#34).

The comment on #27 measured raising the cap to 1,024: only 3 choices more translate, and 37 then
run out of budget. The cap is a symptom. The forks themselves have to be cheaper.

## Measurements (2026-12-16, `--any-value`, `--with` all Splice DARs, Splice's 34 main packages)

A scratch build logged, at each fork, what its two branches added to the path (no merging). Over
the 68 actions dropped for paths (95,472 fork events, nested ones counted):

| Branches add | Share of all forks | Share of the 28,027 forks that give two paths |
|---|---|---|
| nothing on one side (that branch aborts) | 70.6% | (already one path today) |
| guards only | 14.6% | 49.7% |
| effects that change the same templates' maps, with the same number of creates | 6.7% | 22.9% |
| different effects | 8.0% | 27.4% |

"Guards only" means no `val`, no `nondet`, no create or archive: the branches differ only in what
they require and in the value they return. Most are `when`/`unless`/`forA_ (Optional)` checks and
`case`s whose arms compute a value with `pure`. Example: `AmuletConversionRateFeed_Update` in
`splice-amulet-name-service` (`when (useFeaturedAppMarkers …)`, `forA_ markerContextO`).

A scratch prototype of stage 1 below (behind an environment variable, same binary for both
columns, `main` at 39856c5) gave:

| `cov_cmp` over Splice's main packages | without merging | with stage 1 |
|---|---|---|
| business choices translated, of 319 | 209 | 214 |
| interface choices translated, of 101 | 48 | 55 |
| actions dropped for "more than 64 paths" (`cov_with` summary: each package's own choices) | 68 | 51 |
| paths in the 541 main-package actions translated by both | 1,142 | 753 (37 actions have fewer paths, none more) |
| actions translated without merging but not with it | – | 0 |
| actions translated by both that became approximated or bounded | – | 0 |

`cov_cmp` counts a package's own templates' choices and gives no credit through implementers, so
its 209 is not the README's "230 of 355" (which counts differently); the build PR updates the
README's own numbers.

Newly translated: `Allocation_Withdraw` (twice), `TransferInstruction_Reject` and `_Withdraw`
(four), `ProcessRewardsV2_ProcessBatch` (twice), `RewardCoupon_AssignBeneficiaries`,
`AmuletRules_AllocateDevelopmentFundCoupon`, and splitwell's `Group_Net` and
`SplitwellRules_Net`. Five actions move from the path limit to another limit: two in
`splice-test-token-v2` to #24 (recursive `AnyValue`), `DsoRules_AddSv` and `DsoRules_AddConfirmedSv`
to the evaluation budget (#34), `ExternalPartyAmuletRules_ExpireAmuletAllocationsV2` to
"translation too large". Without `--any-value`, on `splice-amulet`, `splice-dso-governance` and
`splice-wallet`, the same build translates 1, 3 and 2 actions more and loses none.

With merging on, `just test` still passes 28 tests, and no fixture's model changes: **no fixture
has a guard-only fork today**, so the build needs a new one. `Locker.Many` in `daml/approx`
(`payIf` seven times, asserted dropped for "more than 64 paths" in `tests/sample_dar.rs`) stays
dropped, because its branches create.

A first prototype was unsound, and the independent review caught it: it cut the merged path back
to the length *after* the fork guard `c` (so every merged path still required `c`, losing the
`not(c)` side), and it read each branch's guards from one step too late (skipping a branch's first
guard). Its numbers are discarded. The build takes three marks: the length before the fork, and
each branch's length after its own fork guard.

## Options

1. **Raise the cap.** Measured on #27: 3 choices, then the budget. Rejected as the main fix; it
   stays available later.
2. **One Quint action per path group.** Splits the text, not the work: every path is still
   evaluated, so the budget runs out the same way. Rejected.
3. **Merge paths at the fork.** Evaluate the rest of the choice once, on a single path whose value
   is `if (c) a else b`. Chosen, in two stages.

## Stage 1: merge forks whose branches add only guards

In `Gen::run`, at `V::Ite(c, a, b)`: record `pre`, the path length before the fork; push `c` on
one copy and `not(c)` on the other and record each copy's length after it (`ma`, `mb`); run both
branches as today. When each branch returns exactly one path and added only `Step::Guard`s after
its mark, return one path instead of two:

- the steps up to `pre`, then one guard `(if (c) and { Ga… } else and { Gb… })`, where an empty
  side is `true`; when both sides are empty, no guard at all,
- the value `V::Ite(c, va, vb)`.

Otherwise keep both paths, as today. Merging works bottom-up: an inner fork that merged returns
one path, so its outer fork can merge too.

**Guards only implies the rest is equal.** `seen` grows only in `visible`, called from `fetch` and
`exercise_choice`, and `maps` and `created` change only in `create` and in a consuming exercise.
Each of those pushes a `Step::Let` first. So in a guards-only branch, `seen`, `maps` and `created`
equal their values before the fork. The build keeps this as a `debug_assert!`, not as a merge
condition.

**Why it is exact for the path condition.** The two old paths were `c ∧ Ga ∧ R(va)` and
`¬c ∧ Gb ∧ R(vb)` with the same effects, where `R` is the rest of the choice. The merged path is
`(c ∧ Ga ∨ ¬c ∧ Gb) ∧ R(if c then va else vb)`. That is the same set of transitions, provided that
`R` translates the merged value as exactly as it translated each concrete one.

**Where `R` may translate the merged value less exactly.** `V::Ite` is handled in most places,
but not all of them. These are departures. Each would show up as an action translated before and
dropped or approximated after, and the measurement above found none:

- `known_length` has no `Ite` arm, so sorting or deduplicating a merged list is "a list of unknown
  length" (dropped in default mode, approximated with `--any-value`).
- `CreateInterface` of a merged `Ite` of interface values fails ("create through an interface of a
  non-interface value").
- With `--any-value`, `create` replaces payload fields one by one only for a record payload, so a
  merged `Ite` of records is replaced whole.
- `qv_raw` on an `Ite` with a failing side reports #25 ("a conditional exception inside an
  expression"), where the old path was simply infeasible.
- `lift` and the builtins push operations through `Ite`, so expressions over several merged values
  can grow with their product and reach `MAX_EXPR`. That is what moved
  `ExternalPartyAmuletRules_ExpireAmuletAllocationsV2` to "translation too large".

The build PR's re-measurement reports "translated before but not after" and "newly approximated or
bounded" in both modes. Both must be empty, or each entry is named and accepted.

**Size.** Guard text now grows with the sum of the branches, not their product. The existing
"translation too large" limit (`50 * MAX_EXPR`) and the fork counter (`16 * MAX_PATHS`) stay as
they are.

## A switch to turn merging off

`lfaudit quint --no-merge` keeps every fork as two paths, as on `main` before this change. It is
documented in `--help` and the README. It exists for two reasons:

- **A differential test** (`merging_does_not_change_quint_verdicts`): for the new fixture, and
  for every existing fixture DAR with a Quint property, build the model with and without
  `--no-merge`, run Quint with the same invariants and seeds on both, and require the same verdict
  (holds or violated) for every invariant. This compares the merged model with today's directly,
  not only through the reasoning above. On the new fixture, the unmerged model drops the 128-path
  choice, so there the test runs a smaller variant of the same choice (three forks, 8 paths) that
  both builds translate.
- **A way back without a revert:** if a merged model is ever suspected, the same DAR can be
  translated without merging and the two compared.

The switch defaults to merging on. It is a flag on `Options` passed to `Gen`, not an environment
variable.

## Stage 2 (proposed as a separate issue): merge branches with effects

For the forks whose branches create or archive (the 22.9% that change the same maps, and part of
the rest), the branches' `val`s cannot simply be hoisted. A branch-local `m.get(k)` fails at run
time when its key is absent (Quint error QNT507). Instead, the join becomes one tuple-valued `val`:

```quint
val j = if (c) { val x1 = …   val m1 = …   (and { Ga… }, m1, va) }
        else   { val y1 = …               (and { Gb… }, T_acs, vb) }
```

followed by the guard `j._1`, the contract maps `j._2, …`, and the value `j._n`. It applies only
when both branches create as many contracts (so `nextCid` agrees), neither has a `nondet`, and both
values translate to Quint (`to_q`); `seen` becomes the intersection of both branches. Checked on
Quint 0.35's TypeScript backend by the author and again by the reviewer: the construction
typechecks and runs, an unused `val` and the branch not taken are never evaluated, and a used
`get` on a missing key does raise QNT507. The Rust evaluator (#20, György's default) has not been
checked; the stage-2 issue starts by checking it on the Mac.

**Correction (2026-12-16, building #46).** The tuple above cannot carry the guard: Quint builds
every element of a tuple, so `j._1` being false does not stop `m1`'s `get` on a missing key, and
the run stops with QNT507 instead of disabling the action (checked on the TypeScript backend). The
build uses two `val`s instead: `ok`, each branch's guards gating its `val`s
(`if (g) rest else false`), checked on the path before `j`, the tuple of maps and value parts, is
read. Both evaluators skip the untaken branch and an unused `val` (checked on György's Mac with the
Rust evaluator of Quint 0.35). The build also lets branches create different numbers of contracts
(the shorter one skips ids) and joins values part by part (records, `Some`, constructors, list
cells). See #46's PR.

Stage 2 is a larger change to how steps render, and its gain can only be measured after stage 1.
Under the rule that scope never grows, it becomes its own issue, blocked by #27.

## Out of scope

- The one-path-per-implementer split in `ExerciseInterface`/`FetchInterface`, an n-way split that
  is not an `if`; it would need stage 2's join.
- The evaluation budget itself (#34) and recursive `AnyValue` (#24).

## Tests for the build (stage 1, `Closes #27`)

- **New fixture, our own Daml** (`daml/paths`, built on the Mac): a choice with seven sequential
  guard-only forks (`when`, `unless`, a `case` on an `Optional` argument that returns a value
  through `pure`), then a create that records the values. That is 128 paths, so the choice is
  dropped on `main` (the test fails without the change). The test asserts that it translates as
  one path, and runs the model in Quint with two properties:
  - **reachability:** a witness invariant per branch value, violated when that value is reachable.
    It fails if a merge drops a side (the first prototype's bug).
  - **safety:** an invariant that must hold: a value that the fixture produces only when the
    `not(c)` branch's own check fails is never recorded. It fails if a merge loses a branch guard
    or the `else` side of the merged guard (the model then does more than the ledger).
- **Model text:** the merged guard for one fork reads `(if (c) and { … } else and { … })`, and a
  fork whose sides add no guard leaves no guard.
- **Not merged when the effects differ:** `Locker.Many` stays dropped for paths. It is the
  existing pin, and the new fixture's model shows two paths for one fork with a create in one
  branch only.
- **Sabotage rows**, all run and listed in the PR: cut back to `ma` instead of `pre` (keeps `c`);
  read the branch guards from `ma + 1`; drop the `else` side of the merged guard; merge when a
  branch added a `val`.
- **Differential test** with `--no-merge`, described above.
- **Splice re-measurement** in the PR body, in both modes, with the two empty lists above. It
  compares `main` with the build, and the build with and without `--no-merge`.

## Expected README change

In the build PR: the plan table's row of 56 choices dropped for more than 64 paths and the
coverage counts change to the build's measured numbers.
