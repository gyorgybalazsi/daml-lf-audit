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
a literal in the module or a member of `PARTIES`. Quint has no operation that
builds a new string. Concatenating or showing a symbolic value is dropped
today (#52), and a value of a recursive type is the literal `"<n>"`. So the generator ranks every string literal in the finished
module, `PARTIES` included, in Daml's order. It emits the ranking as a map,
`pure val STR_RANK: str -> int`, only when a comparator uses it. A comparison
`a < b` on parties or text becomes `STR_RANK.get(a) < STR_RANK.get(b)`. A
string missing from the map stops the Quint run with an error instead of
giving a wrong order.

Daml's order:
- Text is compared by Unicode code points (`Utf8.Ordering`,
  `community/daml-lf/data/src/main/scala/com/digitalasset/daml/lf/data/Utf8.scala`
  in `digital-asset/canton`, read 2026-12-17). Rust's `str` ordering compares UTF-8 bytes, which gives
  the same order.
- Party is compared with `String.compareTo`, which orders UTF-16 code units
  (`community/daml-lf/interpreter/src/main/scala/com/digitalasset/daml/lf/speedy/svalue/Ordering.scala`,
  `SParty` case, same repository and date). Party ids are ASCII, so this is
  the same order.

This applies only inside a sort comparator. An ordering builtin on parties or
text elsewhere stays dropped, as today (`OrdPrim`). Extending it everywhere
would be a separate issue.

### Which lists take the new path

Today a list of known length runs Daml's own definition. A list like
`[c.p1, c.p2]` has a known length but symbolic elements, so Daml's merge sort
reaches `LESS_EQ @Party` on symbolic values and drops. From now on only a
fully concrete list (every element a concrete value) runs Daml's definition.
Every other list goes to the helpers below: a symbolic list, a known prefix in
front of one (`p :: field`), a conditional list (`V::Ite`), and a known-length
list with symbolic elements. `qv` already turns each of these into a Quint list
expression. A list that is itself too large to write out (13 of the 53
Splice choices, where the list arrives as `expression too large`) stays
dropped with that reason.

### The Quint helpers: Daml's own algorithms

The comparator becomes a Quint lambda `(a, b) => <cmp a b>`, which gives
Daml's `Ordering`. The constructor names are the generated names of
`GHC.Types:Ordering`'s constructors (`Types::ctor`), not bare `LT`/`EQ`/`GT`.

The helpers port the algorithms in `DA/List.daml` (`digital-asset/daml`,
`sdk/compiler/damlc/daml-stdlib-src/DA/List.daml`, read 2026-12-17), not
just their results. The output then matches Daml for every comparator,
including one that is not a total preorder (a "rock-paper-scissors"
comparator, say). An insertion sort matches only lawful comparators, and for
the dedup functions it differs from Daml on some two-element lists already
(found in review).

- `daMergeBy(cmp, xs, ys)` is Daml's `mergeBy`: a `foldl` over
  `range(0, |xs| + |ys|)` that takes from `ys` only when
  `cmp(x, y) == GT`.
- `daCombinePairs(cmp, xss)` is Daml's `combinePairs`: merge neighbouring
  pairs, keeping a trailing odd list.
- `daSortBy(xs, cmp)` is Daml's `sortBy`: `[]` for `[]`; otherwise singleton
  lists, then `combinePairs` rounds until one list is left
  (`foldBalanced1`). `|xs|` rounds always suffice, so the round loop is a
  `foldl` over `range(0, |xs|)` that stops changing once one list is left.
- `daGroupHeads(xs, cmp)` is `map head . groupBy eq` with
  `eq x y = cmp x y == EQ`. Daml's `groupBy` compares each element with the
  first element of the current group (`span (eq x) xs`), and so does this
  helper.
- `daDedupSortBy(xs, cmp)` is `daGroupHeads(daSortBy(xs, cmp), cmp)`, as in
  Daml.
- `daDedupBy(xs, cmp)` follows Daml's `dedupBy`: pair each element with its
  index, `daDedupSortBy` on the elements, sort the result by index, then drop
  the index.
- `daUniqueBy(xs, cmp)` is `daDedupBy(xs, cmp).length() == xs.length()`, as
  in Daml's `uniqueBy`.

A reviewer's prototype of `mergeBy`, `combinePairs` and `sortBy` in Quint
passes `quint test`. It gives Daml's result on a rock-paper-scissors
comparator, where an insertion sort does not.

The eleven functions map onto these helpers:
- `sort`, `dedup`, `dedupSort` and `unique` use the dictionary's `compare`.
  `Ord a` is a struct synonym in `daml-prim`, and its `m_compare` field is
  applied to `()` first, as Daml-LF passes class methods.
- The `By` forms take the comparator directly.
- The `On` forms (`sortOn`, `dedupOn`, `uniqueOn`: dictionary, key function,
  list) compare `f a` with `f b`. That is what their definitions reduce to
  for a pure `f`: a stable sort keyed by `f`, `dedupBy` on the keys, and
  `unique . map f`.

`V::Sorting` gains the function's name, so that the helper can be chosen.

### Implementation notes from the review

- `OrdPrim` records whether its type argument is Party or Text when the
  `S::TyApp` node creates it, because `apply` no longer has the type. A
  contract-id type stays untranslated (see below).
- The string ranking uses the strings themselves, not their quoted form:
  `quote` escapes `"` and `\`, and a backslash sorts after `#`. The
  generator records each string where it calls `quote`, plus `PARTIES`, and
  does not scan the module text.
- Thunks are memoized, so a `STR_RANK` comparison built inside a comparator
  can be reused elsewhere. `STR_RANK` is therefore emitted whenever the
  finished module mentions it.
- `--parties` names must be ASCII, as Daml party ids are. Party compares by
  UTF-16 units and Text by code points, which agree on ASCII. A non-ASCII
  name is rejected with an error.

## Departures from Daml

1. **Strings outside the ranking.** A later feature that lets a model create
   new strings, such as #52's approximation of joined text, has to add them
   to `STR_RANK`. Until then, Quint's simulator stops on a missing key
   (`QNT507`), so the failure is loud. Apalache returns an unspecified value
   for `get` outside a map's keys, so under Apalache it would be silent. The
   book's Limitations table says this.
2. **Cost.** The merge sort runs in Quint at every step that sorts. The
   model's lists are short (`--max-list`), so this is small, and the PR
   measures it.

## What stays dropped

- A list too large to write out (13 of the 53 Splice choices).
- A comparator or key function the evaluator cannot translate, with that
  reason. This includes one that may throw: `qv` reports "a conditional
  exception inside an expression".
- A comparison of list-valued elements past the unrolling bound: the cut
  becomes a failure, and the comparator stays untranslated.
- Comparison of contract ids, which Daml-LF orders by an internal encoding
  that the model does not have.

With `--any-value`, an untranslatable comparator does not drop the choice.
The sorted result becomes any list of its type, unrelated to the input, as
for any other unknown value. The book says so.

## Testing

A new sample DAR, our own Daml built on György's Mac, with:
- a template with a party-list field, and choices that call each of the
  eleven functions on it;
- a list sorted by a Text key (`sortOn` on a Text field, through
  `OrdPrim @Text`);
- a record list with a derived `Ord`, and one with a key that ties distinct
  elements (`sortOn`, `dedupOn`, `dedupBy`), so that stability and "which
  element is kept" are visible;
- a hand-written comparator that is not a total preorder;
- the three list shapes: the field itself, `p :: field`, and
  `if c then [] else field`, plus a known-length list with symbolic elements;
- a contract-id comparator, which must stay dropped with its reason.

Each translated choice gets a Quint property that holds only under Daml's
semantics. Properties that need three elements (keep-first versus keep-last
of `[a, b, a]`) run with `--max-list 3`, because the default list domain
holds two. Sabotage rows, each run:
- reverse the `STR_RANK` order;
- take from the left on `GT` in `daMergeBy` (breaks stability on tied keys);
- keep the last element of a group in `daGroupHeads`;
- an insertion sort in place of `daSortBy` (must redden the
  rock-paper-scissors property);
- drop the index re-sort in `daDedupBy`.

There will also be:
- a unit test that the ranking orders by code point, with a non-ASCII pair
  whose UTF-16 order differs, and a `"`/`\` pair that shows escaping does
  not affect the order;
- a differential test: on concrete lists, Daml's definition (the existing
  path) and the helpers give the same result.

The Splice measurement is re-run. The PR reports the business-choice count
before and after, and how many of the 53 still drop and why.

## Acceptance criteria (from the issue, made concrete)

1. Each of the eleven functions translates through the helpers above, on a
   symbolic, prefixed, conditional or known-length non-concrete list, or
   stays dropped with its reason. The departures above, and the
   `--any-value` behaviour, are in the book's Limitations table.
2. The sample-DAR tests, unit tests and sabotage rows above, one test per
   function.
3. The Splice re-run, reported in the PR and in the book's coverage numbers.
