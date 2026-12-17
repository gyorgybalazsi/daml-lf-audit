# #70 Sorting and deduplicating lists of unknown length

Issue: [#70](https://github.com/gyorgybalazsi/daml-lf-audit/issues/70).

## Problem

`lfaudit quint` drops a choice that sorts or deduplicates a list whose length
the evaluator does not know. These are the eleven `DA.List` functions in
`is_sorting`. The usual case is a symbolic list, such as a contract field
(`a_providers`) or a list built by a loop over one. Only a list of known
length runs Daml's own definition (`V::Sorting`), because unrolling a merge
sort over a symbolic list exhausts any budget.

On Splice (default mode, 2026-12-17, `main` at 1901cf4) this is the largest
drop reason. It drops 53 of the 369 business choices, counted once per
`Template.Choice` across packages, while 212 translate today. A traced run
shows which calls cause it. Every one of the 53 reaches the drop through
`dedupSort`, `unique` or `sort`, called with the type's `Ord` dictionary:

| Calls in the 53 choices | Choices |
|---|---|
| `dedupSort` on a symbolic list | 39 |
| `dedupSort` on a list too large to write out | 13 |
| `unique` on a conditional list (`if … then [] else …`) | 7 |
| `unique` on a symbolic list | 4 |
| `dedupSort` on a conditional list | 4 |
| `sort` on a symbolic list | 3 |

(A choice can appear in two rows, so the rows sum to more than 53.) The
element types are mostly parties (`providers`, `expiryObservers`,
`opsParties`). The others are `RelTime` and tuples of a party and a variant
(`transferLegSides`).

## Idea

Instead of running Daml's merge sort in the evaluator, write a Quint
expression that sorts. Quint then sorts the concrete values of each state
while it checks the model, so the length never has to be known when the
model is generated. The comparator becomes a Quint lambda: the evaluator runs
the Daml comparator itself on two fresh symbolic values, which works for any
`Ord` instance, derived or hand-written.

A prototype on `splice-amulet`, `splice-wallet` and
`splice-amulet-name-service` turned every comparator in those calls into a
Quint expression. Parties and texts need one more step, described next.

### Ordering text and parties

Quint cannot order strings. But in a generated model every string is either
a literal in the module or a member of `PARTIES`: Quint has no operation that
builds a new string, and text concatenation of symbolic text is dropped
today (#52). So the generator ranks every string literal in the finished
module, `PARTIES` included, in Daml's order. It emits the ranking as a map,
`pure val STR_RANK: str -> int`, only when a comparator uses it. A comparison
`a < b` on parties or text becomes `STR_RANK.get(a) < STR_RANK.get(b)`. A
string missing from the map stops the Quint run with an error instead of
giving a wrong order.

Daml's order:
- Text is compared by Unicode code points (`Utf8.Ordering`,
  `community/daml-lf/data/.../data/Utf8.scala` in `digital-asset/canton`,
  read 2026-12-17). Rust's `str` ordering compares UTF-8 bytes, which gives
  the same order.
- Party is compared with `String.compareTo`, which orders UTF-16 code units
  (`svalue/Ordering.scala`, `SParty` case, same repository and date). Party
  ids are ASCII, so this is the same order.

This applies only inside a sort comparator. An ordering builtin on parties or
text elsewhere stays dropped, as today (`OrdPrim`). Extending it everywhere
would be a separate issue.

### The Quint helpers

The comparator becomes `(a, b) => <cmp a b>`, giving Daml's `Ordering` as a
Quint value. Four generic helpers are written into the module only when it
uses them, each taking the list and the comparator:

- `daSortBy(xs, cmp)` is an insertion sort by `foldl`. Each element goes
  before the first element strictly greater than it, so equal elements keep
  their input order. Daml's merge sort (`sortBy`, via `foldBalanced1` and
  `mergeBy`, `DA/List.daml`) is stable too, so the two give the same list.
- `daDedupSortBy(xs, cmp)` does the same, but skips an element when one
  already kept compares `EQ` to it. Daml's `dedupSortBy` keeps the first
  element of each `EQ` group of the stable sort, and that is the earliest one
  in the input, which is the one this helper keeps.
- `daDedupBy(xs, cmp)` keeps each element unless an earlier kept element
  compares `EQ` to it, preserving input order. This matches Daml's `dedupBy`
  (index, `dedupSortBy`, re-sort by index).
- `daUniqueBy(xs, cmp)` is `daDedupBy(xs, cmp).length() == xs.length()`, as
  in Daml's `uniqueBy`.

The eleven functions map onto these:
- `sort`, `dedup`, `dedupSort` and `unique` use the dictionary's `compare`
  (the `m_compare` field of the `Ord` record, applied to `()` first, as
  Daml-LF passes class methods).
- The `By` forms take the comparator directly.
- The `On` forms compare `f a` with `f b`, which is what their definitions
  reduce to (`sortOn`, `dedupOn`, `uniqueOn` in `DA/List.daml`).

The list argument may be a symbolic list, a known prefix in front of one, or
a conditional list (`V::Ite`). Each becomes a Quint list expression through
`qv`, which already handles all three. A list that is too large to write out
stays dropped with that reason.

## Departures from Daml

1. **Unlawful comparators.** The match with Daml holds when the comparator is
   a total preorder: transitive, with `EQ` an equivalence. Derived and
   primitive `Ord` instances are. A hand-written comparator that is not
   could sort differently under insertion sort than under Daml's merge sort.
   This is named in the book's Limitations table, with effect "may hide or
   add violations", and it was not seen in Splice.
2. **Strings outside the ranking.** A later feature that lets a model create
   new strings, such as #52's approximation of joined text, has to add them
   to `STR_RANK`. Until then the Quint run stops on a missing key, so the
   failure is loud, not silent.
3. **Cost.** Insertion sort takes quadratic time in Quint. The model's lists
   are short (`--max-list`), so this is negligible.

## What stays dropped

- A list too large to write out (13 choices).
- A comparator the evaluator cannot translate, with that reason.
- Comparison of contract ids, which Daml-LF orders by an internal encoding
  the model does not have. The comparator stays untranslated, with the
  existing reason.

## Testing

- A new sample DAR (our own Daml, built on György's Mac): a template with a
  party-list field and choices that call `sort`, `dedupSort`, `dedup`,
  `unique`, `sortOn` and `dedupBy` on that field, a record list sorted with a
  derived `Ord`, and one with a hand-written comparator. Each translates.
- A Quint property per function that holds only under Daml's order. For
  example, the first element after `dedupSort` is the smallest party in Daml
  order, and `dedup` keeps the first occurrence. Each has a sabotage row that
  reddens it: reverse the rank order, insert before equal elements instead of
  after, and keep the last occurrence instead of the first.
- A unit test that `STR_RANK` orders strings by code point, with a
  non-ASCII pair whose UTF-16 order differs.
- The Splice measurement is re-run, and the PR reports the business-choice
  count before and after, and how many of the 53 still drop and why.

## Acceptance criteria (from the issue, made concrete)

1. Each of the eleven functions translates through the helpers above, on a
   symbolic, prefixed or conditional list, or stays dropped with its reason.
   The departures above are in the book's Limitations table.
2. The sample-DAR tests and sabotage rows above.
3. The Splice re-run, reported in the PR and in the book's coverage numbers.
