# What can't be translated, and why the approach still holds

Daml is a full functional language and Quint is not, so some code has no
direct Quint form: unbounded recursion, functions passed around as values,
text building, hashing. Three things keep this from undermining the idea:

* **Most of it is evaluated away.** The generator does not translate Daml
  functions one by one. It runs each choice symbolically, so helpers,
  type-class dictionaries, and `map` or `foldl` with a known function over a
  list of known length simply disappear into plain Quint. This is how, across
  Splice's 34 main packages, business choices translated went from 0 to 184
  of 355, to 210 with `--any-value`
  ([#6](https://github.com/gyorgybalazsi/daml-lf-audit/issues/6)), to 229
  when the other Splice DARs are given with `--with`
  ([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)), to
  230 ([#33](https://github.com/gyorgybalazsi/daml-lf-audit/issues/33)), and to
  235 ([#27](https://github.com/gyorgybalazsi/daml-lf-audit/issues/27)).
* **What is left can be approximated soundly.** The two modes fail in
  opposite directions. By default a choice the evaluator cannot fully compute
  (a hash, text built from an unknown value) is dropped, and a walk over a
  symbolic list that is not a Quint fold
  ([Loops as folds](translation.md#loops-as-folds)) is cut after 4 elements. Everything Quint then reports is
  something the real code can do, so there are no false alarms, but the model
  does strictly less than the ledger: a property can hold only because the
  choice that would break it was dropped. Both are listed at the top of the
  module. With `--any-value` the value the evaluator cannot compute is
  replaced by any value of its type instead. Within the model's finite
  domains the model can then do at least everything the ledger can, so Quint
  cannot miss a violation that goes through such a value. In exchange it may
  report violations the real code cannot produce, because the real hash or
  text would never give that value. So the default suits confirming a
  finding, and `--any-value` suits asking whether a contract is safe.
  Choices that hit a limit of the translation (evaluation budget, too many
  paths) are still dropped in both modes. A loop over a list of unknown
  length is run 0 to 2 times with `--any-value`, or up to `--max-list N`
  ([#54](https://github.com/gyorgybalazsi/daml-lf-audit/issues/54)), so it
  is covered only up to that length. Still dropped, for now, are other
  updates that depend on a value inside a recursive data type (the
  elements of `AnyValue`'s `AV_List`; the outer value is unfolded one level
  since [#113](https://github.com/gyorgybalazsi/daml-lf-audit/issues/113),
  see [#24](https://github.com/gyorgybalazsi/daml-lf-audit/issues/24)) and an
  `if` whose branch fails inside an expression
  ([#25](https://github.com/gyorgybalazsi/daml-lf-audit/issues/25)).
* **Lean covers the rest exactly.** Lean handles recursion and higher-order
  functions natively, so a choice that Quint can only approximate, or a false
  alarm, can be settled with a proof
  ([#1](https://github.com/gyorgybalazsi/daml-lf-audit/issues/1)).

The real risk is practical rather than fundamental: in code that works
heavily on lists, the approximation could produce too many false alarms to be
useful. The Splice measurements will show how often that happens.
