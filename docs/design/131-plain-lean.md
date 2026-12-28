# #131 Daml-LF straight to plain Lean: the payout spike

Issue: [#131](https://github.com/gyorgybalazsi/daml-lf-audit/issues/131), spike
[#136](https://github.com/gyorgybalazsi/daml-lf-audit/issues/136).

This is the spike's report. It translates one small DAR from Daml-LF to plain
Lean 4 (no Quint, no Veil) with scratch code, generates conservation theorems
and their proofs with no Claude call, and counts what closes. It ends with a
staged plan for #131 and asks György to choose how far to build.

## Problem

`lfaudit lean` (#125) writes its Lean through the Quint model, so it can only
state theorems about choices `lfaudit quint` translates. A choice Quint drops
(leaves out of the model, because it cannot translate it) gets no theorem at
all, and the Quint result for the rest under-approximates: Quint misses any
violation the dropped choice causes.

The test case is our own Daml, [`daml/payout`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/daml/payout/daml/Payout.daml),
built into [`samples/payout`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/payout/lfaudit-payout-1.0.0.dar).
A `Pool` holds an amount and pays it out three ways: `Give` (one `Iou` for the
whole amount), `PayShares` (one `Iou` per entry of a list, after checking that
the shares add up), and `PayPlan` (a recursive `Plan`, a tree of payees,
checked against its total and paid by a recursive `payOut`). `lfaudit quint
--report` translates `Give` and `PayShares` and drops `PayPlan` ("recursive
data type Plan"; with `--any-value` it runs out of evaluation budget instead).

The property is conservation: the sum of `amount` over the active contracts is
the same before and after the choice.

## What the spike built

A scratch crate (not merged; kept in the project files as `136-prototype/`)
that uses `daml_lf_audit`'s decoder and writes one Lean file:

- **Reach.** Starting from the main package's templates (create, fetch and
  every choice), it collects every type, synonym and value they reach, across
  packages, and writes them in dependency order, recursive groups as `mutual`
  blocks. On the payout DAR it reaches 100 definitions: 17 values of the main
  package, 38 of the standard library, 21 type-class dictionaries, 12 records,
  variants and enums, 5 choices and the ledger. The file is 698 lines and Lean
  checks it, proofs included, in about 3 s.
- **A fixed prelude** (146 lines of Lean, written once): the ledger, the update
  monad, the builtins the DAR uses, and the lemmas the proofs need.
- **A proof generator** (417 lines of Rust): the measure, a lemma per template
  fetch, a delta function and a lemma for each update function of the main
  package, guessed equalities between deltas and pure functions, and one
  conservation theorem per choice.

The translator itself is 1,633 lines of Rust. No step calls Claude.

### The encoding

| Daml-LF | Lean |
|---|---|
| Ledger | `{ nextCid : Nat, acs : List (Nat × Contract) }`, `Contract` a variant with one constructor per template |
| `Update τ` | `Ledger → Except String (τ × Ledger)`; a failed update is an `Except.error` |
| `create` | checks the template's `ensure`, appends the contract, returns the next id |
| `exercise` | fetch, archive if the choice is consuming, then the body |
| `ContractId T`, `Party`, `Text` | `Nat`, `String`, `String` |
| `Numeric n`, `Int64` | `Int` (scaled integers for `Numeric`, as `lfaudit quint` does) |
| `Optional`, `List`, `GenMap` | `Option`, `List`, an association list |
| records, variants, enums | structures and inductives; a variant whose constructor carries a record is matched by destructuring it, so recursion through it is structural |
| type-class dictionary (a synonym of a struct type) | a structure whose fields all have defaults |
| `error`, `throw` at type τ | `LF.Abort.abort : τ`: an update fails; any other type gets an opaque value |

The exercise order follows the LF spec's `EvUpdExercConsum` rule
([`daml-lf-2.rst`](https://github.com/digital-asset/canton/blob/main/community/daml-lf/spec/daml-lf-2.rst),
read 2026-12-28): the contract is made inactive before the body runs, so the
body cannot fetch it. The spike removes it from the list instead of marking it
inactive; a fetch fails either way.

### Problems the translation had to solve

Each of these stopped Lean from accepting the file until it was solved, and
each is general, not specific to the payout model:

1. **Anonymous struct types.** Daml-LF writes a dictionary's type sometimes as
   its synonym (`Monoid m`) and sometimes expanded (`<s_1 : …; m_mempty : …>`).
   The translator matches an expanded struct against the synonyms with the
   same field names and writes the synonym, with its arguments found by
   matching.
2. **Dictionaries tie knots.** A class instance and its default methods refer
   to each other (`$fFunctorUpdate` holds `<$`, which calls `$dm<$` with
   `$fFunctorUpdate`). Haskell's laziness allows that; Lean's `mutual`
   definitions do not, and they need one universe. Two steps remove the
   cycles: a dictionary method that no reached code projects is left out (its
   field takes an aborting default), found by a fixpoint over the projected
   field names; and inside a remaining cycle, each dictionary is written in
   place with the methods that lead back into the cycle left out (3 methods on
   payout). That cut is sound only if the cut method is not called through the
   in-place copy; on payout the copies are only projected for other methods.
   A later build must check it, not assume it.
3. **`error` at a type variable.** `throw` is generic (`throwPure @(Update t)`),
   and the failure must become `Except.error` when the type is an update. Every
   type variable therefore carries an `LF.Abort` instance, and a type
   constructor variable (`m : Type → Type`) carries `∀ x, LF.Abort (m x)`.
4. **Reach.** The precondition failure message (`"Template precondition
   violated: " <> show this`) reached the `Show` instances of both templates
   and much of `GHC.Show`; the first reach had 205 definitions, 123 of them in
   the standard library. The payload of a `throw` is now not reached, because
   the translation drops it. That and the pruning in 2 took the reach to 100.

## Results

Ten statements were generated. Lean's `#print axioms` decides each one: a
statement counts as proved only if it rests on the standard axioms alone
(`propext`, `Classical.choice`, `Quot.sound`), with no `sorryAx`.

| Statement | True? | Proved by generated proof? | What it needed |
|---|---|---|---|
| `Pool.PayPlan` conserves (dropped by Quint) | yes | **yes** | the delta of `payOut`, its lemma by structural recursion, and the guessed equality `delta payOut = total` |
| `Pool.Give` conserves | yes | **yes** | nothing special |
| `Pool.PayShares` conserves | yes | no | a lemma about `forA_` over a list, and a lemma for its call site |
| `Iou.Archive` conserves | no (it burns the amount) | no, as it must not be | |
| `Pool.Archive` conserves | no (it burns the amount) | no, as it must not be | |
| 4 lemmas: `payOut` and three helpers change the supply by their delta | yes | yes | |
| `delta payOut = total` | yes | yes | |

So 2 of the 3 true conservation theorems, and every lemma, close with
generated proofs and no hand step. The proof of each is the same fixed
tactic: unfold the non-recursive definitions with `simp`, add the generated
lemmas, and call `grind`.

`PayShares` closes too, but not by generated proofs alone (the file
`payout.payshares-by-hand.lean` in the prototype). It needs:

- `forA_supply`: if each step `f x` changes the supply by `g x`, then `forA_`
  over a list changes it by the sum of `g` over the list. This is a lemma about
  the standard library, not about the model, and its proof is a fixed script
  (unfold the stdlib chain with `delta`, induction on the list, `grind`). It
  would be written once per SDK version.
- A lemma for the call site, which names the step's delta (`fun x => x._2`)
  and the variables the step captures (the pool's issuer). Its statement was
  written by hand; its proof is the fixed script. The generator could write
  it, but must then know the type of each captured variable, which the
  translation does not track today.
- The final steps of the theorem by hand, because `grind` does not match a
  lemma whose pattern holds a lambda.

### Sabotage rows

| Edit to the generated Lean | Result |
|---|---|
| `payOut` creates `amount + 1` instead of `amount` | the `payOut` lemma and `PayPlan` fail; `Give` fails too, because its proof names the failed lemma |
| `PayPlan` no longer checks that the plan adds up | `PayPlan` fails, nothing else |

The two `Archive` statements are false, and their proofs fail: the tactic does
not prove a false statement here. A failed proof does not tell false from too
hard, though; a later build should look for a counterexample when a proof
fails.

## Daml and limits

What matches Daml-LF: the exercise order and the precondition check follow
[`daml-lf-2.rst`](https://github.com/digital-asset/canton/blob/main/community/daml-lf/spec/daml-lf-2.rst)
(`EvUpdExercConsum`, `EvUpdCreateFail1a`); a failed update commits nothing, so
a theorem about successful updates is exact about committed transactions.

Departures and gaps, each of which a build has to settle:

- **No authorization.** Controllers, signatories and observers are not
  checked, so every choice can be exercised by anyone. `lfaudit quint`
  enforces Daml's authorization rules; this translation does not yet. A
  conservation theorem does not depend on it, but a no-theft theorem does.
- **Unsupported constructs** become opaque values (`LF.unsupported`): contract
  keys, interfaces, `try`/`catch`, exceptions as values. None of them is in
  payout. Interfaces matter for Splice.
- **Numeric multiplication and division** are opaque (no rounding modelled,
  #132). Addition, subtraction and comparison are exact.
- **An opaque value over-approximates**, which is the safe direction: a proof
  must hold for whatever it is. Only an update's abort is exact (a failure).
- **A throw inside `ensure`** becomes `false` when its type is `Bool`. That is
  exact for the shape damlc writes (`case … of false -> throw`), not for a
  throw nested elsewhere.
- **Value size limits** (`|v| ≤ 100` in the spec) are not modelled.
- **The delta generator** gives up when a delta depends on an update's result
  (such as an amount read by a fetch). Then no lemma is written, and the
  theorem that needed it fails rather than becoming unsound.
- **The guessed equalities are a heuristic**: a recursive delta and a pure
  function of the package over the same recursive type. A wrong guess fails
  its proof and costs only time.
- **A failed lemma fails every theorem that names it**, even when the theorem
  does not need it (the first sabotage row). The count is therefore low, never
  high.
- **Reach on Splice is unmeasured.** #101 counted about 500 definitions and 127
  external names for Amulet's transfer. The pruning above was not measured
  there.

## Plan for #131, and the choice

A staged build, each stage its own issue and PR:

1. **Translator in the repo**, as `lfaudit lean --direct` (or a new
   subcommand), with the prelude, the reach and the four solutions above,
   tested on every sample DAR: the generated file must type-check. Measure
   reach and the share of unsupported constructs on Splice.
2. **Proof generator**: measure, fetch lemmas, deltas, guessed equalities and
   the conservation theorems, with the axiom check as the verdict, and a
   counterexample search for failed proofs. Golden test: payout's count (2 of
   3, plus the lemmas).
3. **Loops**: a library of stdlib loop lemmas (`forA_`, `mapA_`, `foldlA`),
   proved once per SDK, and generated call-site lemmas with the types of
   captured variables. Target: `PayShares` closes.
4. **Authorization**, as `lfaudit quint` models it, so that no-theft theorems
   can be stated.

Stage 1 and 2 are the measured part of this spike; 3 and 4 are estimates.
Quint stays: it finds counterexamples quickly, and this translation does not
replace it until stage 4.

The choice for György: build stages 1–2 now (recommended, since that is what
the spike showed working), stages 1–4, or stop at this report.
