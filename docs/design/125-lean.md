# #125 `lfaudit lean`: theorems about one choice, proved in Lean

Issue: [#125](https://github.com/gyorgybalazsi/daml-lf-audit/issues/125), split from
[#1](https://github.com/gyorgybalazsi/daml-lf-audit/issues/1). It builds on
[#124](https://github.com/gyorgybalazsi/daml-lf-audit/issues/124), which proved `safeIou`
for the sample model in Lean through Quint's Veil backend
([Proofs with Veil and Lean](../book/src/quint/veil.md)).

## Problem

`lfaudit quint` gives a model of every choice, and the simulator, Veil's model
checker and a hand-written Lean proof check properties of it. Each property is
written by hand, about the whole ledger. An auditor who looks at one
money-moving choice wants three standard questions answered for that choice
alone, without writing Lean:

* **No overflow.** Can the choice's arithmetic leave the Int64 or Numeric
  range, which makes Daml abort the transaction?
* **Conservation.** Is the amount the choice creates equal to the amount it
  archives (in total, or per issuer)?
* **Rounding.** Does each rounded Numeric operation lose at most one unit?

## Two ways to get Lean definitions

#1 imagined a direct translation: every Daml-LF expression the choice reaches,
stdlib included, becomes a Lean definition, with builtins as Lean functions
and `Numeric n` as a scaled integer. #124 showed a second way: Veil's
`quint_module` already turns the generated Quint model into Lean definitions,
one `Step` case per choice, with every Quint builtin defined in Quint's
`Builtins.lean`.

| | A: direct LF → Lean | B: through the Quint model (chosen) |
|---|---|---|
| Definitions | new translator: lambdas, `case`, type-class dictionaries, recursion, the `Update` monad, every stdlib function reached | `lfaudit quint`'s model, embedded by Veil; nothing new to translate |
| Numeric | written again (scaled ints, half-even rounding) | already exact fixed point with half-even rounding (#12), shared with the simulator |
| Coverage | starts at zero; Splice code needs dictionaries and recursion over unknown lists before it says anything | whatever `lfaudit quint` translates (262/369 Splice business choices by default) |
| Drift | a second semantics of Daml-LF beside the Quint one, which can disagree | one semantics; the Lean statements are about the model the simulator runs |
| Intermediate overflow | can be checked at every operation | not visible: Quint ints are unbounded, so only values that reach a created contract can be range-checked, until #3 adds range checks to the model |
| Size | thousands of lines of Rust before the first theorem | a theorem generator and a small Lean library |

**Decision: B now, A deferred.** B reuses the model the rest of the tool
already checks, and its one gap, overflow inside a computation, is the subject
of #3, which would close it for the simulator and the proofs at once. #1 asked
for A because of "fractional `Numeric`, rounding and fee splits", but #1 was
written on 2026-12-14 and #12 gave the model exact fixed-point `Numeric` with
half-even rounding on 2026-12-15, so that reason no longer holds. A is filed as
[#131](https://github.com/gyorgybalazsi/daml-lf-audit/issues/131), to start
only for an audit need B cannot meet.

Who picked: György asked for the whole of #1 to go ahead without waiting for
him (2026-12-22). The pick of B was made by the project's coordinating Claude
session under that instruction, not by György, and can be revisited before the
build merges.

Departures from #125's acceptance criteria:

* **Criterion 1**: the Lean definitions are Veil's embedding of the generated
  model, not a Lean file that `lfaudit` writes definition by definition.
* **Criterion 3**: the automation is `grind`, then `simp_all` and `omega`; not
  `decide`, which cannot run on the embedded state.
* **Criterion 5**: a choice the model drops is reported by `lfaudit quint`'s
  "Not translated" list. A choice that is translated but with paths left out
  ("Bounded") or values approximated (`--any-value`) gets its theorems, each
  marked in the report with that caveat.

### Evidence from a prototype

Hand-written in the shape the generator would write, on the sample model
(scratch files, Lean through Veil as in #124), one generic tactic per theorem,
`cases` on the step, `dsimp`, drop the other actions, then
`grind [S_put, S_erase, mem_erase]`:

| Theorem | Result |
|---|---|
| every contract id below `nextCid`, both templates, every reachable state | proved by `grind` per action |
| `Iou.Split` keeps the `amount` of each issuer | proved |
| `SloppyIou.Merge` keeps the total `amount` | proved |
| `SloppyIou.Merge` keeps the `amount` of each issuer | open (`grind` fails), as it should: Merge moves amount between issuers |
| `Iou.Split` keeps every stored `amount` within `±10^38` | proved |
| the same Split conservation with the five constants as `const`s | proved, for every value of the constants |
| a theorem naming `"Iou_Split"` (no such action) with a false conclusion | rejected by the `guard_hyp` check |
| "Split's new piece is at most 100.0", with `const`s | not proved (it was, with `pure val`s) |

## What `lfaudit lean` writes

```
lfaudit lean <dar> <Template.Choice> [--conserve <field>] [--by <party field>] [--out <dir>]
```

It runs `lfaudit quint` on the DAR (same options: `--with`, `--any-value`,
...) and writes into `<dir>`:

* `<module>.qnt`: the model, as `lfaudit quint` writes it, except that
  `PARTIES`, `AMOUNTS`, `NUMS`, `TIMES` and `DISCLOSED` are Quint `const`s
  instead of `pure val`s. Veil then makes them parameters of every theorem,
  so a theorem holds for every set of parties and every choice argument, not
  only for the `--amounts` values the simulator uses. (With the `pure val`s,
  a prototype proved "the new piece of `Iou.Split` is at most 100.0", true
  only because the split amount is drawn from `{0, 10, 100}`; with `const`s
  the same statement is no longer proved.)
* `<Choice>_lean.lean`: one `quint_module` over the model, `#gen_steps`, the
  library below, and one theorem per template, each with an automatic proof
  attempt.
* A report on stdout: each theorem, and whether it is proved, open, or not
  generated (with the reason).

The file is checked with `lake env lean` in the Veil workspace, the way #124's
proof is. `just lean` runs it on the sample's `Iou.Split` and
`SloppyIou.Merge` and on the vault's deposit, and compares with a table in the
book.

### The library (`Lfaudit.lean`, written beside the theorems)

The sum lemmas of #124 (`ssum_insert`, `S_put`, `S_erase`, made generic over
the contract type and a weight function) and one invariant, proved once for
any generated model: every contract id is below `nextCid`
(`ids_below_nextCid`), by `reachable_induction` with one generated case per
action. Its proof script is generated per action from its effect on the maps:
an archive (`mapBy` over `exclude`) keeps it, a create at `nextCid + k` with
`nextCid' = nextCid + n`, `k < n`, keeps it, and a step that leaves a map alone
keeps it.

### The theorems

Each theorem is about the chosen choice's `Step` case only, named by
`lastAction`: `cases` on the step, `case <Action> =>` for the choice, and every
other case is discharged because its `lastAction` differs. A wrong action
string would make the theorem vacuous (every case discharged, any statement
"proved"; the review showed one). Two guards: `case <Action>` fails to
elaborate if the generator names a constructor that does not exist, and the
first line of that case is `guard_hyp ha : "<name>" = "<name>"`, which fails if
the theorem's string differs from the constructor's `lastAction` (checked in
the prototype: a theorem about `"Iou_Split"` is rejected). The Rust side also
takes the string from `Output.actions`, never from the user's spelling.

* **Conservation** (`--conserve amount`, default: the template's only Numeric
  field; not generated when there is none or more than one and no flag): for
  a reachable state `s`, a step `s → s'` of the choice keeps
  `Σ amount` over every template that has the field, in total, and per value
  of `--by` (e.g. `issuer`) when given. Proof attempt: rewrite with `S_put`
  and `S_erase` (fresh ids from `ids_below_nextCid`), then `split` on the
  per-group conditions and `omega`.
* **No overflow of what is stored**: if every Numeric and Int field of the
  contracts the step reads, and every choice argument, is in range
  (Int64: `[-2^63, 2^63)`; Numeric: `|n| < 10^38` scaled), then so is every
  field of every contract it creates. The range of a `Numeric n` field is
  taken from its declared scale: the model stores every Numeric at scale 10,
  so `|x| < 10^38` at scale `n` is `|model int| < 10^(48 - n)`. Proof attempt
  as below. For Merge the statement is false, not merely open: two stored
  amounts below the bound can add up past it (Daml would abort the
  transaction; #3 would model that). The report says "open"; the book's table
  says it is false in this form.
* **Rounding**: for each stored Numeric field that the choice computes with
  `roundHalfEven(n, d)`, a statement about that field: `|stored · d − n| ≤
  d / 2`, with `d ≠ 0` as a premise taken from the model's own guard. A lemma
  about `roundHalfEven` alone would hold whatever operands the generator
  wrote, so the statement is about the stored value and the operands at that
  call site. The vault's deposit nests two roundings; its statement is about
  the outer one, with the inner result as `n`. No prototype covers this row
  yet: the build loads the vault model through Veil first, and if a
  statement of this form cannot be generated, the rounding theorem is
  reported "not generated" and that part of criterion 2 goes back to György as
  a scope cut. (The end-to-end question, how much a depositor can lose across
  a deposit and a redeem, stays out of scope.)

### Automation and open theorems

Every theorem gets the scripted attempt above, then `grind`, then `omega`
after `simp_all`. A theorem whose attempts all fail keeps `sorry`, and the
report lists it as open. Whether a theorem is proved is read from Lean's
messages (an error, or `declaration uses 'sorry'`, at its line), not from
Lean's exit code, and each proved theorem's `#print axioms` must list only
`propext`, `Classical.choice` and `Quot.sound`. Open is not false: Lean does not search for a
counterexample here. Veil's model checker or the simulator does that, and the
report says so. Claude-drafted proofs for open theorems are #126.

## Tests

* Golden file of the Lean output for `Iou.Split`, regenerated by a test as
  `dar_audit_sample.qnt` is. `just lean` checks that Lean accepts it.
* A Rust test that the action string in every generated theorem is one of the
  model's `lastAction'` literals, and that the `const`s replace exactly the
  five `pure val`s.
* A test that a theorem left with `sorry` is reported open, and one whose
  proof has an error is reported open, not proved.
* A Rust test of the theorem selection: a choice with no Numeric field gets no
  conservation theorem; `--conserve` naming a missing field is an error.
* `just lean` (not in CI, like `just veil`, #128): `Iou.Split` conservation
  (total and by issuer) proved, no-overflow proved; `SloppyIou.Merge`
  conservation in total proved, by issuer open, no-overflow open; vault
  deposit rounding generated and proved.
* Sabotage rows, each run and listed in the PR: Split's second amount changed
  (conservation must go open); a wrong action name (must fail, not be
  proved); the `const`s turned back into `pure val`s (the "at most 100.0"
  statement must then be proved, showing the `const`s are load-bearing);
  `--by` dropped (Merge must be reported proved in total only, never per
  issuer).

## Limits

* Statements are about the generated model, so a dropped choice gets no
  theorem, and `--any-value` unknowns make a theorem weaker, not wrong.
  A "Bounded" choice has paths left out, and its theorems say nothing about
  them; the report marks them.
* A choice exercised inside another choice is part of the outer action, whose
  `lastAction` the model records. The theorems cover top-level exercises of
  the chosen choice only.
* Overflow inside a computation is invisible until #3.
* Conservation compares one field across templates that share its name;
  a token whose amount is spread over differently named fields needs a hand
  statement.
* Not in CI (#128).
