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
| `ContractId τ` | `Nat`; an order on a type that holds one is opaque |
| records, variants, enums | structures and inductive types |
| `TextMap τ`, `GenMap κ τ` | lists of pairs |
| an interface, an empty variant (`Erased`) | a structure holding a `Nat`: opaque values |
| type-class dictionaries (struct synonyms) | structures whose fields have defaults |
| `error`, `throw` at type τ | at an update type the update fails; at any other type an opaque value of the message |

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
update type that is every effect on the ledger. Four rules keep the
opaque values from being more specific than Daml:

* **An unsupported construct is a function of its arguments.**
  `LF.unsupported "contract keys #12" (k, cid)` takes the construct's free
  variables, so two evaluations with different inputs can differ, and a label
  with a number of its own, so two different constructs with the same inputs
  can differ too.
* **A dictionary method cut from a cycle is opaque**, not the field's
  aborting default: an update method that always failed would drop
  behaviour, as a dropped choice does in the Quint model.
* **An error at a pure type is opaque.** `LF.ERROR τ msg` is an opaque
  value for each message, at a record, variant or enum type too (each data
  type's `LF.Abort` instance hides its witness behind `LF.hideMsg`), so a
  proof cannot learn which constructor an error has, or that two errors are
  equal.
* **A builtin the prelude lacks** becomes `LF.unsupported "builtin NAME #n"`
  applied to the application's free variables, never an unknown name.

### Pure errors fail the update

Daml-LF evaluates strictly, so an `error` in a pure value that an update
uses aborts the transaction. The translation finds such errors where they
are visible in the update's own code: a `let` or the scrutinee of a `case`
in an update, through damlc's floated top-level values (`$$sc_…` that are
not functions), and binds the erroring part with `ubind` first, so that the
update fails there. A function counts as raising an error only if it is one
of daml-stdlib's (`GHC.Err:error`, the pattern-match failures) and its body
raises it, so a DAR's own function of the same name that returns is not one.
In the implode fixture, `Boom` with its flag set fails, and Lean proves it
by `rfl`.

Errors elsewhere are not seen, and the update goes on with an opaque value:
an error inside a called function, in the argument of `create`, `exercise`,
`fetch` or `pure` written directly
([#144](https://github.com/gyorgybalazsi/daml-lf-audit/issues/144)), and
`DIV_INT64` or `MOD_INT64` by 0. Each only adds runs Daml does not have.
So a theorem that every successful run of a choice satisfies a property
still holds for Daml, and a true one can at worst become unprovable. A
theorem that a choice *succeeds* does not carry over: Lean may find a run
that Daml aborts.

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
| Int64 `+ - × / %`, Numeric `+ -`, comparisons, `EQUAL_LIST`, `FOLDL`, `FOLDR` | exact (no overflow; `x / 0` gives 0 and `x % 0` gives `x`, where Daml fails) |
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
* on a concrete ledger, payout's consuming `Give` archives the pool and
  creates the Iou, a second `Give` on the same pool fails, a fetch at the
  wrong template fails, a create whose `ensure` is false fails, and
  `Archive` removes the pool, each proved by `rfl`;
* Lean cannot prove that two errors are equal, which constructor a
  variant's error has, or what a record's error holds;
* the exact builtins compute as Daml-LF's (TextMap order, truncating
  division, text by code points), each proved by `decide`;
* sorting's order on contract ids is opaque;
* `lfaudit plain-lean --json` writes the same file and reports the totals;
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
* **No overflow, no value size limits**; `DIV_INT64` and `MOD_INT64` by 0 do
  not fail.
* **Equality** is Lean's `BEq`, and `LESS` needs an order: a DAR that
  compares records or variants does not type-check yet.
* **A throw inside `ensure`** becomes `false` at type Bool, which is exact for
  damlc's `case … of false -> throw` and not for a throw nested elsewhere.
* **Errors in called functions** and in update arguments go on with an
  opaque value (above).
* **Contract ids** are numbers handed out in order, so equality is exact, but
  an order on them is opaque (Daml orders them by their bytes).
* **The ledger time** is an unknown function of the ledger; reading it
  never fails. Ledger-time bounds (`LEDGER_TIME_LT`) are `LF.unsupported`.
* **Signatories and observers** are not evaluated, so an error in them does
  not fail a create.
* **Any ledger is a starting state**, including one whose `nextCid` is
  already taken; a proof that needs fresh ids states it as a hypothesis.
