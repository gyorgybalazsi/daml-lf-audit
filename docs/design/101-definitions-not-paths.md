# #101 Translating definitions, not paths

Issue: [#101](https://github.com/gyorgybalazsi/daml-lf-audit/issues/101).

This is the spike's report. It measures, on Amulet's transfer, three ways to
make the Quint model grow with the code instead of with its paths, and
proposes a staged build. It asks György to choose how far to build.

## Problem

`lfaudit quint` evaluates each choice symbolically and writes every path it
finds in full. #96 (findings in [96-amulet-transfer-findings.md](96-amulet-transfer-findings.md))
showed what that costs. Amulet's transfer, translated with `--any-value` and
the size limits raised 50×, is a 154 MB Quint action that xz compresses to
83 KB. With `--any-value`, 89 of today's drops are "more than 64 paths" (49)
or the evaluation budget (40). Most of them are the transfer, the choices
that exercise it, and the allocation and transfer-instruction flows built on
it.

## What the transfer is made of

`lfaudit inspect` of `splice-amulet-0.1.26.dar` shows the transfer's call tree:

- **500 of splice-amulet's own definitions**, about 4,700 lines of Daml-LF,
  reached from the choice's controller and body (`$$sc_AmuletRules_15`,
  `$$sc_AmuletRules_17`).
- **127 names from other packages.** Most are daml-stdlib, and many of those
  are `Show` code (`GHC.Show:showString` alone is used 104 times), which
  builds texts for error messages.
- **Loops are daml-stdlib references, not inlined code.** The loop over the
  transfer's inputs is `$$sc_summarizeAndConsumeInputs_26`, a helper whose
  whole body is `DA.Action:foldlA @Update … $fActionUpdate`. Its step is one
  lambda, `\s ds -> case ds of …`, with nine alternatives and a record
  accumulator (`TransferInputsSummary`). Splice-amulet has 50 such loops:
  `forA_` (19), `DA.Traversable:forA` (16), `DA.Internal.Prelude:forA` (7),
  `mapA` (5), `foldlA` (2) and `foldrA` (1). Some run over `Optional`, not a
  list. One DAR can carry several daml-stdlib builds, so stdlib must be
  recognised by package name and version (#84), not by one package id.

## What Quint can express

Checked with `quint typecheck` and `quint run` (0.35, TypeScript backend):

| Construct | Quint |
|---|---|
| An operator that takes an operator (`twice(f, x)`), a lambda passed to `foldl` | works |
| An operator that returns an operator (`adder(n)` returning `(x) => x + n`) | refused: "Result cannot be an operator" |
| A lambda inside a record value (`{ plus: (a, b) => a + b }`) | the typechecker crashes (`Cannot read properties of undefined`) |
| A list of lambdas | refused by the parser |
| A recursive definition | refused: "Use fold and foldl instead of recursion" |
| `pure def` without type annotations | works: the generated defs below typecheck on all ten fixture DARs |

Daml-LF needs every refused row: type-class dictionaries are records of
functions, `Update` values are passed as arguments, and helpers are partially
applied. So "one `pure def` per LF definition" cannot be literal. A
translator must **specialise**. Wherever a function argument is known when
the call is translated (a dictionary, a lambda, a `foldlA` step), it writes a
first-order `pure def` for that call and reuses it for the next identical
call. The evaluator already knows those arguments, because it evaluates them.

## Three measurements

Each was prototyped on `main` at efb9222 behind an environment switch. The
diff is in the project files (`101-prototype/puredef.diff`), on top of #96's
prototype rows 1 to 5 (`96-prototype/prof96.diff`), which were on in every
run below.

### Stage 1: pure helpers as `pure def`s (measured)

A call of a non-stdlib global on arguments that Quint can write (no function
values) becomes a call of a `pure def`. The body is evaluated once, with
symbolic parameters, and the def is memoised per definition, type arguments
and arity. A body that Quint cannot write as one expression (a function
value, an abort inside, a fresh `--any-value` boolean) keeps today's
inlining, so the change only writes in one place what was already written
inline.

- The splice-amulet module gets 334 defs, 87 KB in all; the transfer action
  calls 73 of them (about 12 KB, counting the defs they call).
- The transfer action shrinks from 154 MB to 88 MB. Both are complete
  translations with 21 paths: the 154 MB one needed the limits raised 50×,
  the 88 MB one 5×.
- **Splice at today's limits: default 244/369 (from 242), `--any-value`
  262/369 (from 256)** (the counting script finds 370, the gap CLAUDE.md
  names). Gained with `--any-value`:
  `TransferPreapproval_Send`, `TransferPreapproval_SendV2`,
  `TransferCommand_Send` (the transfer group's first members, all
  approximated through `NUMERIC_TO_TEXT`), `Allocation_Cancel`,
  `AllocationRequest_Reject` and `OTCTrade_RequestAllocations`. Lost:
  `AllocationRequest_Withdraw`, which now exhausts the budget.
- `BatchedMarkersProxy_CreateMarkersV2` is no longer approximated: its
  `<=` on a sum is now `pd20_…(…) <= 100000000000000`, an int comparison
  the structured-value check (#95's first-character heuristic) let through
  because a def call starts with neither `{` nor `[`. Here that is a correct
  gain; in general a def returning a record or list could now reach Quint's
  `<=`, so the build must decide that check by type (#95) first.
- Six choices gain one path (4 → 5, `AmuletRules_Mint` and others). A value
  that was known becomes a def call, so a later `if` on it is no longer
  decided while translating.
- **`just test` with stage 1 on: 39 passed, 9 failed.** Every Quint verdict
  test passed: the vault variants, the duplicate mint, the merged-path and
  merged-effect verdicts, sorting and map order against Daml, `show`, and
  dropped choices. The nine failures are model text: four golden models are
  stale, three tests look for an expression that is now inside a def, one
  drop reason changed (`create Wide`: budget, not "expression too large"),
  and one test finds that the default and `--any-value` models of a fully
  translated DAR now differ. The last is not yet explained, and the build
  must explain it before anything merges.

#### Typecheck and run

- The ten fixture DARs' models, with defs, typecheck.
- A real Splice model: `splice-util-featured-app-proxies` alone (14 KB, 8
  defs, among them the validity check and signatory and observer helpers)
  typechecks in 1 s, and `quint run --max-steps=5 --max-samples=50` finds no
  violation in 22 s. The same package with every other Splice DAR as
  `--with` (2.7 MB, 302 defs) did not typecheck within 600 s, and neither
  can the 151 MB splice-amulet model: CLAUDE.md records that multi-MB Splice
  models do not typecheck in the cloud sandbox, with or without defs.

#### Where stage 1 falls back

Call sites in one `--any-value` run of `splice-amulet` (every other DAR as
`--with`, limits ×5), by the reason `try_pure_def` kept inlining. One call
site is counted each time it is evaluated, so these are evaluation counts,
not distinct calls.

| Reason | Call sites | What would lift it |
|---|---|---|
| A daml-stdlib callee (by design) | 238,957 | stdlib keeps today's summaries |
| A definition that already failed (memo) | 49,889 | follows the rows below |
| An argument is a function (a type-class dictionary, a lambda) | 16,679 + 654 bodies | specialising on function arguments |
| An argument is an interface value | 6,792 | the same, for interface dictionaries |
| An abort inside an argument's `if` | 3,363 + 9 bodies | an `ok` flag in the def's result |
| An argument or body is an `Update` | 1,632 + 175 bodies | updates as state functions |
| Text the model cannot write (`NUMERIC_TO_TEXT`, `EXPLODE_TEXT`, symbolic concatenation, `IMPLODE_TEXT`, `SHA256_TEXT`, text of an Int) | 2,147 | unchanged (#98, #52) |
| A recursive `AnyValue` | 227 | unchanged (#24) |
| An argument over 4,000 characters | 218 | sharing |
| Recursion | 0 in this run | |

So stage 1 reaches only the first-order part. The largest remaining causes
are function arguments (dictionaries) and updates, which are the two things
specialisation and state passing are for.

### Stage 2: an action as one tree (estimated)

Today an action with several paths is `any { path 1, path 2, … }`, and each
path repeats every step it shares with the others. Writing the action as a
tree (`val`s and guards up to a fork written once, then
`if (c) { … } else { … }`) writes each shared step once. Quint accepts `if`
over actions and `val`s inside nested blocks.

Counting each distinct step prefix once (a `PROF96` count in the `emit`
closure of the prototype), the transfer's 21 paths fall from 88 MB to
**4.2 MB**. `TransferCommand_Send` falls from 17 MB to 0.86 MB, and
`TransferPreapproval_Send` from 17 MB to 0.84 MB. This is a count over the
paths that stage 1 produced, not a built emitter.

### Stage 3: one expression per shared value (estimated)

On the 4.2 MB tree, #96's textual sharing pass (each repeated closed
sub-expression of 80 characters or more named once) gives **1.2 MB**. The
largest single expression left is 0.85 MB, a merged fork's value (#46/#87):
the summary of the input loop, written as nested `if`s over the length of
the inputs list.

## What stays hard

- **The merged fork's value.** The 0.85 MB expression comes from merging the
  loop's forks into one value. Writing the loop as `foldl` over a
  specialised step `pure def` (a state function, as in György's
  `monad.qnt`) would replace it, but only if the step's update effects (a
  fetch, an archive, a create) become state passing. That is the real
  "updates as state functions" stage, and it is not prototyped.
- **Nondeterminism inside a def.** A `pure def` cannot choose. Today's
  `--any-value` booleans are declared at the top of the action, so a body
  that needs one keeps inlining (stage 1 already does this).
- **Recursion.** Quint has none. A recursive Daml function keeps today's
  bounded unrolling; stage 1 inlines any call that is already being
  translated.
- **Static decisions lost.** Stage 1 turns some known values into calls, so
  a few choices gain a path. A def call could keep the value when the
  arguments are all known; the build should measure that.
- **The nested-bind bug** does not arise: specialised defs are not generic.

## What a stage 1 build must fix

The review of the prototype found these, none of which the prototype
handles:

- **Per-action state.** The memo lives for the whole run, but `bounded` and
  the approximation reasons are per action. A def whose body hit the list
  bound or was approximated marks only the first action that made it. The
  build records those flags with each def and replays them at every call, and
  clears the memo whenever `globals` is cleared (`--any-value` per action,
  the retry without sorting).
- **Keys and names.** The memo key uses the call site's type arguments as
  printed, which are relative to their package, and def names reuse a number
  when a nested def is written first (`pd0_scvalidProxy1`, `pd0_validProxy`
  and `pd0_censure` in the proxies model). Keys use absolute type names, and
  each def gets its own number.
- **Arguments evaluated twice.** On a fallback, inlining evaluates the
  arguments again, which costs budget (a likely cause of
  `AllocationRequest_Withdraw`'s loss). Evaluating arguments first is
  Daml-LF's own order, since application is strict, so the build keeps the
  evaluated arguments for the fallback.
- **The `<=` check** above, by type (#95).
- **The default and `--any-value` models** of a fully translated DAR now
  differ (a failing test); explained before anything merges.
- **Authorization.** Signatory, observer and controller expressions become
  def calls (`pd3_csignatory(…)`), and the guards are built from those calls
  as before. A test pins that the authorization guards' verdicts do not
  change.

## Proposal

Build in stages, each its own pull request, each measured on Splice:

1. **Stage 1** as prototyped, with the tests above updated and a fixture
   test pinning that a def call and inlining give the same Quint verdicts.
   Expected: +2 by default, +6 with `--any-value` (prototype numbers).
2. **Stage 2**, the tree emitter. Expected: the transfer's Send choices fit
   today's limits with room; the transfer itself still needs stage 3.
3. **Stage 3**, a design of its own after stages 1 and 2 have merged: either
   sharing (#96's design) or loops as folds over state-passing steps,
   chosen on the numbers stages 1 and 2 leave.

#100 (cheaper merged forks, no exponential lifting) and #95 are prerequisites
for the measured numbers above, which had #96's rows on.

## Daml and limits

A `pure def` evaluated once with symbolic parameters has the value of the
inlined expression: Daml-LF is pure outside `Update`, so a function's result
depends only on its arguments (Speedy evaluates a definition's body on the
arguments it is given, `SExpr.scala` in `digital-asset/canton`,
`community/daml-lf/interpreter`, read 2026-12-18). The departures are the
ones above: a body is written only when Quint can write all of it, and a def
call can hide a value that inlining would have decided.
