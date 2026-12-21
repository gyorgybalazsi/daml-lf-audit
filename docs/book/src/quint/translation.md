# From the DAR to a Quint model

`lfaudit check` says what a choice *may* do. `lfaudit quint` turns the compiled
choices into a [Quint](https://quint-lang.org) state machine. A model checker
can then search for a sequence of transactions that breaks a property you
write.

```
lfaudit quint samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar -o samples/quint/dar_audit_sample.qnt
```

## How it works

Choice bodies are not translated statement by statement,
because damlc 3.x lifts them into `$$sc_…` helpers and type-class dictionaries
([What compilation does to your code](../daml-lf/inspect.md#what-compilation-does-to-your-code)). Instead, a small **symbolic evaluator** runs the Daml-LF:

* The contract and the choice argument are Quint expressions
  (`SloppyIou_acs.get(self)`, `a_other`).
* Every call is followed into the lifted helpers and into `daml-stdlib`,
  which damlc compiles into the DAR. That covers `assertMsg` and its
  dictionaries, `fromSomeNote`, `debug`, `archive`, `+` on `Numeric` and the
  rest.
* What comes out is one or more *paths* per choice. Each path is a list of
  guards plus the final contract maps:
  * the controllers authorized,
  * `ensure` holding,
  * each `assert` holding,
  * every fetched or exercised contract being active,
  * every created contract's signatories being among the authorizers.
* A path that ends in an exception is dropped, because the ledger would
  reject the transaction.
* Some calls of functions outside the Daml standard library become calls of Quint
  `pure def`s instead of being followed at each use (see
  [Functions as pure defs](#functions-as-pure-defs)).

The generated module has:

* one record type and one `int -> T` contract map per template,
* a `create_T` action per template,
* one action per choice, with `self`, the submitting `actor` and every
  argument field chosen nondeterministically,
* in an action with several paths, the steps that paths start with in
  common (guards, `val`s, `nondet`s) written once, followed by `any` over
  what each path does next
  ([#105](https://github.com/gyorgybalazsi/daml-lf-audit/issues/105)).
  `all { g, any { A, B } }` allows the same transitions as
  `any { all { g, A }, all { g, B } }`, so the tree changes the model's
  size, not its meaning. Two steps are shared only when their text is the
  same after the same steps,
* `prev_…` copies of the maps and `lastActor` / `lastAction`, so a state
  invariant can talk about a single transaction.

## Types

Payloads and choice arguments can use any serializable Daml type
except interfaces:

| Daml | Quint |
|---|---|
| `Party`, `Text` | `str` |
| `Int` | `int` |
| `Numeric n` (`Decimal` is `Numeric 10`) | `int` in fixed point: `n` stands for `n / SCALE`, `SCALE` = 10^10. `*`, `/` and rounding round half to even, like Daml. Nondeterministic values range over `NUMS`: every `--amounts` value, which may have decimals. A type or literal with more than 10 decimals is not translated |
| `Time`, `Date` | `int`; `getTime` is a nondeterministic `now` from `TIMES` |
| records (also nested, generic, tuples) | Quint records |
| `Optional a` | `Set[a]` with at most one element |
| `[a]`, `Map k v`, `TextMap v` | `List[a]`, `k -> v` |
| variants, enums | Quint sum types, declared at the top of the module |
| recursive variants (such as `AnyValue`) | unfolded one level: a Quint sum type whose constructors keep their payloads, except that a position holding the type itself (the elements of `AnyValue`'s `AV_List`, the values of its `AV_Map`) is an opaque `str`. A `case` on the value translates; a binder on such a payload is an unknown value (the choice is dropped by default, approximated with `--any-value`), and so is a payload holding a contract id that no loaded template can have (`AnyValue`'s `AV_ContractId`, whose `AnyContract` nothing implements). Other payloads range over the model's domains, as choice arguments do: a text is one of `PARTIES`, so a comparison such as `t == "x"` takes one branch. Building a value whose payload holds the opaque `str`, and `EQUAL`, `EQUAL_LIST` or a `GenMap` insert, lookup or delete at a type that can hold it (so `==` on lists and maps of the type too), are not translated: two values Daml tells apart can be one Quint value. With mutually recursive variants, which one keeps the other's payloads depends on which is translated first. Other recursive types are an opaque `str` |

Pattern matches on symbolic values become `if` chains over Quint operators
(`size()`, `length()`, `match`), and `foldl`/`foldr` on a symbolic list become
Quint `foldl`. Nondeterministic arguments are drawn from small domains: lists
of up to 2 elements and maps of up to 1 entry.

Sorting and deduplicating (`DA.List.sort`, `dedupSort`, `dedup`, `unique`
and their `By` and `On` forms) run Daml's own definition on a list whose
elements are all known, such as `[3, 1, 2]`, even with a comparator that
reads unknown values; such a comparator on parties or text is dropped there,
as before #70. On any other list, such as a contract field or `[c.a, c.b]`,
they become calls of Quint helpers (`daSortBy`, `daGroupHeads`) that port the
algorithms of `DA/List.daml`: its merge sort, and its `groupBy` for the
dedup functions. A sort of a list of known length keeps that length, so a
loop over the result stays exact; a dedup of such a list has an unknown length.
A comparator the helpers cannot take, such as one that may fail, runs
Daml's definition on a list of known length, as before #70. An action whose
helper calls meet a limit (such as size, paths or budget) is translated again as
before #70, where a sort of a list of unknown length drops it; the report
then names the limit
([#77](https://github.com/gyorgybalazsi/daml-lf-audit/issues/77)). The comparator is
Daml's, run on two symbolic values, so
any `Ord` instance or comparator works, even one that is not a consistent
order ([#70](https://github.com/gyorgybalazsi/daml-lf-audit/issues/70)).
The type a comparison (`<`, `<=`, `>`, `>=`) is applied to in Daml-LF decides how
it is written ([#95](https://github.com/gyorgybalazsi/daml-lf-audit/issues/95)):
at Int64, Numeric, Date and Timestamp, Quint ints, as Quint's own comparison,
whatever the operands are (a field of an updated record, say); at any other
type, a type variable included, only when both operands are known values, and
otherwise the result is unknown (dropped by default, approximated with
`--any-value`). Parties and text are the exception, ranked as below.
Quint cannot order strings, so parties and text compare by their rank in
`STR_RANK`, in a sort and, since
[#71](https://github.com/gyorgybalazsi/daml-lf-audit/issues/71), by default
in any comparison (with `--any-value` a comparison outside a sort is an
unknown value, for the reason given below for `explode`). That map numbers every string literal of the module, `PARTIES`
included, in Daml's order (by code point). A model holds no other string:
Quint builds none, and the evaluator drops text built from unknown values.
Quint has no string operations either, so by default `explode`
(EXPLODE_TEXT, the code points of a text, each a text) of an unknown text
looks the text up in `STR_CHARS`, which lists the code points of every string of the model; the
code points join the model's strings, and `STR_RANK` ranks them. The
`DA.Text` functions built on `explode` that read the code points without
building a new text, `length`, `isDigit`, `isAlphaNum`, `isPred` and the
other `is` tests, then translate exactly on the model's texts; a loop
over the code points runs up to the list bound. With `--any-value` an
exploded unknown text stays an unknown value, as before #71, because the
model's texts are party names, on which a check such as `length t <= 280`
always passes: the approximation keeps the branch where it fails. Those that
build a new text with `implode` (`take`, `drop`, `trim`, `stripPrefix`
and others) are still dropped by default
and approximated with `--any-value`. `splitOn` with a known separator is the
exception ([#117](https://github.com/gyorgybalazsi/daml-lf-audit/issues/117)):
by default it looks the text up in `STR_SPLIT`, which lists Daml's pieces of
every string of the model that holds the separator, and a string without it
is its own single piece. The pieces join the model's strings (so `STR_RANK`
ranks them and `STR_CHARS` lists them), and a piece that holds another
separator the module splits on is split again. This is exact on the model's
strings, as `STR_CHARS` is, and so it inherits their limit: a text from the
ledger is a party name, and party names hold no separator, so the split of a
ledger text is that text as one piece. On Splice no string of the model holds
a `,`, so `partiesFromMeta` always gives exactly one extra party, and a
violation that needs two or more is not in the model; the report does not
flag this. A piece becomes a party through `partyFromText`, which always
succeeds in the model, also on a piece such as `""` that Daml rejects; that
can only add behaviour. An empty separator gives the text back whole, as in
Daml, and `--any-value` still leaves the pieces of an unknown text unknown. An action whose `STR_CHARS` lookups
make it meet a limit is translated again without them, as a sort is (below).
For the same reason `--parties` names must be ASCII, as Daml party ids are.
Quint strings have no escapes: a backslash is an ordinary character and a
double quote always ends the string. So a text that holds a double quote is
written with the private-use character U+E000 followed by U+E001 in its place,
and a U+E000 in the text is doubled
([#73](https://github.com/gyorgybalazsi/daml-lf-audit/issues/73)). Two texts
are equal in the model exactly when they are equal in Daml, and `STR_RANK`
ranks the texts themselves; a property that names such a text must write it
the same way.
Sorting contract ids is not translated, because Daml orders them by an
encoding the model does not have.

A helper call repeats the sorted list and the comparator, so it can make an
expression pass the size limit, or an action pass another limit of the
translation, where the action fit before. Such an action is translated again
without the helpers, as before #70: a list of known length runs Daml's
definition, and any other sort is an unknown value (dropped by default,
approximated with `--any-value`).

Listing a map or a set gives its entries in Daml's key order
([#74](https://github.com/gyorgybalazsi/daml-lf-audit/issues/74)), which the
standard library documents: `DA.Map.keys`, `values` and `toList`,
`DA.Set.toList` (a `Set` is a map whose values are `()`) and
`DA.TextMap.toList` all list ascending keys. The order is Daml-LF's builtin
order on the key type, which matches a derived `Ord`: numbers, dates and
times by value; parties and text by `STR_RANK`; `False` before `True`; a
record field by field in declaration order; a variant or enum by the rank of
its constructor in the declaration, then by its argument; `None` before
`Some`. The model writes the keys through a helper (`daMapKeys`,
`daMapValues`, `daMapEntries`, and `daMapPairs` for `DA.Map.toList`, which
daml-stdlib writes as a `zip` of the keys and the values, #78) and one comparison per key type
(`daKeyLt0`, ...). Quint's own order of a set differs: it puts `Recv` before
`Send` where Daml, declaring `Send` first, puts it after. The evaluator
keeps the type arguments of the standard library functions that reach the
builtin, so a generic function such as `DA.Map.keys` knows its key type. A
map whose keys are contract ids, lists, maps or of a recursive type, or of a
type the evaluator cannot name, is not listed: the choice is dropped by default and the list is
approximated with `--any-value`.

## What a contract's `ensure` says

A template's `ensure` holds for every contract on the ledger: the ledger
checks it when the contract is created, and again, against the template the
choice is compiled for, when a contract is fetched or exercised
(`unpackValidateDstContract` in Canton's
[`SBuiltinFun.scala`](https://github.com/digital-asset/canton/blob/main/community/daml-lf/interpreter/src/main/scala/com/digitalasset/daml/lf/speedy/SBuiltinFun.scala),
read 2026-12-20), which covers a contract created under an older package
version. The model's `create_T` action has the same guard, and its
generated `init` starts with no contracts; a hand-written initial state
must satisfy each `ensure` too. Where the `ensure` requires a list field to be empty,
the evaluator uses that on every contract the action reads from a contract
map (the exercised contract, a fetched one, the contract behind an
interface choice): that field is `[]`, not an unknown list
([#34](https://github.com/gyorgybalazsi/daml-lf-audit/issues/34)). A loop
over it then runs zero times, where it would otherwise be unrolled up to the
list bound, or exhaust the evaluation budget. Splice's `AmuletRules` is the
case that matters: its `ensure` checks `null configSchedule.futureValues`,
and the code that looks a value up in the schedule (`getValueAsOf`) loops
over that list.

* The `ensure` is evaluated once per template, by an evaluator of its own,
  on a symbolic contract. A field counts when `length() == 0` of it is a
  condition on every way the `ensure` can be `true` (a `false` or an error
  is not a way): `null xs`, `c && null xs`, or `null xs` in each branch of
  a `case`. `null xs || c` does not count. At most 10,000 values are looked
  at; past that, nothing more is claimed, which only loses facts. A list
  the evaluator cuts at its bound is not an error: the `ensure` may be true
  on a longer list, so such a way claims nothing either.
* Only list fields reached by field names count (`configSchedule.futureValues`),
  not an element of a list or a function of a field, and only fields that
  must be empty, not other conditions.
* The facts are used on contracts read from a map, not inside a `pure def`
  (whose parameters stand for any argument), so a def's body is the same
  whatever contracts it is called on.
* With `--any-value` a `create_T` whose `ensure` is approximated may store a
  contract that breaks it. The ledger has no such contract, so the action
  that reads it behaves as on the ledger's contracts only: on a state the
  ledger cannot reach.

## Functions as pure defs

A call of a function of any package but the SDK's (daml-prim, daml-stdlib,
ghc-stdlib) can be written as a call of a Quint `pure def`, written once in
the module for each function, type instantiation, number of arguments and
evaluator mode
([#104](https://github.com/gyorgybalazsi/daml-lf-audit/issues/104), the
first stage of [101-definitions-not-paths.md](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/docs/design/101-definitions-not-paths.md)).
The def's body is the function's result on symbolic parameters
(`pd12_scWord9_p0`), so it holds for every argument. The evaluator writes a
def only where that is exact and worth it:

* every argument is a value Quint can write, of at most 4,000 characters;
* the body evaluates to one Quint expression within 20,000 evaluation steps
  of its own, without anything the action records: an unknown value
  (`--any-value`), a list cut at its bound, a sort helper, an exploded text,
  the ledger time;
* the body is longer than 200 characters, so short helpers such as a field
  read stay inlined;
* the function is not a class method (`$c…`: `$cshow`, `$c==`, and what
  damlc writes for a template, `$csignatory`, `$cobserver`, `$censure`,
  `$carchive`).

Everything else is followed as before, and `--no-defs` follows every call,
to compare the two models. Two things differ from following the call:

* The arguments of a call that may become a def are evaluated before the
  call, as Daml-LF itself does; following the call evaluates an argument only
  where it is used. A failed attempt costs the action no evaluation budget.
* A def's result is a Quint expression even where its arguments would let
  the evaluator compute it, so a branch on it is a fork rather than one known
  way. On the fixtures and Splice this adds no path. It can also be more
  exact: maporder's `SideKeys` builds a map from two `if`s, and followed, the
  evaluator unrolls the loop over the map's keys (a list of unknown length)
  up to the list bound and lists the action as bounded, while the def folds
  over the whole list.

## Loops as folds

A loop that changes the ledger (`mapA_`, `forA_`, `mapA`, `forA`, `foldlA`
or `foldrA` whose step creates, archives, fetches or exercises contracts)
over a list whose length the model does not know is one Quint `foldl` since
[#57](https://github.com/gyorgybalazsi/daml-lf-audit/issues/57) (design:
[`57-loop-folds.md`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/docs/design/57-loop-folds.md)).
The evaluator runs the step once, on an element and a placeholder for what
the earlier elements left, and writes the result as the fold's lambda. The
fold carries a record: `ok` (no step has failed yet), the contract map of
every template the step changes, `n` (the contracts created so far, which
the next contract id adds) and the loop's value. A failed step sets `ok` to
false and the elements after it change nothing; the action requires `ok` at
the end, as Daml aborts the transaction. `foldrA` visits the list from its
end (`range(0, l.length())` and `l.nth(l.length() - 1 - i)`). A step with
several paths is a chain of `val`s, one per path, when its paths part only
at splits that exclude each other: a condition and its negation, or an
exercise or fetch through an interface, one path per implementer.

The fold covers lists of any length, so such a loop no longer cuts a list
at its bound, and an action whose only cut was that loop is no longer
listed as "Bounded" (its list arguments are still picked from short lists).
It is also one path where unrolling gave one per length and branch: the
loops fixture's `Desk.Poke` has 31 paths unrolled at the default bound and
one folded, and with `--max-list 7` its unrolled form passes 64 paths and is
dropped. A loop is still unrolled, as before, when its step draws a value
(`nondet`) or forks on an unknown value (`--any-value`'s `anyb`), when its
paths part any other way, when its step runs an enclosing loop's rest
instead of its own, when its step returns something other than an update or
a value the fold cannot write, or when the list starts with known elements.
A loop inside the step is a fold of its own, nested in the outer one; the
outer fold counts the contracts both create. `--no-fold` unrolls every loop, and gives
the model of the version before #57 byte for byte. The fold model is also
smaller: the loops fixture at `--max-list 6` is 41 KB folded and 640 KB
unrolled, and Quint finds the same alarm in 6 s and in 253 s.

## What is left out

Anything the evaluator can't model is listed at the top of the module as "not
translated". That covers contract keys, caught exceptions, text building,
numerics with more than 10 decimals and listing a map whose keys have no
order in the model (contract ids, lists, maps, recursive types).
**The whole choice is then left out of the model.** Quint can't take a
dropped choice, so it can miss a violation that goes through one. A clean
result only covers the translated choices; always read the "not translated"
list. [`--any-value`](any-value.md) approximates such values instead of
dropping the choice.

## An example: Merge

The modelling assumptions are written out in the module's header comment.

The SloppyIou Merge choice comes out like this (lightly trimmed):

```
action SloppyIou_Merge = {
  nondet self = SloppyIou_acs.keys().oneOf()
  nondet actor = PARTIES.oneOf()
  nondet a_other = SloppyIou_acs.keys().oneOf()
  all {
    (DISCLOSED or Set(..issuer).union(Set(..owner)).contains(actor)),   // actor sees it
    { val x22 = SloppyIou_acs.get(self)
      all { Set(x22.owner).subseteq(Set(actor)),                          // controller owner
      { val SloppyIou_23 = <SloppyIou_acs without self>                    // consuming
        all { SloppyIou_23.keys().contains(a_other),                       // fetch other
        { val f24 = SloppyIou_23.get(a_other)
          all { <a stakeholder of f24 among {x22.issuer, x22.owner}>,
                (DISCLOSED or <actor is a stakeholder of f24>),             // actor sees other
          ...                                                              // archive other
          { val c27 = { ...x22, amount: (x22.amount + f24.amount) }        // create merged
            ... SloppyIou_acs' = SloppyIou_26.put(nextCid, c27) ...
```
