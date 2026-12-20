# Approximating unknown values: `--any-value`

With the `--any-value` flag, a value the evaluator cannot compute (a
hash, text processing, a value inside a recursive type such as `AnyValue`'s
`AV_List`) no
longer drops the choice. It becomes a nondeterministic value of the right type
(`nondet any12 = PARTIES.oneOf()`), an unknown condition becomes a
nondeterministic boolean, and a `case` on an unknown value that decides which
update runs may take any of its alternatives. A list of signatories,
observers or controllers whose rest is unknown, even in only one branch of an
`if` (Splice reads extra executors from a metadata text this way), becomes the
known parties plus any non-empty set of parties; so does a list whose
translation fails for any other reason that is not a limit. Within the model's finite
domains (`PARTIES`, `AMOUNTS`, `NUMS`, `TIMES`, any contract id so far,
lists of at most 2 elements, or `--max-list N`, and maps of at most 1 entry) the model can then do
everything the ledger can, and possibly more, so Quint may report false
alarms there but no longer misses a violation that goes through such a value.
A violation that needs a value outside those domains (an amount of 7 when
`AMOUNTS` is `0, 10, 100`, a Text that is not a party name) is still missed;
widen the domains with `--parties` and `--amounts`. The header states the mode,
the affected actions are listed as "Approximated" at the top of the module,
and `--report` has `"any_value"` and `"approximated"`. Sorting or
deduplicating a list of unknown length is no longer one of these values: it
is translated exactly in both modes
([#70](https://github.com/gyorgybalazsi/daml-lf-audit/issues/70),
[From the DAR to a Quint model](translation.md#types)). A sort whose
comparator cannot be translated, or whose helper call makes the action meet a
limit of the translation, still gives an unknown value here, any list of its
type, unrelated to the input. A recursion over an unknown list never ends on
its own, because each `case` on the unknown tail takes both alternatives
again: `DA.Text.splitOn` on an unknown text, which strips prefixes one
character at a time, is the common case in Splice's metadata. The evaluator
stops after 32 nested `case`s on unknown values. As a plain value the result
is unknown anyway, so nothing changes; an update decided that deep drops the
choice, usually with "case on an unknown value nested more than 32 deep". So
would a legitimate nest of more than 32 such `case`s that decides updates;
none of Splice's translated choices has one. Limits of the translation itself still drop
the choice: the evaluation budget, more than 64 paths, an expression or list
too large, code or a template that is not in the DAR or not modelled, an
interface with no modelled implementation, and an unknown value of a generic
type parameter.

`show` on an `Int` (`INT64_TO_TEXT`) gives the exact digits, sign included,
when the `Int` is known, also on each side of an `if`. The text of an unknown
`Int` is an unknown value like any other: without the flag the choice is
dropped with "text of an unknown Int", and with it a decision on the text
takes either way and a field holding it takes any value of its domain. It is
never a placeholder text, because a comparison with a literal would then
decide the branch one way and lose the other. Daml computes a function's
arguments first, so the message of an `assertMsg` (Splice's `require`) is
computed even when the check passes; the evaluator skips it, which changes
nothing because `show` and joining texts never fail.

A loop whose update runs once per element of a list of unknown length, such
as `mapA_ archive (ids v)` over contract ids read out of the list inside a
recursive value (Splice's `AnyValue`; since
[#113](https://github.com/gyorgybalazsi/daml-lf-audit/issues/113) the value
itself is unfolded one level, so only the list's elements are unknown), is approximated by running it 0, 1 or 2 times (or up
to `--max-list N`), each element an unknown value, picked by fresh
nondeterministic booleans. Every list of at most that length is covered, and
a violation that needs a longer list is missed, so the action is listed as
"Bounded". `map`, `mapA`, `forA`, `foldl` and the monadic `foldlA` all reach
Daml-LF's `FOLDL` and `FOLDR` builtins, whose order the evaluator keeps
(left- and right-associative folds, `daml-lf-2.rst` in
[`digital-asset/canton`](https://github.com/digital-asset/canton/blob/main/community/daml-lf/spec/daml-lf-2.rst),
read 2026-12-17). Without `--any-value` such a choice is dropped with "update over
a list of unknown length (…)", naming why the list is unknown. A fold that
only computes a plain value (`length`) adds no branch: its result is an
unknown value as before. A fold nested inside another over a list unknown
for the same reason keeps an unknown result too: that is the walk of a
recursive type (`concatMap ids vs` inside `ids`), which would branch at every
level if unrolled, but also a second list read out of the same kind of value,
and an update there still drops the choice with the bare reason ("recursive
data type …"). So does a loop whose accumulator, or whose step function, is
itself unknown, and one whose result holds an update inside a record or a
list.
