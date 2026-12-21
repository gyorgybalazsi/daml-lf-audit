# #57 Loops as Quint folds

Issue: [#57](https://github.com/gyorgybalazsi/daml-lf-audit/issues/57). It
grew out of Stage 2 of the [#54 design](54-unknown-lists.md), after György
asked whether Quint's `fold` removes the list bound (2026-12-17).

This design was written on 2026-12-17 and parked the same day: the review
found the gain small. It is taken up again as stage 3 of the
[#101 design](101-definitions-not-paths.md), which named two candidates for
that stage: sharing values (#96) or loops as folds over state-passing steps.
#96's sharing is already measured and parked
([96-amulet-transfer-findings.md](96-amulet-transfer-findings.md)), so this
design is the other candidate. The section [Stage 3: the gain
today](#stage-3-the-gain-today) re-measures the gain after #100, #104, #105
and #109. György parked it again on 2026-12-19 to fix the walls behind it
first, and took it up on 2026-12-21 after that work: #113, #117, #81, and
the precondition rule of #119 (#34 and #24 stay open). [Steps with several paths](#steps-with-several-paths) amends the
design from that day's measurement. The rest of the design is the
2026-12-17 text, with the changes noted there.

## Steps with several paths (2026-12-21)

**The ceiling again.** The same `LOOP1` probe on main c4c61ba, after the
walls were fixed, with the same counting:

| | Default | `--any-value` |
|---|---|---|
| All 34 packages, today → `LOOP1` | 257 → 262 (+5) | 271 → 279 (+8) |
| 29 packages without the examples (#55) | 255 → 259 (+4) | 266 → 271 (+5) |

**Most gains have steps with several paths.** A scratch switch `LOOPN`
unrolls each symbolic-tail loop to at most N elements. Every gained choice
but the `AllocationRequestV2` pair has one path at `LOOPN=0`. At `LOOPN=1` it has 1 + k paths when it runs
one such loop whose step has k paths after merging; with several loops the
counts multiply instead (two loops of one-path steps also give 4). So the
column below is the paths at `LOOPN=1` minus one: one step's paths if the
choice has one loop, an upper bound on them otherwise. The build measures
the real steps.

| Choice | Gained in | Paths at `LOOPN=1`, minus one |
|---|---|---|
| `AmuletRules_Amulet_ExpireTransferInstructions` | both modes | 27 |
| `ExternalPartyAmuletRules_ExpireAmuletAllocations`, and its `DsoRules` caller | both modes | 9 |
| `DsoRules_SetSynchronizerNodeConfig` | both modes | 0 (its loop is cut at the size limit, not at paths) |
| `TokenRules`' `AllocationFactory_Allocate`, `TransferFactory_Transfer` (example) | both modes | 3 |
| `OTCTrade`'s `AllocationRequest_Reject` (example) | both modes | 0 |
| `MintingDelegation_AssignAndMint` | `--any-value` | 42 |
| `AllocationRequestV2`'s `AllocationRequest_Accept`, `_Reject` (example) | `--any-value` | 0 paths at `LOOPN=0`, 1 at `LOOPN=1` |

Under the rule above ("one path after merging"), only the one-path loops
would fold: about +1 outside the examples. So this amendment brings **a
step with several paths** into scope.

**Where a step's paths part.** Two kinds of split make sibling paths in
`Gen::run`, and in both the siblings exclude each other:

1. A condition the evaluator cannot decide (`V::Ite`, which an `if` or a
   `case` on a symbolic value becomes): the siblings start with the guards
   `c` and `not(c)`.
2. Interface dispatch (`exercise` or `fetch` through an interface): one
   path per implementing template `T`, each starting with
   `m_T.keys().contains(cid)`. These exclude each other because no
   contract id is in two maps: the maps start empty and every create takes
   a fresh id from `nextCid`. Inside the fold the ids `nextCid + c0 + acc.n`
   are fresh as well, so the invariant holds there too.

A third kind is **not** exclusive: an `anyb` fork. With `--any-value`, a
`case` on an unknown value (`any_alt`) and a loop over an unknown list
(`fold_unknown`) split on a fresh boolean `anyb_k`, which the action
declares once at its top (`take_any`), not as a `Step::Nondet`. Inside a
lambda that boolean would be one value for the whole loop, so every
element would take the same alternative: an under-approximation. A step
that creates an `anyb` (the action's `any_bools` grows while it runs)
therefore falls back to unrolling, as a `nondet` does.

An action today joins sibling paths with `any { … }` (`render_tree`),
which allows both where guards overlap. A fold must choose one branch per
element, so it relies on the exclusion above. That is new: nothing relied
on it before. So the build records the kind of each split in `Tx` when it
makes it (an `Ite` pair, or a dispatch over one contract id) and folds only
a step whose every split is of kind 1 or 2. It does not parse guard text.
A unit test feeds the fold hand-made steps with an unrecorded split, since
the evaluator makes none today, and a sabotage row deletes the check.

**How.** The lambda body writes the step's paths as a tree, as
`render_tree` writes an action's paths (#105), but as an expression:

- A shared prefix is written once. Its guards are gated as `render_branch`
  gates them: `if (g) rest else { ...acc, ok: false }`.
- Where paths part, each branch becomes a `val` holding the accumulator
  that branch leaves: the record `{ ok, m_T…, n, v }`, or `ok: false` where
  one of its guards fails. The branches are then chained:
  `if (b1.ok) b1 else if (b2.ok) b2 else … else bk`. The branches exclude
  each other, so at most one is `ok`, and the chain picks it. If a branch's
  split guard held but a later guard failed, its siblings' split guards
  are false, so every branch is `ok: false` and the element's step fails,
  as in Daml.
- A branch's `n` and value are its own, so branches with different numbers
  of creates are fine: later elements count their ids from that branch's
  `acc.n`.
- Branch `val` names come from the evaluator's one `fresh` counter, so two
  branches never define the same name (Quint does not allow shadowing).
  A nested loop's lambda takes fresh names for its `acc` and `x` too.

**What still falls back to unrolling:**

- a step with a `nondet` or an `anyb`;
- a step with a split that is neither kind 1 nor kind 2;
- a step with more than 64 paths, the action's own limit;
- a step whose lambda passes the size limit of one `val`
  (`translation too large`, 50 × `MAX_EXPR`);
- every other condition in [The marker](#the-marker).

**What it costs.** The lambda holds one copy of every path of the step,
which is what the model holds today at length 1. At length N, today's
model holds 1 + k + k² + … + k^N paths for a step of k paths, which is why
these choices are dropped. The fold writes the k paths once and leaves the
length to Quint.

`MintingDelegation_AssignAndMint` gains only with `--any-value`, where its
step may well hold `anyb` forks; if so it stays unrolled and the gain is
smaller. The build reports which gains it reaches.

The acceptance criteria below change with this amendment: criterion 1
reads "has no `nondet` or `anyb` and its paths part only at splits of kind
1 or 2" instead of "has one path", and the fixture of criterion 3 gains a
step with an `if` on the element whose branches create different numbers
of contracts, and a step that exercises through an interface with two
implementers.

## Stage 3: the gain today

**Ceiling.** A fold runs the loop's step once, on a symbolic element. Its
path and budget cost is about that of an unrolled loop of one element. So
cutting every update loop over a symbolic list to one element gives an
estimate of what folding can gain. The scratch switch `LOOP1` sets the
unrolling depth of `Ev::fold`'s symbolic-tail case (the loop this design
folds) to `min(1, lists.symbolic)` and changes nothing else. The
measurement ran on Splice at main 52cc3b6, over 34 packages, each run with
every other package as `--with`. The counting script finds 370 business
choices, the book 369.

| | Default | `--any-value` |
|---|---|---|
| Business choices today | 244 / 370 | 263 / 370 |
| With `LOOP1` | 249 (+5) | 273 (+10) |
| Actions over 64 paths, today → `LOOP1` | 15 → 0 | 21 → 2 |
| Actions out of budget, today → `LOOP1` | 23 → 19 | 90 → 85 |

The last two rows count actions, with each interface copy counted
separately, each under the first drop reason any package's run gives it.
Counted instead as "dropped for paths in any run", `--any-value` goes from
28 to 10: the ANS and Subscription payment choices,
`DsoRules_CollectEntryRenewalPayment` and
`ExternalPartyAmuletRules_ExpireAmuletAllocationsV2`. Default mode gives
15 → 0 either way.

So in default mode update loops cause every path-limit drop left, and with
`--any-value` most of them. But most of those choices then stop at another
limit:

- `text concatenation of symbolic text`: 26 business choices with `LOOP1` by
  default, 22 today;
- `recursive data type AnyValue` (#24): 25;
- `update over a list of unknown length` (#54's rule): 19, 17 today;
- the budget (#34): 19;
- the size limits (`expression too large` 4 → 9, `translation too large`
  4 → 7);
- with `--any-value`, `application of a non-function` (#81).

The business choices `LOOP1` adds to the count:

- **Both modes (+5):** `AmuletRules_ConvertFeaturedAppActivityMarkers`,
  `DsoRules_AmuletRules_ConvertFeaturedAppActivityMarkers` (a DsoRules
  choice that exercises it), `DsoRules_SetSynchronizerNodeConfig`, and
  `AllocationFactory_Allocate` and `TransferFactory_Transfer`. The last two
  count only through `TokenRules` in splice-test-token-v1, a token-standard
  example package (#55).
- **`--any-value` only (+5 more):** `ExternalPartyAmuletRules_ExpireAmuletAllocations`,
  `DsoRules_ExpireAmuletAllocations`, `MintingDelegation_AssignAndMint`, and
  `AllocationRequestV2`'s `AllocationRequest_Accept` and `_Reject`. The last
  two translate only in splice-token-test-trading-app-v2, an example package
  too.

Without the example packages the ceiling is therefore about +3 by default
and +6 with `--any-value`.

The Amulet transfer itself (`ExternalPartyAmuletRules`'
`TransferFactory_Transfer`) is not among the gains. With `LOOP1` its two
interface copies still stop at `recursive data type AnyValue` (#24) by
default. That does not depend on the test packages: the same happens with
them left out of `--with`. With `--any-value` the V1 copy stops at
`application of a non-function` (#81) and the V2 copy at `AnyValue`.

**An estimate, not a strict bound.** `LOOP1` still writes two branches per
loop (lengths 0 and 1), where a fold writes one path. So a fold can gain
more where several loops multiply their paths, or where the step written
twice passes a size limit. It can also gain less. `LOOP1` shortens loops
that a fold leaves unrolled:

- a step with a `nondet` (with `--any-value` most of these steps choose an
  unknown value);
- a step with more than one path after merging;
- a step whose marker does not run exactly once;
- a step with effects on both sides of the marker;
- a step whose value does not translate (`to_q`);
- a loop whose result is used in a pure context;
- a pure step that can fail (the probe gives "a fold step that can fail").

Since #100 a merged fork is one `val`, which makes one-path steps more
common than on 2026-12-17. Since #104 a step that calls a definition writes
that call as a `pure def`, which a fold's lambda can call.

**Cost.** The build is large and high risk. It changes the meaning given to
`mapA_`, `forA_`, `mapA`, `forA`, `foldlA` and `foldrA` over a symbolic
list. It adds a symbolic `nextCid` base and two new update values,
`V::Loop` and `V::LoopRest`. It needs a new fixture built on the Mac and two
reviewers.

**The choice for György.**

1. **Build it** as designed below. Gain: at most about +5 by default and +10
   with `--any-value` (+3 and +6 without the example packages). Lists longer
   than 4 also become checkable (criterion 4).
2. **Park it again** and first work on the walls behind it:
   - `recursive data type AnyValue` (#24);
   - `text concatenation` and `update over a list of unknown length`;
   - the budget (#34);
   - `application of a non-function` (#81, 10 business choices with
     `--any-value`).

   Each of these also caps what a fold can gain.

Recommended: **2**. The ceiling is small, and four of its ten
`--any-value` gains are example packages that #55 may take out of the
count. The walls in option 2 stop more choices than the loops do. If György
picks 2, this doc merges as the record of the measurement, and #57 stays
open.

## Problem

A choice that runs an update once per element of a list is translated by
unrolling the loop. `Ev::fold` meets a symbolic list `l` (a Quint expression,
such as a choice argument or a contract field) whose step is not a pure value.
It then builds one branch per length:

```
if (l.length() == 0) <fold over []>
else if (l.length() == 1) <fold over [l.nth(0)]>
...
else if (l.length() <= 4) <fold over [l.nth(0), …, l.nth(3)]>
```

and `Gen::run` turns each branch into a path of the action. The cost is in
paths, not in Quint:

- **Each length is a path.** A loop up to 4 elements gives 5 paths. A fork
  inside the step that #27 and #46 cannot merge doubles the paths of every
  element, so a loop of 4 elements with one such fork gives 1 + 2 + 4 + 8 + 16
  = 31 paths. A choice over 64 paths is dropped, and on Splice on 2026-12-17 that was
  the largest reason left (46 of the 120 dropped business choices; for today
  see Stage 3 above).
- **The bound is the unrolling depth.** `--max-list N` (#54) raises it, but
  every extra element multiplies the paths again. So a model whose code
  compares a length to a constant above about 4 cannot be checked.
- A list longer than the unrolling depth disables the action (the last branch
  guards `l.length() <= N`), and the action is listed as "Bounded".

## Idea

Translate such a loop into **one Quint `foldl`** over the list. Its
accumulator is a record that carries the state the loop changes:

```quint
val L = l.foldl({ ok: true, m_Item: Item_acs, n: 0 }, (acc, x) =>
  if (not(acc.ok)) acc else
  <the step's vals and guards, gated as on a path>
  { ok: true, m_Item: <the step's new map>, n: acc.n + <creates in the step> })
```

followed on the path by the guard `L.ok`, the maps `L.m_Item, …` and
`nextCid + L.n`. The whole loop is one path, whatever the list's length. The
list's length is then limited only by its domain (`--max-list N`), not by
paths. So `--max-list 10` costs a larger domain, not 2^10 paths.

**Checked on Quint 0.35's TypeScript backend** (the scratch model is
reproduced in the build's PR). A `foldl` over a list of up to 3 contract ids
typechecks and runs, and the simulator finds a violation that needs two
iterations. The step archives the contract named by each element and creates
a new one (`keys().exclude(…).mapBy(…)`, then `put(nextCid + acc.n, …)`).
Inside the lambda, the branch not taken is not evaluated: a `get` on a
missing key behind `if (acc.m.keys().contains(x))` does not run. That is the
same rule `render_branch` relies on for a path's `val`s (#46). The Rust
evaluator, György's default, is checked on the Mac before the build starts,
as for #46.

## How a step becomes a lambda

### The shapes of Daml loops

In `daml-stdlib`, `digital-asset/daml` at `sdk/compiler/damlc/`, read
2026-12-17, the loops are folds that build one update:

| Function | Definition | Where the step runs `acc`, and the order |
|---|---|---|
| `mapA_`, `forA_` | `foldr ((*>) . f) (pure ())` (`DA/Foldable.daml`) | after the element's effects: list order |
| `sequence_` | `foldr (>>) (return ())` (`DA/Foldable.daml`) | after the element's effects: list order |
| `mapA`, `forA` | `foldr (\x y -> liftA2 (::) (f x) y) (pure [])` (`DA/Internal/Prelude.daml`) | after the element's effects, then a pure cons: list order |
| `foldlA` | `foldl (\acc y -> do v <- acc; f v y) (pure x)` (`DA/Action.daml`) | before the element's effects: list order |
| `foldrA` | `foldr (\y acc -> do v <- acc; f y v) (pure x)` (`DA/Action.daml`) | before the element's effects: reverse order |

`FOLDL` and `FOLDR` are left- and right-associative folds
(`community/daml-lf/spec/daml-lf-2.rst` in `digital-asset/canton`, read
2026-12-17). For a fold that builds an update, what matters is where the
step runs `acc`, the update built from the other elements, relative to its
own effects. In a `foldr`, `acc` covers the elements after this one, so
running it after the element's effects visits the list in order. In a
`foldl`, `acc` covers the elements before this one, so running it first
visits the list in order. The other two combinations visit it backwards. The
Quint fold follows: `l.foldl(…)` in order, or `range(0, l.length())` over
`l.nth(l.length() - 1 - i)` backwards, as `Ev::fold`'s pure case already does.

### The marker

To find one element's effects, the build runs the step once on a symbolic
element and a **marker** in place of `acc`. The element is
the lambda's `x`, or `l.nth(…)` when the loop runs backwards. The marker is
a new update value, `V::LoopRest`: running it adds nothing to the path, and
its result is the symbolic value `acc.v`, the value of the other elements'
update. `Gen::run` runs the step's update with:

- the contract maps read from the accumulator (`acc.m_T` for each template
  the loop may change: those it creates, archives or exercises a consuming
  choice on);
- contract ids counted from `nextCid + c0 + acc.n`, where `c0` is the number
  of creates on the path before the loop (`Tx` gains a symbolic base for
  `nextCid`; today it is the constant `nextCid`);
- the marker as the step's `acc` argument.

The result must be **one path** after merging (#27, #46), with **no
`nondet`**, that runs the marker **exactly once**. Either everything before
the marker is pure (`acc` runs first), or everything after it
is (the element runs first). Which of the two holds, together with `foldl`
or `foldr`, gives the order. Anything else falls back to unrolling, as today,
and so does a step that fails to translate.

The step's guards and `val`s become the lambda's body, gated with
`render_branch` (`if (g) rest else { ...acc, ok: false }`), so a failed
check stops the later reads, as on a path. The guards keep their meaning:
authorization, visibility, `ensure`, each `assert`, and every fetched or
exercised contract being active, all against the maps in the accumulator.

### The loop's value

- **`mapA_`, `forA_`, `sequence_`**: the value is `()`.
- **`foldlA`, `foldrA`**: the value is the step's result after the marker,
  carried as `acc.v`.
- **`mapA`, `forA`**: the value is built after the rest of the loop
  (`liftA2 (::)` puts a pure cons after the marker). The lambda appends each
  element's result to `acc.ys`, and the value is `acc.ys`. More generally,
  when only a pure expression follows the marker, its free step-local `val`s
  are collected per element. A second, backward fold over those collections
  then builds the value, so the order of the values matches Daml's.

A value that does not translate to Quint (`to_q`) falls back to unrolling.

### What the path keeps after the loop

- The maps become `L.m_T`, and later creates count from `nextCid + c0 + L.n`.
- `seen` (the contracts whose visibility is already guarded) is what it was
  before the loop. A contract seen inside the loop is checked again later,
  which is redundant but never wrong.
- The action is not listed as bounded for the loop itself: the fold covers
  every length the list's domain holds. A list argument is still bounded by
  its domain (#58).

## Where

- `Ev::fold`, the symbolic-tail case. Instead of unrolling, it returns
  `V::Loop { left, f, z, prefix, tail }`, an update value that `Gen::run`
  translates. Forcing it anywhere else (a `case`, a builtin) unrolls it as
  today. So a pure use of a loop's result is unchanged.
- `Gen::run` gains `V::Loop` and `V::LoopRest`. A new `Gen::fold_loop`
  builds the lambda and returns the path with `L`'s fields, or `None` to
  fall back.
- `Tx` gains the symbolic `nextCid` base. `assigns` writes
  `nextCid' = <base> + created`.
- Nested loops reuse the same function: the inner lambda reads the outer
  accumulator's fields as its maps.

## A switch to turn folding off

`--no-fold` keeps today's unrolling, as `--no-merge` does for #27. It lets an
auditor compare the two translations, and it gives the tests a control.

## Loops over lists of unknown length (#54)

Under `--any-value`, #54 runs a loop over an unknown list 0 to N times,
choosing among the results with N + 1 `anyb`s. Folding it would need the
list itself as a `nondet`: a length, then each element's unknown parts, all
picked at the top of the action, since Quint picks values only there. Each
element is an unknown of a type the evaluator often does not know, so this
needs `any_value_of` to learn the element type first. That is a different
change, and the paths it would save are few: the #54 loops met the budget,
not the path limit, on Splice. **This design narrows #57 to symbolic
lists.** Unknown lists keep #54's rule, and a follow-up issue holds the rest.

## Measurements (2026-12-17)

Superseded by [Stage 3: the gain today](#stage-3-the-gain-today) above.

Splice, 2026-12-17, after #58, `--any-value`, `--with` every Splice DAR. The
numbers count the business choices that the 34 main packages translate
themselves (214 at the default bounds; the book's 235 also counts interface
choices that an implementer translates). A smaller `--max-list` shortens
every unrolled loop, so it shows how much the unrolling costs:

| `--max-list` | Translated | Over 64 paths | Budget exhausted |
|---|---|---|---|
| default (4, 2, 2) | 214 | 43 | 37 |
| 1 | 231 | 27 | 25 |
| 0 | 277 | 11 | 14 |

This is an upper bound on what folding can gain, not a prediction.
`--max-list 0` also empties every list argument and every unknown list, so
some choices translate because their lists are empty, not because a loop is
cheaper. It shows, though, that lists account for most of the remaining path
and budget drops. The budget falls too, because each unrolled length is
evaluated separately. A fold evaluates the step once, so it saves budget as
well as paths. The build measures the real gain.

## Out of scope

- Loops over lists of unknown length (see above).
- A loop whose step has a `nondet` or an `anyb` (an `--any-value` choice
  inside the step), a split other than a condition or an interface
  dispatch, more than 64 paths, or a lambda over the size limit. These are
  unrolled as today. (Until the 2026-12-21 amendment, a step with more than
  one path was out of scope too.)
- Recursion written as a `case` on the list rather than a fold.
- Maps of more than one entry (#66).

## Acceptance criteria (proposed: they replace the issue's draft)

1. A loop over a symbolic list, written with `mapA_`, `forA_`, `mapA`,
   `forA`, `foldlA` or `foldrA`, whose step creates, archives, fetches or
   exercises contracts, becomes one Quint `foldl` (one action path) when its
   step has no `nondet` or `anyb` and its paths part only at splits that
   exclude each other (a condition, or an interface dispatch). Otherwise it
   is unrolled as today.
2. With `--no-fold`, the model is today's, byte for byte (golden files).
3. On a new fixture, the fold and `--no-fold` give the same Quint verdicts
   at `--max-list 2` and 3. The fixture covers each of the functions in
   criterion 1, the reverse order of `foldrA`, a guard that fails in the
   second element, a create inside the loop, a step with an `if` on the
   element whose branches create different numbers of contracts, and a
   step that exercises through an interface with two implementers.
4. A fixture choice whose bug needs 6 elements (a length compared to 5) is
   found with `--max-list 6` within the path limit, and is not found with
   `--no-fold` (dropped for paths, or not reached).
5. The book's chapter on bounds says which loops are folds and which are
   still unrolled. Splice's coverage numbers are re-measured.

## Tests for the build (`Closes #57`)

- A new fixture, `daml/loops`, our own Daml, built on György's Mac.
- Golden-file comparison of `--no-fold` against today's output for every
  sample DAR.
- The Quint verdicts of criterion 3, and the bug of criterion 4, as tests
  that need `QUINT`.
- Sabotage rows: the marker accepted twice; reverse order taken as list
  order; `ok` not checked at the top of the lambda; `c0` left out of the
  contract-id base; `seen` kept from inside the loop; the branch chain
  taking the first branch without checking its `ok`; a step with an `anyb`
  folded; the split-kind check deleted (unit test).

## Risk

This is high risk: it changes the meaning the Quint translation gives a
Daml-LF construct, and it is large. The build gets two reviewers, the second
on Fable, as CLAUDE.md asks.
