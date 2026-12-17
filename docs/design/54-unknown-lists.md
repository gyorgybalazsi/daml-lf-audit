# #54 Loops over lists of unknown length, and `--max-list`

Issue: [#54](https://github.com/gyorgybalazsi/daml-lf-audit/issues/54). The
scope was widened by György on 2026-12-17 to include the `--max-list` flag
([comment](https://github.com/gyorgybalazsi/daml-lf-audit/issues/54#issuecomment-7798488720)).

## Problem

`lfaudit quint` drops a choice whose update runs once per element of a list
that the evaluator cannot compute. Here, an unknown value is `V::Opaque`:
the result of a builtin, a hash, or a value read out of a recursive type such
as Splice's `AnyValue`. The typical code is
`mapA (\cid -> fetch cid) cids`, where `cids` was decoded from the choice
context. Daml-LF's `FOLDR` / `FOLDL` builtins (which `map`, `mapA`, `forA`
and `foldl` compile to) receive the unknown list. `Ev::builtin_raw` then
returns it unchanged, because every builtin with an unknown argument returns
that argument. `Gen::run` drops the choice, because an update that is
unknown cannot be modelled. The reason it reports is the reason the list was
unknown (`recursive data type AnyValue`), not the loop.

Without `--any-value` that drop is right: the model has no unknown values.
With it, a case on an unknown value already takes every alternative
(`any_alt`), but a loop over an unknown list has no such rule.

A loop over a *symbolic* list (a Quint expression, such as a choice argument)
is already handled: `Ev::fold` unrolls it for every length up to `MAX_LIST`
(4) and marks the action as bounded.

## Measurements (2026-12-16, after #50, `--any-value`, `--with` all Splice DARs)

- Every remaining `recursive data type AnyValue` drop (33 business and
  interface choices, counted once by name) comes from one loop:
  `extractAccountConfigMap` in `splice-test-token-v2`. It runs `mapA fetch`
  over the contract ids decoded from `AV_List`. This was checked by
  instrumenting `any_alt` and `Gen::run` across all 17 affected packages.
- A prototype of the rule below removes those drops on
  `splice-test-token-v2` (28 drops become 0 for `AnyValue`). The choices then
  stop at the evaluation budget, further on: 26 at the budget, 1 at the path
  limit. This holds with the unknown list bounded at 0, 1 or 2 elements, and
  with the budget raised 8×. So the code after the loop is expensive (#34),
  and **this issue is not expected to raise Splice's translated count by
  itself**. It makes the gap visible as what it is.

## Idea

With `--any-value`, a `FOLDR` or `FOLDL` whose list is unknown, for a reason
that is not a limit, folds over lists of 0, 1, …, N unknown elements. A fresh
nondeterministic boolean (`anyb`, declared at the top of the action, as
`any_alt` does) picks which one runs. Each element is the unknown value
itself. Where an element is used as a contract id, a party or an amount,
`to_q_or_any` makes it a nondeterministic value of its type, as for any other
unknown value.

The rule mirrors `any_alt`: it applies only when some result is an update. A
plain value folded over an unknown list stays unknown and is approximated
where it is used. A choice between plain values needs no nondeterministic
branch, and adding one would only multiply paths.

The action is listed as approximated (with the list's reason) and as bounded
(lists longer than N are left out). Without `--any-value` nothing changes:
the choice is dropped as today.

### Where

- `Ev::builtin_raw`, before the generic "an unknown argument makes the
  result unknown" check: `Foldl` / `Foldr` with an unknown, non-limit third
  argument and `self.any_value` go to a new `Ev::fold_unknown(left, f, z, r)`.
  An unknown or failing function argument keeps today's behaviour.
- `Ev::fold_unknown` builds the N + 1 lists, folds each with the existing
  `Ev::fold`, and chains the results with fresh `anyb`s, longest last.

### Soundness

- **Over-approximation within the bound.** Every list of length at most N
  that the ledger could hold is covered. Each element is an independent
  unknown value, so the model may also do things the ledger cannot, such as
  fetching the same contract twice from a list without duplicates. That is
  the usual `--any-value` trade-off: false alarms are possible, misses within
  the bound are not.
- **Under-approximation beyond the bound.** A list longer than N is left
  out, so a violation that needs N + 1 or more elements is missed. The action
  is marked bounded in the model header and in `--report`, as unrolled
  symbolic lists already are.
- **Daml.** `FOLDL` and `FOLDR` are defined in `digital-asset/canton`,
  `community/daml-lf/spec/daml-lf-2.rst` (to be cited with the date it is read
  in the build). The rule relies only on their meaning for a list of a given
  length, which `Ev::fold` already implements.

## `--max-list N`

Following György's idea, the list bound becomes an input of the audit. The
auditor asks the model's authors how long a list can be ("at most 10
accounts per call") and runs the audit with that bound. The report then
states it as an assumption the authors confirmed.

Today the translator has three hidden list bounds:

| Bound | Today | Code |
|---|---|---|
| Unrolling a loop over a symbolic list | 4 (`MAX_LIST`) | `Ev::fold`, `depth_bounded`, `case_sym` |
| A nondeterministic list value: a list argument, or an unknown list with `--any-value` | 2 | `leaf_expr`, `Gen::any_value_of` |
| A loop over an unknown list (new, above) | 2 | `Ev::fold_unknown` |

`--max-list N` sets all three to N. Without the flag, each keeps its value
from the table, so existing models, golden files and Splice numbers do not
change. The value is passed through `QuintOptions` to `Ev` and `Gen` (the
constant `MAX_LIST` becomes a field). The model header's "Bounded" line and
`--report` (a new `"max_list"` key, `null` when the flag is not given) state
the bound used.

Cost: each loop becomes N + 1 alternatives, so k loops in one choice make
(N + 1)^k paths, against the 64-path limit. A nondeterministic list argument
of length up to N adds N nondets per element type. The flag does not change
`MAX_PATHS`: a choice that does not fit is dropped with `more than 64 paths`,
and the auditor sees which choices need a smaller N.

Choosing N (for the book): small scopes find most bugs, because the
interesting cases are 0, 1 and 2 elements (duplicates and order need two).
N matters when the code compares a length or a sum to a constant ("at most
10 beneficiaries", a batch that splits at 100). Those choices need an N above
the constant.

## Out of scope

- Recursion written as a `case` on the unknown list (not through
  `FOLDR`/`FOLDL`). `any_alt` already takes both `Nil` and `Cons`, up to its
  depth limit of 32.
- Maps of unknown size (at most 1 entry today); a separate flag if needed.
- The evaluation budget that the Splice choices reach next (#34).
- Leaving the token-standard examples out of the measurement (#55).

## Tests for the build (`Closes #54`)

Our own Daml fixture `daml/unknown-lists` (built on György's Mac), with a
recursive variant like Splice's (`data Val = VCid (ContractId Item) | VList [Val]`)
in a choice argument:
- `Sweep`: decodes the ids from a `VList` and archives each one
  (`mapA_ archive`).
- `Count`: folds the same list to a plain value (its length) that only
  reaches a created contract's field, so it stays unknown and adds no path.

Tests:
1. Default mode: `Sweep` is dropped, with today's reason.
2. `--any-value`: `Sweep` is translated, approximated and bounded, with
   N + 1 = 3 alternatives. `Count` is approximated without extra paths.
3. Quint witnesses on `Sweep` with `--any-value`: archiving 0, 1 and 2 items
   in one step is reachable; 3 is not with the default bound, and is
   reachable with `--max-list 3`.
4. `--max-list`: unset, every existing golden file is unchanged and the
   report's `max_list` is `null`. With `--max-list 3`: the symbolic unroll
   reaches 3, a list argument takes 0 to 3 elements (checked on an existing
   fixture), and the report states 3.
5. Sabotage rows: drop the "some result is an update" check (`Count` gains
   paths); bound off by one (`>` → `>=` on N); forget `bounded`; forget the
   approximation reason.

## Expected book change

- `quint/any-value.md`: loops over unknown lists.
- `quint/limits.md` and `reference/command-line.md`: `--max-list`, with the
  guidance on choosing N.
- `quint/coverage.md`: the AnyValue row moves to the budget row (expected,
  to be re-measured).
