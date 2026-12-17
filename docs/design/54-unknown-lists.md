# #54 Loops over lists of unknown length, and `--max-list`

Issue: [#54](https://github.com/gyorgybalazsi/daml-lf-audit/issues/54). The
scope was widened by György on 2026-12-17 to include the `--max-list` flag
([comment](https://github.com/gyorgybalazsi/daml-lf-audit/issues/54#issuecomment-7798488720)).

## Problem

`lfaudit quint` drops a choice whose update runs once per element of a list
that the evaluator cannot compute. An unknown value is a `V::Opaque`: the
result of a hash, of text processing, or a value read out of a recursive type
such as Splice's `AnyValue`. The typical code is
`mapA (\cid -> fetch cid) cids`, where `cids` was decoded from the choice
context. `map`, `mapA`, `forA` and `foldl` compile to Daml-LF's `FOLDR` and
`FOLDL` builtins, so those builtins receive the unknown list. Two paths then
pass it on unchanged:
- `Ev::builtin_raw` returns the first unknown (or failing) argument of any
  builtin;
- `Ev::fold` returns an unknown tail behind a known prefix (`own :: cids`).

`Gen::run` then drops the choice, because an unknown update cannot be
modelled. It reports the reason the list was unknown
(`recursive data type AnyValue`), not the loop.

Without `--any-value`, dropping is right: the model has no unknown values.
But the reason should name the loop. With `--any-value`, a `case` on an
unknown value already takes every alternative (`any_alt`), but a loop over an
unknown list has no such rule.

A loop over a *symbolic* list (a Quint expression, such as a choice argument)
is already handled. `Ev::fold` unrolls it for every length up to `MAX_LIST`
(4) and marks the action as bounded. A pure fold over one becomes Quint's
`foldl`.

## Measurements (2026-12-16, after #50, `--any-value`, `--with` all Splice DARs)

- Every remaining `recursive data type AnyValue` drop comes from one loop:
  `extractAccountConfigMap` in `splice-test-token-v2`, which runs `mapA fetch`
  over the contract ids decoded from `AV_List`. That is 33 business and
  interface choices, counted once by name. I checked this by instrumenting
  `any_alt` and `Gen::run` across all 17 affected packages.
- A prototype of the rule below, run on `splice-test-token-v2` alone, takes
  the package's 28 `AnyValue` drops (some of the 33, plus copies of the same
  interface choices) down to 1. Of the 27 that get past the loop, 26 then
  exhaust the evaluation budget and 1 exceeds 64 paths. This holds with the
  unknown list bounded at 0, 1 or 2 elements, and with the budget raised 8×.
  So the code after the loop is expensive (#34), and **this issue is not
  expected to raise Splice's translated count by itself**. It shows the next
  gap for what it is.

## The rule

### Where

The rule lives in `Ev::fold`, at the point where the list's tail is unknown,
after any known prefix (beside the symbolic-tail case). `Ev::builtin_raw`
sends `Foldl` and `Foldr` to `Ev::fold` before its generic "an unknown
argument makes the result unknown" check whenever the list argument is
unknown. An unknown or failing function argument, or an unknown initial
accumulator, keeps today's behaviour: the result is that value.

### When it applies

The rule folds the known prefix plus 0, 1, …, N unknown elements, where each
element is the list's unknown value. It applies when any of those results
*decides an update*: a `V::Upd`, a function (`V::Clo` or `V::Prim`), or an
`Ite` with one of these inside it, searched recursively. The function case
covers monadic folds written in continuation-passing style, such as
`foldlA` / `foldrA`, whose result is a function called later. Otherwise the
result is a plain value. A plain value stays unknown and is approximated
where it is used, as today, so it adds no path.

### What it gives

| Mode | Result | Report |
|---|---|---|
| default | The choice is dropped | `update over a list of unknown length (<reason the list is unknown>)` |
| `--any-value` | The N + 1 results chained with fresh `anyb`s (nondeterministic booleans declared at the top of the action, as in `any_alt`), longest last | approximated, with the same reason; bounded |

The new reason is not a limit (`is_limit` is unchanged): with `--any-value`
it is approximated, not reported as a limit. A loop the rule cannot handle
with `--any-value` keeps the loop-naming reason when it is dropped:
- an unknown accumulator;
- results that are neither updates nor plain values;
- a nesting deeper than `any_alt`'s limit.

Golden files: a fixture whose model drops such a loop today changes its "Not
translated" line. The build lists every golden file that changes and why.

### Soundness

- **Over-approximation within the bound.** Every list of length at most N
  that the ledger could hold is covered. Each *use* of an element becomes a
  fresh nondeterministic value of its type (through `to_q_or_any`), so even
  two uses of the same element are decorrelated. For example,
  `fetch cid >>= \_ -> archive cid` may archive a different id than it
  fetched. Two loops over the same list also choose their lengths
  independently. Both can only add behaviour, which is the usual
  `--any-value` trade-off: false alarms are possible, misses within the bound
  are not.
- **Under-approximation beyond the bound.** A list longer than N is left
  out, so a violation that needs N + 1 elements is missed. The action is
  marked bounded in the model header and in `--report`, as unrolled symbolic
  lists already are.
- **Order.** `FOLDL` and `FOLDR` visit elements in different orders. The rule
  reuses `Ev::fold`, which already handles both. Their meaning comes from
  `digital-asset/canton`, `community/daml-lf/spec/daml-lf-2.rst`, which the
  build cites with the date it was read.

## `--max-list N`

Following György's idea, the list bound becomes an input of the audit. The
auditor asks the model's authors how long a list can be ("at most 10 accounts
per call"), runs the audit with that bound, and the report states it as an
assumption the authors confirmed.

The translator's list bounds today:

| Bound | Today | Code |
|---|---|---|
| Unrolling a loop over a symbolic list | 4 | `MAX_LIST`: `Ev::fold`, `depth_bounded`, `case_sym` |
| A list choice argument, picked element by element | 2 | `leaf_expr` (`Set(0, 1, 2)`) |
| A nondeterministic list value with `--any-value` | 2 | `Gen::any_value_of` |
| A list's domain, where a whole list is picked from a set (a list inside a record, variant or optional) | 2 | `domain_raw` (`tuples(d, d)`), and `card`'s size estimate |
| A loop over an unknown list (new) | 2 | `Ev::fold` |
| The header's "Bounded" text | "longer than 2" | hard-coded in the header |

The limits of 100 (list literals, party lists, sorting) are not list bounds of
this kind. They are limits of the translation: a choice that exceeds one is
dropped, not cut.

`--max-list N` sets every bound in the table to N. Without the flag, each
keeps today's value, so existing models and golden files do not change,
except for a dropped loop's reason (above). N may be 0 to 16. Every bound
then reads its value from the options passed to `Ev` and `Gen`, instead of
from a constant. The model header always states the bounds used. `--report`
gains `"list_bounds": {"symbolic": 4, "values": 2, "unknown_loops": 2}`, with
N in all three when the flag is given.

Not in this issue: a list choice argument that is never folded is cut at 2
(or N) without being marked bounded, because only a loop over it sets the
mark today. That gap predates this issue and is filed separately; this issue
only makes the cut follow N.

Cost:
- Each loop over an unknown list becomes N + 1 alternatives, so k loops in
  one choice make (N + 1)^k paths, against the 64-path limit. A choice that
  does not fit is dropped with `more than 64 paths`, and the auditor sees
  which choices need a smaller N.
- A list domain grows with |d|^N.

Stage 2 removes the path cost of loops.

Choosing N (for the book): small scopes find most bugs, because the
interesting cases are 0, 1 and 2 elements (duplicates and order need two).
N matters when the code compares a length or a sum to a constant ("at most 10
beneficiaries", a batch that splits at 100). Those choices need an N above
that constant.

## Stage 2 (proposed as a separate issue): loops as Quint folds

György asked (2026-12-17) whether Quint's `fold` removes the bound. For an
unknown list it cannot: Quint picks values from finite sets, so the model
must generate the list (a length from `0..N`, then each element), and that
needs a bound. But a fold can replace the unrolling. Its accumulator would
carry the contract maps the step changes, `nextCid` and an `ok` flag, as the
`ok` and `j` values of #46 do for one fork, and the whole loop would become
one path. `--max-list` would then enlarge the list's domain instead of
multiplying paths, so a large N becomes affordable.

What it takes:
- each step's effects as a pure function of the maps;
- a failed check that stops later reads without crashing Quint, which builds
  values eagerly (the problem #46 met with tuples);
- no `nondet` inside a step, because Quint picks values only at the top of an
  action. An element's unknown parts would be picked along with the list.

## Out of scope

- Recursion written as a `case` on the unknown list, not through
  `FOLDR`/`FOLDL`. `any_alt` already takes both `Nil` and `Cons`, up to its
  depth limit of 32.
- Maps of unknown size (at most 1 entry today).
- The evaluation budget that the Splice choices reach next (#34).
- Leaving the token-standard examples out of the measurement (#55).

## Tests for the build (`Closes #54`)

The fixture is our own Daml, `daml/unknown-lists`, built on György's Mac. Its
choice argument holds a recursive variant like Splice's:
`data Val = VCid (ContractId Item) | VList [Val]`. The choices:
- `Sweep` decodes the ids from a `VList` and archives each (`mapA_ archive`).
- `SweepAfter` does the same over `own :: ids`: a known prefix, then an
  unknown tail.
- `SweepA` does the same with `foldlA` (a fold in continuation-passing style).
- `Count` folds the list to a plain value (its length), which only reaches a
  created contract's field.

Tests:
1. **Default mode.** `Sweep`, `SweepAfter` and `SweepA` are dropped with
   `update over a list of unknown length (recursive data type Val)`.
2. **`--any-value`.** The three are approximated and bounded, and each
   declares N `anyb`s for its loop (counted in the model text, which path
   merging cannot change). `Count` is approximated but not bounded. Its field
   is an `any…` nondet, not an `if (anyb…)` expression.
3. **Quint witnesses on `Sweep` with `--any-value`.** Archiving 0, 1 and 2
   items in one step is reachable. 3 is not reachable with the default
   bound, and is reachable with `--max-list 3`.
4. **`--max-list`.**
   - Unset: every golden file is unchanged, apart from the listed reason
     changes, and the report's `list_bounds` gives 4/2/2.
   - `--max-list 3`: the symbolic unroll reaches 3, a `[Bool]` choice
     argument takes 0 to 3 elements, a list inside a record has a domain of
     lists up to 3 long, the header says 3, and the report gives 3/3/3.
   - `--max-list 0`: `Sweep` has a single path, with no `anyb`.
   - 17 is rejected.
5. **Sabotage rows, each run:**
   - only `V::Upd` counts as an update, so `SweepA` reddens;
   - the hook is moved back to `builtin_raw` only, so `SweepAfter` reddens;
   - `0..N` instead of `0..=N`, so the 2-item witness reddens;
   - `bounded` is not set;
   - the reason is not recorded;
   - the "decides an update" check is removed, so `Count` becomes bounded and
     its field becomes an `if`.

## Expected book change

- `quint/any-value.md`: loops over unknown lists.
- `quint/limits.md` and `reference/command-line.md`: `--max-list`, with the
  guidance on choosing N.
- `quint/coverage.md`: the AnyValue row moves to the budget row (expected,
  then re-measured).
