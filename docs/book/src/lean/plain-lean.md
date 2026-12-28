# From the DAR to plain Lean

`lfaudit plain-lean` translates a DAR straight from Daml-LF into one Lean 4
file, with no Quint model and no Veil in between
([#138](https://github.com/gyorgybalazsi/daml-lf-audit/issues/138), stage 1
of [#131](https://github.com/gyorgybalazsi/daml-lf-audit/issues/131); the
spike that chose the design is
[docs/design/131-plain-lean.md](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/docs/design/131-plain-lean.md)):

```sh
lfaudit plain-lean samples/payout/lfaudit-payout-1.0.0.dar -o payout.lean
lean payout.lean        # plain Lean 4.35, no Mathlib, no lake project
```

The file holds the Daml code itself, as Lean definitions: every type and
value reached from the main package's templates (daml-stdlib's included), a
`Contract` type with one constructor per template, and for every template a
`create`, a `fetch`, and an `exercise` and a `body` per choice. It states no
theorem yet: proofs are stage 2
([#139](https://github.com/gyorgybalazsi/daml-lf-audit/issues/139)). It is
written by code alone, so translating a DAR, and later proving its
theorems, needs no call to Claude.

`--json` prints the report: the definitions reached, the Lean declarations
written by kind, the builtins used, and the constructs written as
`LF.unsupported`, by kind, with their total.

## The encoding

The file starts with a fixed prelude
([plain_lean_prelude.lean](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/src/plain_lean_prelude.lean)),
then the types and values in dependency order (a recursive group as a
`mutual` block), then the ledger and the template operations.

| Daml-LF | Lean |
|---|---|
| `Update τ` | `Ledger Contract → Except String (τ × Ledger Contract)`; `ubind`, `upure`, `ufail` |
| the ledger | the next contract id and the active contracts, `List (Nat × Contract)` |
| `create` | checks the template's `ensure`, appends the contract; fails otherwise |
| `exercise` | fetch (fails on an unknown id), archive if consuming, then the choice body |
| `Numeric n` | `Int`, scaled by 10^n |
| `Int64`, `Date`, `Timestamp` | `Int` (no overflow) |
| `Party`, `Text` | `String` |
| `ContractId τ` | `Nat` |
| records, variants, enums | structures and inductive types |
| `TextMap τ`, `GenMap κ τ` | lists of pairs |
| an interface, an empty variant (`Erased`) | a structure holding a `Nat`: opaque values |
| type-class dictionaries (struct synonyms) | structures whose fields have defaults |
| `error`, `throw` at type τ | `LF.Abort.abort`: at an update type the update fails; see below for other types |

The spike's four solutions are all here: an anonymous struct type is written
as the synonym it expands from (found by matching the struct's fields, in a
fixed order, so that the output does not depend on how packages are stored);
a dictionary method that no reached code projects is left out (the field
keeps its default); a dictionary on a recursive cycle is written in place
without the methods that lead back into the cycle; and every type parameter
carries an `LF.Abort` instance, which gives every type a value to stand for a
failure. A struct type that no synonym names (TEXTMAP_TO_LIST's entries) gets
a generated structure. A struct synonym is written as the synonym its struct
resolves to, so two versions of daml-stdlib in one DAR do not give two Lean
types for one Daml-LF type.

### Opaque values

Where the translation has no exact meaning for a construct, it writes an
opaque value: a Lean `opaque` constant, which a proof cannot unfold, so a
theorem proved about it holds for every value it could stand for. At an
update type that is every effect on the ledger. Three rules keep the
opaque values from being more specific than Daml:

* **An unsupported construct is a function of its arguments.**
  `LF.unsupported "contract keys #12" (k, cid)` takes the construct's free
  variables, so two evaluations with different inputs can differ, and a label
  with a number of its own, so two different constructs with the same inputs
  can differ too.
* **A dictionary method cut from a cycle is opaque**, not the field's
  aborting default: an update method that always failed would drop
  behaviour, as a dropped choice does in the Quint model.
* **A builtin the prelude lacks** becomes `LF.unsupported "builtin NAME #n"`
  applied to the application's free variables, never an unknown name.

### Pure errors fail the update

Daml-LF evaluates strictly, so an `error` in a pure value that an update
uses (a `let` before a `create`, a field of a created contract, the argument
of `pure`) aborts the transaction. The translation finds such errors where
they are visible in the update's own code, through `let`s, `case`s and
damlc's floated top-level values (`$$sc_…` that are not functions), and
binds the erroring part with `ubind` first, so that the update fails there.
In the implode fixture, `Boom` with its flag set fails, and Lean proves it
by `rfl`. An error raised inside a called function is not seen: the caller
goes on with an opaque value. That only adds runs Daml does not have (Daml
aborts there), so a theorem proved over the Lean file still holds for Daml;
it can only make a true theorem unprovable.

### Recursion

A recursive group stays a `def` when the translator's guess says Lean will
prove it terminating: every recursive call passes, at some fixed parameter,
a part a `case` took apart from the caller's parameter (through `let`
aliases and record fields). Any other group, such as `foldBalanced1` or a
loop on an `Int`, becomes a `partial def`: an opaque constant without its
equations, so a proof cannot unfold it. payout's `total` and `payOut`, which
the spike's proofs unfold, stay `def`s.

### Builtins

| Builtins | In the prelude |
|---|---|
| Int64 `+ - × / %`, Numeric `+ -`, comparisons, `EQUAL_LIST`, `FOLDL`, `FOLDR` | exact (no overflow; `/` and `%` by 0 give 0) |
| `APPEND_TEXT`, `EXPLODE_TEXT`, `IMPLODE_TEXT`, `TEXT_TO_CODE_POINTS` | exact |
| `TEXTMAP_*` | exact: entries sorted by key |
| `INT64_TO_NUMERIC`, `NUMERIC_TO_INT64`, the date and time conversions, `COERCE_CONTRACT_ID` | exact (no range check) |
| `MUL_NUMERIC`, `DIV_NUMERIC`, `ROUND`, `CAST`, `SHIFT_NUMERIC`, `EXP_INT64` | opaque functions |
| `*_TO_TEXT`, `TEXT_TO_*`, hashes, `CODE_POINTS_TO_TEXT` | opaque functions |
| `GENMAP_*` but the empty map | opaque functions (Daml-LF's order of keys is not modelled) |
| anything else (BigNumeric, crypto, `FAIL_WITH_STATUS`, …) | `LF.unsupported`, counted |

## Tests

`just test` runs `tests/plain_lean.rs`. Its Lean checks run when `LEAN` names
Lean 4.35's binary (`just test` finds one on PATH, or the one `just
veil-setup` installed; CI downloads the release) and are skipped with a
message otherwise:

* every sample DAR (26) translates, and its file type-checks with no error
  or warning (about 15 s on four cores);
* with `EXPLODE_TEXT` and `LESS_EQ` hidden from the prelude, the text fixture
  still type-checks, both are counted as unsupported, and each application of
  `LESS_EQ` takes its arguments;
* the keys and interface fixtures count their unsupported constructs, which
  take arguments; every construct has a label of its own;
* payout's recursion stays `def`, sorting's `foldBalanced1` is `partial`;
* implode's `Boom` fails with its flag set and goes on to the create
  without it, both proved by `rfl`;
* payout's dictionary methods cut from a cycle are opaque, one
  `LF.unsupported` each, not the field's aborting default;
* three translations of the same DAR are identical. The samples have too few
  packages to show an order dependence, so Splice's largest packages were
  also translated three times by hand, with identical files.

## Splice

All 34 package names in Splice's `daml/dars` (the highest version of each,
as in [Splice coverage](../quint/coverage.md)) translate, in under 6 s each.
Reach counts the definitions reached from a package's templates; the 18
interface-only packages have no template and reach only the ledger.

| | |
|---|---|
| packages translated | 34 of 34 |
| definitions reached | 18,773 (6,197 from the main packages or template operations) |
| constructs written as `LF.unsupported` | 2,218 |
| of them: dictionary methods cut from a cycle | 2,062 |
| interface updates / interface expressions | 100 / 38 |
| `FAIL_WITH_STATUS` / ledger time | 9 / 9 |
| recursive definitions written as `partial def` | 134 |
| Lean files | 9.1 MB |
| files that type-check with Lean 4.35 | 23 of 34 (the 18 interface-only packages and 5 of the 16 with templates) |

The 11 files that do not type-check fail on causes no sample DAR has, each
listed in [#142](https://github.com/gyorgybalazsi/daml-lf-audit/issues/142):
a polymorphic dictionary method made opaque under `Unit →`, templates of
other packages that a main-package choice creates or fetches (the `Contract`
type holds the main package's templates only), struct synonyms whose fields
name classes from two daml-stdlib versions, a record whose abort value needs
itself, and a few patterns. Cut dictionary methods are most of the
unsupported constructs: each is opaque, which is sound but loses what the
method computes.

## Limits

* **No authorization.** Controllers, signatories and observers are not
  checked yet ([#141](https://github.com/gyorgybalazsi/daml-lf-audit/issues/141)).
* **Only the main package's templates** are in the ledger.
* **No overflow, no value size limits**; `DIV_INT64` by 0 gives 0.
* **Equality** is Lean's `BEq`, and `LESS` needs an order: a DAR that
  compares records or variants does not type-check yet.
* **A throw inside `ensure`** becomes `false` at type Bool, which is exact for
  damlc's `case … of false -> throw` and not for a throw nested elsewhere.
* **Errors in called functions** go on with an opaque value (above).
