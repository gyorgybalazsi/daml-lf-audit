# Auditing Daml from compiled DARs

Can a security review of a Daml application work from the compiled `.dar`
instead of (or in addition to) the source? **Yes.** The `.dalf` files inside a
DAR are the exact program the ledger runs, encoded as protobuf, and they hold
everything an authorization review needs: templates, signatories, observers,
`ensure` clauses, choices, controllers and the full bodies of every
expression. `dpm damlc inspect` is just a pretty printer over that protobuf.

This repo shows it with:

* **`daml/sample`**: a small Daml project with a safe `Iou`, an interface, and
  a deliberately vulnerable `SloppyIou` with five planted bugs.
* **`src/`**: `lfaudit` (crate `daml-lf-audit`), a Rust tool built directly on the Daml-LF protos. It
  - decodes DARs and `.dalf`s and checks every package hash,
  - re-implements `damlc inspect`; its output is **token-for-token identical**
    to damlc's (checked on the sample package at detail levels 0 and 1, on an
    LF 2.dev build, and on the whole 110k-token `daml-stdlib`),
  - runs security checks on the compiled code, with no access to source,
  - generates a **Quint state machine** from the compiled choices, so a model
    checker can look for counterexamples to properties such as "no party but
    the issuer can increase the issuer's supply" (section 5),
  - draws the contract lifecycle and Quint's counterexamples as Mermaid
    diagrams (section 6).
* **`samples/sdk-3.7.1`**: the DAR built with Daml SDK 3.7.1 (`dpm` 1.1.1) and
  the real `damlc inspect` / `inspect-dar` output captured on the same machine,
  used by the tests.

## Status: an ongoing experiment

This is a research prototype, started in November 2026. What it shows so far:

* **The decoder agrees with the compiler.** `lfaudit inspect` reproduces
  `damlc inspect` token for token on the sample package, an LF 2.dev build and
  all of `daml-stdlib` (section 3). Only Daml-LF 2 (Daml SDK 3.x) is decoded.
* **The static checks find the planted bugs.** On the sample, all five planted
  bugs are reported at the right source lines, with no finding on the safe
  `Iou` (section 4). On real code they map the attack surface rather than
  decide what is a bug: most of what they flag in Splice is by design.
* **Generated Quint models turn bugs into concrete attack traces.** The
  choices are never modelled by hand. The properties are, and for the vault
  benchmark so are its start state and step. On the sample, Quint finds a
  `Duplicate` that mints, and a `Merge` that mints for another issuer. When
  contracts are shared by explicit disclosure, it also finds a `Redeem` by a
  party that only saw the contract. On our own vault benchmark, it tells both
  buggy variants apart from the correct one. One leaves a duplicate vault. The
  other was never emptied in 2,000 random runs, while the correct one was
  (section 5).
* **On real code, a growing share of the choices is translated.** Across the
  34 main packages of Canton Network's
  [Splice](https://github.com/canton-network/splice), `lfaudit quint`
  translates 184 of 355 business choices into the model, up from 0 at the
  start. With `--any-value`, which approximates values it cannot compute, the
  number is 210 ([#6](https://github.com/gyorgybalazsi/daml-lf-audit/issues/6)),
  229 when interface implementers are read from the other Splice DARs
  with `--with` ([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)),
  and 230 with party lists read from metadata
  ([#33](https://github.com/gyorgybalazsi/daml-lf-audit/issues/33)).
  No properties have been checked on Splice yet.

Still open:

* **Whether it scales to a whole real application is unproven.** 145 Splice
  business choices are still left out of the model, and a choice left out can
  hide a violation. The plan to close that gap is at the end of section 5.
  The models are also large: one Splice package gives 7.8 MB of Quint, which
  Quint's typechecker did not finish in 50 minutes
  ([#6](https://github.com/gyorgybalazsi/daml-lf-audit/issues/6)).
* **A clean Quint result is evidence, not proof.** The simulator samples
  random runs. Proofs for every input are planned through Lean
  ([#1](https://github.com/gyorgybalazsi/daml-lf-audit/issues/1)).
* **Authorization is enforced, but not yet recorded.** Every action in the
  model is guarded by Daml's authorization rules. The model does not yet
  record whose authority each nested action used, or who learns which
  contract through divulgence, so properties about those cannot be written yet
  ([#9](https://github.com/gyorgybalazsi/daml-lf-audit/issues/9)).

The open work is tracked in the
[issues](https://github.com/gyorgybalazsi/daml-lf-audit/issues).

**Try it yourself:** install [`just`](https://github.com/casey/just), [Nushell](https://www.nushell.sh), [Bun](https://bun.sh) and Rust (on a Mac: `brew install just nushell oven-sh/bun/bun` plus [rustup](https://rustup.rs)), then run `just demo`. It installs Quint with Bun if it's missing and runs it on Bun (without Bun it falls back to npm and Node.js), builds the tool and runs the checks. It then generates the Quint model, runs every property and confirms each result matches the table in section 5. `just` on its own lists the smaller recipes.

```
just test                                    # 28 tests; plain `cargo test` skips the Quint ones
cargo run --release -- check samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar
cargo run --release -- quint samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar -o model.qnt
```

The binary is named in one place (`[[bin]]` in `Cargo.toml`); `check` also
answers to its old name `audit`.

## Why: check the real code against the business rules

An audit compares two things: **what the code does** and **what the business
says it should do**. This repo produces the first automatically and leaves
only the second to people.

| | Where it comes from | Who writes it |
|---|---|---|
| **The code side**: a Quint state machine with every create and choice | generated by `lfaudit quint` from the compiled Daml-LF in the DAR | nobody: it's derived from the code |
| **The spec side**: invariants such as "an issuer's supply only grows when the issuer acts" or "nobody can take someone else's IOU" | the business requirements | the auditor, in a few lines of Quint ([example](samples/quint/props.qnt)) |
| **The check** | Quint explores the ways the parties can interleave their transactions | Quint |

When an invariant breaks, the result is a concrete attack, step by step: "alice
issues an IOU to bob, then bob runs `Duplicate`, and alice's supply has
doubled" (section 5).

Why generate the model instead of writing it:

* **It is the code that runs.** Existing Daml verification work, such as
  OpenZeppelin's `daml-verify`, checks properties against a model that a person
  writes by hand from the source. That is slow, and the model can quietly
  differ from the code. A generated model is the code's own logic, and it is
  tied to a package id, so a new build means a new model.
* **No source needed.** It works on any DAR, including third-party
  dependencies, or on a package downloaded from a ledger.
* **Many parties, many steps.** Function-level checkers (Kani for Rust, for
  example) prove properties of one function at a time. Here the properties are
  about sequences of transactions by different parties, which is where
  authorization bugs live.

The static checks (`lfaudit check`) are the quick first pass: they flag
patterns worth a look, such as a non-consuming choice that creates contracts.
The Quint model is what shows whether a flagged pattern actually breaks a
business rule.

---

## 1. What is in a DAR

A DAR is a zip file (JAR layout). For the sample:

```
META-INF/MANIFEST.MF                    Main-Dalf, Dalfs, Sdk-Version, Name, Format: daml-lf
<name>-<pkgid>/<name>-<pkgid>.dalf      the main package, compiled
<name>-<pkgid>/daml-stdlib-3.7.0-<id>.dalf      every dependency, compiled, one .dalf each
<name>-<pkgid>/daml-prim-<id>.dalf              (30 dependency packages even in this tiny project)
<name>-<pkgid>/Bank/Sloppy.daml         the source code
<name>-<pkgid>/Bank/Sloppy.hi / .hie    GHC interface files (compiler/IDE only)
<name>-<pkgid>/data/<name>.conf         package database config for the compiler
```

`lfaudit manifest <dar>` lists all of it, with each package's id, LF version,
hash check and whether it is the main package, an SDK package or a third-party
dependency.

Points that matter for an audit:

* **Only the `.dalf` files are uploaded to and executed by the ledger.** The
  `.daml` sources in the DAR are a convenience copy. Nothing checks that they
  match the `.dalf`, so a review based only on the shipped source can be
  misled. Review the `.dalf` (or check that a build from the reviewed source
  produces the same package id).
* **The package id is the SHA-256 of the package bytes**, so it identifies the
  code exactly. If you audit package `d089cf…` and the ledger runs package
  `d089cf…`, it is the same code. Participants recompute the hash on upload; a
  modified `.dalf` gets a new id. `lfaudit` recomputes it too and reports
  `package-hash-mismatch` (test: `tampered_dalf_is_detected`).
* **All dependencies are included, compiled.** You can audit third-party
  libraries the same way, see exactly which versions are linked (Splice's
  `splice-amulet` DAR ships two different `daml-stdlib` builds, 3.4.11 and
  3.3.0), and spot packages compiled for LF `2.dev`, which production ledgers
  reject.

## 2. What exactly is in a `.dalf`

Three nested protobuf messages, defined in
[`proto/daml_lf.proto`](proto/daml_lf.proto) and
[`proto/daml_lf2.proto`](proto/daml_lf2.proto). The protos now live in the
[canton repo](https://github.com/digital-asset/canton/tree/main/community/daml-lf/archive/src/main/protobuf/com/digitalasset/daml/lf/archive);
the daml repo pulls them in from a Maven artifact (details in
[`proto/README.md`](proto/README.md)).

```text
.dalf = daml_lf.Archive {
    hash_function = SHA256
    hash          = "d089cfef…f8c4"            <- package id = hex(sha256(payload))
    payload       = bytes: daml_lf.ArchivePayload {
        minor     = "3"                        <- Daml-LF 2.3 ("dev" for 2.dev)
        patch     = 0
        daml_lf_2 = bytes: daml_lf_2.Package { <- the program
            metadata              { name, version, upgraded_package_id }
            package_imports       [ ids of every package referenced ]   (LF >= 2.3)
            modules [ Module {
                data_types  records / variants / enums (incl. one record per choice argument)
                values      every top-level definition, incl. compiler-generated ones
                templates   signatories, observers, precond (ensure), choices, interface instances
                interfaces  methods, view type, choices
                exceptions, synonyms
            } ]
            interned_strings      [ "SloppyIou", "this", "Duplicate", … ]   533 entries
            interned_dotted_names [ [i, j] -> "Bank.Sloppy" … ]             388
            interned_types        [ … ]                                     687
            interned_kinds        [ … ]                                       3
            interned_exprs        [ … ]                                    2415
        }
    }
}
```

`payload` and `daml_lf_2` are typed `bytes` on purpose: the hash is computed
over exact bytes (protobuf encoding is not canonical), and the inner package
can be decoded with a different recursion limit. (Daml-LF expressions nest
deeply. With `prost` you need the `no-recursion-limit` feature, or decoding
the stdlib fails.)

**Interning.** Almost nothing is stored inline. A template is
`{ tycon_interned_dname: 259, param_interned_str: 88, precond: {InternedExpr: 2343}, … }`
and a choice is `{ name_interned_str: 386, consuming: false, controllers: {InternedExpr: 2354}, … }`.
Resolving those indices gives `SloppyIou`, `this`, `Duplicate` and the
expression trees. `lfaudit raw <dar>` dumps the package in this raw form as
JSON; [`src/ctx.rs`](src/ctx.rs) undoes the interning.

**Name mangling.** Daml-LF identifiers may only use `[A-Za-z0-9_$]`, so
damlc mangles names: `$` becomes `$$` and any other character becomes
`$uXXXX`. The record selector `$sel:owner:Iou` is stored as
`$$sel$u003aowner$u003aIou`.

**Daml-LF 1** (Daml SDK 2.x, Canton 2.x) uses `daml_lf_1` in the same envelope.
Its proto is included for reference; the tool only decodes LF 2.

## 3. `.dalf` vs `dpm damlc inspect`

`damlc inspect` ([source](https://github.com/digital-asset/daml/blob/main/sdk/compiler/damlc/lib/DA/Cli/Damlc.hs))
does exactly this:

1. Decode `Archive`, then `ArchivePayload`, then `daml_lf_2.Package` into
   damlc's Haskell AST (`DA.Daml.LF.Proto3.DecodeV2`). This step resolves
   interning and unmangles names.
2. Pretty-print that AST (`DA.Daml.LF.Ast.Pretty`).

So the inspect output is the `.dalf` with nothing added and nothing semantic
removed. The differences from the raw protobuf are presentation only:

| raw protobuf | `damlc inspect` |
|---|---|
| interned indices | names, types, expressions inlined |
| mangled `$$sel$u003aowner…` | `$sel:owner:Iou` |
| `App { fun, args: [a, b] }`, `Abs { params: [x, y] }` | `f a b`, `\(x : T) (y : U). …`; nested lambdas, lets, foralls and `ubind`s are merged |
| `Cons { front: [a, b], tail }` | `cons @T a (cons @T b tail)` |
| `Expr.location` on any node | dropped at `--detail 0`, `@location(line:col-line:col)` at `--detail 1` (0-based lines) |
| optional choice fields | `observer Just (…)`, `authority Nothing` (Haskell `Maybe`) |
| `package_imports` | `imports Right {…}` (Haskell `Either`) |
| package ids on every cross-package reference | shown at detail ≥ 0, hidden at -1; -2 also hides types |

Other facts about `inspect` (from the captured `inspect-help.txt` and outputs):

* `damlc inspect x.dar` prints the main `.dalf` only; output is identical to
  inspecting that `.dalf`.
* **`damlc inspect --json` is not a JSON AST.** It prints the
  `ArchivePayload`: `{"Sum":{"daml_lf_2":"<base64>"},"minor":"3","patch":0}`.
  The base64 is the raw package bytes (test:
  `damlc_json_is_just_the_archive_payload`). For a structured dump use
  `lfaudit raw`.
* `damlc inspect-dar [--json]` lists the zip entries and the
  `name-version-id` of each package; it does not decode them.

`lfaudit inspect` re-implements step 1 and 2 in about 1,000 lines of Rust over
the prost-generated types ([`src/pretty.rs`](src/pretty.rs)). Line breaks
differ (Haskell's HughesPJ vs a Wadler printer), but the token stream is
identical to damlc's for every package we compared. That shows the
`.dalf` → inspect mapping is fully understood.

### What compilation does to your code

Reading compiled Daml takes some getting used to, because damlc 3.x
restructures it. From the sample (`samples/sdk-3.7.1/damlc-output/inspect-main.txt`):

```
template SloppyIou this where
  signatory Bank.Sloppy:$csignatory this
  observer Bank.Sloppy:$cobserver this
  ensure case Bank.Sloppy:$censure this of
           true -> true
           false -> throw @Bool @…:PreconditionFailed (…)
  non-consuming choice Duplicate (self : ContractId Bank.Sloppy:SloppyIou) (arg : Bank.Sloppy:Duplicate) : ContractId Bank.Sloppy:SloppyIou
    controller Bank.Sloppy:$$sc_SloppyIou_3 this arg
    observer Just (nil @Party)
    authority Nothing
    do Bank.Sloppy:$$sc_SloppyIou_5 self this arg
```

* **Comments and Daml syntax are gone.** `with`, `do`, record dot syntax and
  `this with owner = p` become `ubind`, `RecProj`, `RecUpd`.
* **Choice bodies, controllers, signatories and the `ensure` predicate are
  lifted into top-level values** (`$$sc_SloppyIou_5`, `$csignatory`,
  `$censure`). The template itself only holds calls, so any analysis has to
  follow value references.
* **An `ensure` clause always exists in compiled form.** Without one in the
  source, `$censure` is the constant `True`. The `case … throw
  PreconditionFailed` wrapper is generated either way.
* **Lambdas and `let`s interleave**: `\this. let ds1 = owner this in \arg. toParties ds1`.
* **Type classes become dictionary records**: `create this` is a call through
  `$fHasCreateSloppyIou`; `debug` and `partyFromText` are calls into
  `daml-stdlib`, where the `TRACE` and `TEXT_TO_PARTY` builtins live.
* **Every template gets an `Archive` choice**, controlled by the signatories.
* **Every choice argument is a record type** named after the choice
  (`record Merge = {other : ContractId SloppyIou}`).
* **Choice locations** are not set on `TemplateChoice` in SDK 3.7.1, and the
  lifted bodies carry none either. The choice argument record does keep its
  location (the `with` line of the choice). `lfaudit` uses that.

## 4. Using the compiled code for a security audit

`lfaudit check <dar>` works only on the decoded `.dalf`s. For each choice
of the main package it prints the controller and the ledger actions it can
reach (transitively through every called value, across all packages in the
DAR), then the findings:

```
Bank.Sloppy:SloppyIou/Merge  [consuming]  Bank/Sloppy.daml:34
  controller: \this. let ds1 = Bank.Sloppy:SloppyIou.owner this in \arg. DA.Internal.Template.Functions:$ctoParties ds1
  - create Bank.Sloppy:SloppyIou  [direct]
  - exercise Bank.Sloppy:SloppyIou/Archive  [direct]
  - fetch Bank.Sloppy:SloppyIou  [direct]

== findings ==
[High] nonconsuming-create :: Bank.Sloppy:SloppyIou/Duplicate (Bank/Sloppy.daml:20)
[High] flexible-controller :: Bank.Sloppy:SloppyIou/Redeem (Bank/Sloppy.daml:26)
[Medium] missing-ensure :: Bank.Sloppy:SloppyIou (Bank/Sloppy.daml:8)
[Medium] caller-supplied-contract-id :: Bank.Sloppy:SloppyIou/Merge (Bank/Sloppy.daml:34)
[Medium] dangerous-builtin :: Bank.Sloppy:SloppyIou/Reassign (Bank/Sloppy.daml:44)   TEXT_TO_PARTY via daml-stdlib:DA.Internal.LF:partyFromText
[Low] dangerous-builtin :: Bank.Sloppy:SloppyIou/Reassign (Bank/Sloppy.daml:44)      TRACE via daml-stdlib:DA.Internal.Prelude:debug
[Info] interface-choice :: Bank.Asset:Asset/GiveAway (Bank/Asset.daml:16)
```

All five planted bugs are found at the right source lines, and the
well-behaved `Iou` produces no findings. Every rule had to see through the
compiler's restructuring described above.

| rule | what it checks in the compiled code |
|---|---|
| `missing-ensure` | `precond` evaluates to the constant `True`, following `$censure` and the generated `case`/`throw` wrapper |
| `flexible-controller` | the `controllers` expression depends on the choice argument. Data flow is followed into lifted helpers parameter by parameter, so `$$sc_X_3 this arg` is only flagged if the helper actually uses `arg` |
| `nonconsuming-create` | a non-consuming choice can reach `create`: repeatable with the signatories' authority |
| `caller-supplied-contract-id` | the choice argument record has `ContractId` fields and the body fetches or archives that template; check it validates what it fetched |
| `dangerous-builtin` | reachable `TEXT_TO_PARTY`, `COERCE_CONTRACT_ID`, `EXTERNAL_CALL`, `TRACE`, with the first named function on the path |
| `interface-choice` | interface choices, whose behaviour depends on every implementer's methods |
| `package-hash-mismatch` | `sha256(payload) != hash`: the `.dalf` was modified |
| `dev-lf-version` | package compiled for LF `2.dev` |
| `duplicate-package-name` | the DAR links several packages with one name (multiple versions) |

`--json` gives machine-readable output, `--all` also audits non-SDK
dependencies, and `--fail-on high` sets the exit code for CI.

### Run on real code: Splice

The same tool on `splice-amulet-0.1.19.dar` (Canton Network's Amulet, from
[canton-network/splice](https://github.com/canton-network/splice/tree/main/daml/dars),
SDK 3.4.11, LF 2.1) runs in about 0.1 s and reports 18 flexible controllers,
23 non-consuming choices that create, 14 templates without `ensure`, 19
choices taking caller-supplied contract ids, `TRACE` reachable from
`splitAndBurn`/`executeTransfer`, and two `daml-stdlib` versions linked. Most of
these are by design: `AmuletRules` is a DSO-signed factory whose choices
(`AmuletRules_DevNet_Tap`, `AmuletRules_BuyMemberTraffic`, …) any named
party may exercise. Spot checks against the shipped source matched, e.g.
`FeaturedAppRight` (Amulet.daml:255) has no `ensure`. These rules map the attack surface for a
reviewer to work through; they do not decide what is a bug.

### Limits

* The effect analysis over-approximates: it follows every value a choice
  references, including type-class dictionaries, so a "may reach" can include
  unused methods. It does not yet follow `call_interface` to the implementing
  templates' methods, or `exercise` into the exercised choice's body.
* Rules are pattern-based and need judgement: `flexible-controller` and
  `nonconsuming-create` are often intended (factories, delegation).
* Only Daml-LF 2 is decoded (Daml SDK 3.x / Canton 3.x).
* Variable shadowing is not tracked in the data-flow check (it errs towards
  reporting).

## 5. From the DAR to a Quint model

`lfaudit check` says what a choice *may* do. `lfaudit quint` turns the compiled
choices into a [Quint](https://quint-lang.org) state machine. A model checker
can then search for a sequence of transactions that breaks a property you
write.

```
lfaudit quint samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar -o samples/quint/dar_audit_sample.qnt
```

**How it works.** Choice bodies are not translated statement by statement,
because damlc 3.x lifts them into `$$sc_…` helpers and type-class dictionaries
(section 3). Instead, a small **symbolic evaluator** runs the Daml-LF:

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

The generated module has:

* one record type and one `int -> T` contract map per template,
* a `create_T` action per template,
* one action per choice, with `self`, the submitting `actor` and every
  argument field chosen nondeterministically,
* `prev_…` copies of the maps and `lastActor` / `lastAction`, so a state
  invariant can talk about a single transaction.

**Types.** Payloads and choice arguments can use any serializable Daml type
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
| recursive types (such as `AnyValue`) | an opaque `str`: a choice that inspects one is not translated |

Pattern matches on symbolic values become `if` chains over Quint operators
(`size()`, `length()`, `match`), and `foldl`/`foldr` on a symbolic list become
Quint `foldl`. Nondeterministic arguments are drawn from small domains: lists
of up to 2 elements and maps of up to 1 entry.

Anything the evaluator can't model is listed at the top of the module as "not
translated". That covers contract keys, caught exceptions, text building,
numerics with more than 10 decimals and listing a map's keys
([#4](https://github.com/gyorgybalazsi/daml-lf-audit/issues/4)).
**The whole choice is then left out of the model.** Quint can't take a
dropped choice, so it can miss a violation that goes through one. A clean
result only covers the translated choices; always read the "not translated"
list.

**`--any-value`.** With this flag, a value the evaluator cannot compute (a
hash, text processing, a field of a recursive type such as `AnyValue`) no
longer drops the choice. It becomes a nondeterministic value of the right type
(`nondet any12 = PARTIES.oneOf()`), an unknown condition becomes a
nondeterministic boolean, and a `case` on an unknown value that decides which
update runs may take any of its alternatives. A list of signatories,
observers or controllers whose rest is unknown, even in only one branch of an
`if` (Splice reads extra executors from a metadata text this way), becomes the
known parties plus any non-empty set of parties; so does a list whose
translation fails for any other reason that is not a limit. Within the model's finite
domains (`PARTIES`, `AMOUNTS`, `NUMS`, `TIMES`, any contract id so far,
lists of at most 2 elements and maps of at most 1 entry) the model can then do
everything the ledger can, and possibly more, so Quint may report false
alarms there but no longer misses a violation that goes through such a value.
A violation that needs a value outside those domains (an amount of 7 when
`AMOUNTS` is `0, 10, 100`, a Text that is not a party name) is still missed;
widen the domains with `--parties` and `--amounts`. The header states the mode,
the affected actions are listed as "Approximated" at the top of the module,
and `--report` has `"any_value"` and `"approximated"`. Sorting or deduplicating a list of unknown length
(`DA.List.sort`, `dedup`, `unique` and their `By`/`On` forms) is treated the
same way: unrolling the sort would exhaust the evaluation budget, so its
result is an unknown value (a list of known length, up to 100 elements, is
sorted for real in both modes). A recursion over an unknown list never ends on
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

**Interfaces and other packages.** A choice that exercises, fetches or
creates through an interface is split into one path per modelled template that
implements it, and interface methods and views are evaluated in that
template's instance. Every interface choice a template implements also becomes
an action, `T.I.C` (in the sample, `Iou.Asset.GiveAway`). Templates from other
packages of the DAR are added to the model when a choice of the main package
uses them.

**`--with`: implementers from other DARs.** An interface's implementers live
in packages that depend on the interface's package, so the interface's own DAR
never contains them. Splice's token standard is built this way: the
`splice-api-token-*` packages declare interfaces, and `splice-amulet`
implements them. Without implementers, a choice that uses the interface is
dropped ("no modelled template implements …"), and so are the interface's own
choices ("no template in the model implements this interface"). `--with
other.dar` (repeatable, or comma-separated) loads further DARs. Their
templates join the model only as implementers of interfaces the model uses or
declares, and as templates those implementers' choices use. A package that is
already loaded is not loaded again. The header names the DARs given.

Three departures from the ledger come with it. Every DAR carries its own
copy of its dependencies, so the same implementer can arrive in several
versions of one package (Splice's DARs hold 18 versions of `splice-amulet`).
Smart contract upgrades make them one template, so only the highest version
of each implementer joins the model, and contracts created under an older
version are modelled with the newest code. An implementer built against a
different version of the interface's package does not implement that
interface at all, because an interface is identified by its exact package id
and is not upgraded; it contributes nothing, without a warning. And templates
are added in at most 8 rounds (a template's code can use further templates);
a template still missing after that drops the choice that uses it with
"is not modelled (import stopped after 8 rounds)". More implementers also
mean more paths, and a choice is dropped if any implementer's path cannot be
translated, so `--with` can drop a choice that was translated before. In the fixture `samples/iface`, `Wallet.Send` exercises
Token's `Transfer`, and Coin, its implementer, is in `lfaudit-impl-1.0.0.dar`;
Quint finds the owner moving a coin only with `--with`. Pass, in the same DAR,
implements Badge, an interface nothing uses, and joins the model for it
([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)).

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

**Properties** are hand-written in [`samples/quint/props.qnt`](samples/quint/props.qnt),
which imports the generated module, so regenerating doesn't touch them:

* `noMint…`: an issuer's total supply grows only in a transaction the issuer
  submitted.
* `noTheft…`: an owner's holdings of one issuer's IOUs shrink only when the
  owner or that issuer submitted the transaction.

`just quint` ([`scripts/quint.nu`](scripts/quint.nu)) regenerates the model, runs
the Quint simulator, prints each counterexample and checks every result against
this table. Fresh output goes to `target/quint/`. A captured run (text plus ITF
traces, Quint 0.35, TypeScript backend) is in `samples/quint/out/`:

| Property | Result | Shortest trace found |
|---|---|---|
| `noMintSloppyIou` | ❌ violated | bob issues 10 to bank → bank runs **Duplicate** → bob's supply is 20 |
| `noMintSloppyIouBesidesDuplicate` | ❌ violated | alice holds 10 from herself; bob issues alice an IOU for 0 → alice **Merges** her own IOU into bob's → bob's supply is 10 |
| `noTheftSloppyIou` | ✅ none found | 20,000 random runs of 5 steps |
| `noTheftSloppyIou` with `DISCLOSED = true` | ❌ violated | alice issues 100 to bank → bank **Reassigns** it to alice → bank, no longer a stakeholder but shown the contract, **Redeems** alice's IOU |
| `safeIou` (noMint + noTheft for `Iou`) | ✅ none found | 10,000 random runs of 8 steps |

The Merge attack is why `caller-supplied-contract-id` is flagged. The model
shows its real cost: the fetched `other` only needs *a* stakeholder among this
contract's issuer and owner, and archiving it only needs its issuer's
authority. So an owner can merge in an IOU from another issuer.

`noTheftSloppyIou` shows what visibility changes. On a Daml 3 (Canton 3)
ledger a party can only use contracts it is a stakeholder of, unless they are
explicitly disclosed to it, and then no theft turns up: the
parties who could take alice's IOU are its issuer and alice herself. Once
contracts are shared by explicit disclosure (`DISCLOSED = true`, which `just
quint` runs on a copy of the model), anyone who is shown alice's IOU can burn
it with `Redeem`, whose controller is a choice argument
(`flexible-controller`).

Limits:

* Choices the evaluator can't translate are dropped, so Quint may miss
  violations that go through them. `--any-value` approximates unknown values
  instead, but not choices that hit the evaluation budget or path limit. In the sample nothing is
  dropped; on Splice, see the coverage numbers in
  [#6](https://github.com/gyorgybalazsi/daml-lf-audit/issues/6).
* Where a choice walks a symbolic list (a recursive function or a fold whose
  step is an update), lists are unrolled up to 4 elements and longer ones are
  left out. Such actions are listed as "Bounded" at the top of the module.
* The simulator samples random runs, so "none found" is evidence, not proof.
  Symbolic checking with Apalache needs bounded integers ([#3](https://github.com/gyorgybalazsi/daml-lf-audit/issues/3)).
* Visibility follows a Daml 3 ledger: a submitter must be a stakeholder of
  every contract the transaction uses (the exercised one and any it fetches
  or exercises), except contracts created earlier in the same transaction.
  Contract ids in choice arguments range over all active contracts, but using
  one still needs that visibility. Set `DISCLOSED = true` to model explicit
  disclosure, where any party may use any contract
  ([#13](https://github.com/gyorgybalazsi/daml-lf-audit/issues/13)). Daml 2
  also lets a party use contracts *divulged* to it (seen as a witness of an
  earlier transaction), and submissions can carry `readAs` parties. Neither is
  modelled, so for a Daml 2 target, or one where parties read as others, use
  `DISCLOSED = true`.
* A translated choice can still be narrower than the Daml code: each
  transaction has one submitter, so a choice with several controllers only
  fires when they are the same party. `--multi-party` adds a second submitter
  (used by the vault benchmark).
* `Numeric` arithmetic is exact fixed point with Daml's half-even rounding
  ([#12](https://github.com/gyorgybalazsi/daml-lf-audit/issues/12)).
  Nondeterministic Numerics range over `--amounts`, which takes decimals:
  `--amounts 0,0.0000000001,1,100` lets Quint try a smallest-unit deposit, the
  starting point of rounding attacks. Int arguments take only the whole
  values.
* Daml's Int64 and Numeric overflow errors are not modelled (Quint ints are
  unbounded), so code that relies on an overflow to reject a transaction can
  look more permissive in the model. Integer division and `NUMERIC_TO_INT64`
  truncate towards zero through `truncDiv`, whatever the backend's `/` does
  with negatives.
* Evaluation is lazy: a value that would throw but is never used does not
  reject the transaction. The model then allows a little more than the
  ledger, which can only add false alarms.
* Replaying a counterexample on a real ledger is [#2](https://github.com/gyorgybalazsi/daml-lf-audit/issues/2).
* Proving properties of the arithmetic in Lean is [#1](https://github.com/gyorgybalazsi/daml-lf-audit/issues/1).

### Benchmark: a token vault with two planted bugs

Issue [#10](https://github.com/gyorgybalazsi/daml-lf-audit/issues/10) asks
whether the approach finds bugs that are not about minting or theft. The
benchmark is our own small vault, in [`daml/vault`](daml/vault): users deposit
tokens and get shares, and burn shares to get tokens back. It comes in three
variants:

| Variant | What it does |
|---|---|
| `Vault` (Correct) | Deposit and Withdraw archive the vault and recreate it with the new totals. Withdraw pays out a whole pool token when the payout equals it, and splits one otherwise. |
| `VaultNoArchive` | Deposit forgets `archive self`, so the old vault stays active next to the new one. |
| `VaultAlwaysSplit` | Withdraw always splits the pool token. Splitting needs `part < amount`, so paying out a whole token fails, and the last withdrawal can never succeed. |

The DAR was built with `dpm build` (SDK 3.7.1) and is checked in as
`samples/vault/lfaudit-vault-1.0.0.dar`. Deposit and Withdraw have two
controllers, the user and the operator, so the model is generated with
`--multi-party`, which gives every transaction a second submitter, `coActor`.
Without it the user and the operator would have to be the same party. The
user's own tokens would then be pool tokens too, the last withdrawal could be
split off a bigger token, and the AlwaysSplit bug would be hidden.

[`samples/vault/props.qnt`](samples/vault/props.qnt) gives each variant its own
start state (an empty vault run by bank; alice holds 100 USD, bob 10 USD) and
its own step (the vault's Deposit and Withdraw, plus splitting and merging
tokens). It has two properties:

* `singleVault`: there is never more than one vault.
* `neverEmptied`: no withdrawal ever empties the vault. This one is written to
  *fail*: a violation is a trace in which the depositors get everything back.

`just vault` ([`scripts/vault.nu`](scripts/vault.nu)) regenerates the model and
checks these results (2,000 random runs of up to 6 steps each):

| Variant | `singleVault` | `neverEmptied` |
|---|---|---|
| Correct | ✅ holds | ❌ violated: alice deposits 100 and withdraws 100, so the vault can be emptied |
| NoArchive | ❌ violated: after alice's first deposit there are two vaults | |
| AlwaysSplit | ✅ holds | ✅ holds: **the vault can never be emptied** |

Both bugs show up as a difference from the correct variant. NoArchive breaks a
safety property in one step. AlwaysSplit breaks no safety property at all. It
shows up as a *missing* behaviour: the full withdrawal that Correct can do is
never reachable.

### What can't be translated, and why the approach still holds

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
  ([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)), and to
  230 ([#33](https://github.com/gyorgybalazsi/daml-lf-audit/issues/33)).
* **What is left can be approximated soundly.** The two modes fail in
  opposite directions. By default a choice the evaluator cannot fully compute
  (a hash, a sort of a list of unknown length) is dropped, and a walk over a
  symbolic list is cut after 4 elements. Everything Quint then reports is
  something the real code can do, so there are no false alarms, but the model
  does strictly less than the ledger: a property can hold only because the
  choice that would break it was dropped. Both are listed at the top of the
  module. With `--any-value` the value the evaluator cannot compute is
  replaced by any value of its type instead. Within the model's finite
  domains the model can then do at least everything the ledger can, so Quint
  cannot miss a violation that goes through such a value. In exchange it may
  report violations the real code cannot produce, because the real hash or
  sort would never give that value. So the default suits confirming a
  finding, and `--any-value` suits asking whether a contract is safe.
  Choices that hit a limit of the translation (evaluation budget, too many
  paths) are still dropped in both modes, and so, for now, are values of a
  recursive data type
  ([#24](https://github.com/gyorgybalazsi/daml-lf-audit/issues/24)) and an
  `if` whose branch fails inside an expression
  ([#25](https://github.com/gyorgybalazsi/daml-lf-audit/issues/25)).
* **Lean covers the rest exactly.** Lean handles recursion and higher-order
  functions natively, so a choice that Quint can only approximate, or a false
  alarm, can be settled with a proof
  ([#1](https://github.com/gyorgybalazsi/daml-lf-audit/issues/1)).

The real risk is practical rather than fundamental: in code that works
heavily on lists, the approximation could produce too many false alarms to be
useful. The Splice measurements will show how often that happens.

### The plan from 230 to all 355 Splice choices

With `--any-value`, and every other Splice DAR given with `--with`, 125 of
Splice's 355 business choices are still dropped. An interface choice of an
interface package counts as translated when at least one implementer's copy
of it is; the model then has those copies only, not every implementer's.
Each reason has an issue:

| Business choices | Why they are dropped | Plan |
|---|---|---|
| 56 | More than 64 paths: each `if` or `case` that changes the updates forks a path, so sequential branches multiply | Merge paths with the same updates, or split the choice ([#27](https://github.com/gyorgybalazsi/daml-lf-audit/issues/27)) |
| 21 | The evaluator's step budget runs out, mostly in `DA.Map` code and long lambdas | Summarise the expensive functions ([#34](https://github.com/gyorgybalazsi/daml-lf-audit/issues/34)) |
| 20 | A value of the recursive type `AnyValue` | Approximate it with a placeholder ([#24](https://github.com/gyorgybalazsi/daml-lf-audit/issues/24)) |
| 3 | `if c then x else error ...` inside an expression | Translate exactly, as a guard on `c` ([#25](https://github.com/gyorgybalazsi/daml-lf-audit/issues/25)) |
| 23 | Smaller gaps: expressions too large, templates whose payload is not a record, comparing text, and one suspected evaluator bug | Fix each or split it out ([#29](https://github.com/gyorgybalazsi/daml-lf-audit/issues/29)) |
| 2 | An interface no Splice DAR implements (`splice-api-token-burn-mint-v1`) | None: there is nothing to model |

Reading implementers from other DARs
([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)) unblocked 64
choices, but most of them then met the next limit: it added 21, and lost 2
that were translated before (`WalletAppInstall_TransferInstruction_Reject` and
`_Withdraw` in `splice-wallet`, now dropped for `AnyValue` in a newly loaded
implementer), a net 19. Stopping recursion over unknown lists
([#28](https://github.com/gyorgybalazsi/daml-lf-audit/issues/28)) took 16
choices off the budget, but all 16 then met the next gap (13 in #33, 3 in
#29), so the count stayed at 229. Party lists with an unknown branch
([#33](https://github.com/gyorgybalazsi/daml-lf-audit/issues/33), Splice's
extra executors read from metadata) then took 13 off the list: one is
translated, and the other 12 meet the next gap, which also reorders the
reasons of a few others, so the count is 230. Paths and budget are now 77 of the 125, so they decide
how far coverage gets. They are limits of the translator itself, so
fixing them helps both modes. Interface choices (48 of 101 translated) and
archives have the same reasons, with `AnyValue` the largest group among
interface choices (23).

## 6. Diagrams of the model and its counterexamples

`lfaudit` draws two kinds of [Mermaid](https://mermaid.js.org) diagram, as
Markdown that GitHub, Obsidian and most Markdown viewers render
([#41](https://github.com/gyorgybalazsi/daml-lf-audit/issues/41)):

* **`lfaudit diagram <dar>`: the contract lifecycle.** A flowchart of the
  main package: one box per template (with its signatories and observers),
  per interface, and per choice (with its controllers). Every arrow starts
  at a choice: a thick `consumes` arrow to the template whose contract it
  consumes, a dotted `non-consuming` one to the template whose contract it
  leaves active, and arrows for what it creates, exercises, archives and
  fetches, directly or through any function it calls (the same effects
  `lfaudit check` lists). Each box is coloured by what `lfaudit quint` does
  with it under the same options (`--multi-party`, `--any-value`, `--with`):
  green in the model, yellow in the model with unknown values, red and dashed
  left out, so the model checker never runs it. A table under the diagram
  gives each left-out choice's reason.
* **`lfaudit trace <itf.json> [--dar <dar>]`: one Quint run.** A sequence
  diagram of an ITF trace (the JSON trace `quint run --out-itf` writes): each
  step is a transaction from its submitters to the ledger, with a note of the
  contracts it archived (`−`) and created (`+`). With `--dar`, Numeric fields
  show as decimals instead of the model's fixed-point ints, and
  `--violation <property>` marks the state that breaks the property.

The lifecycle is a flowchart, not a Mermaid state diagram: a state diagram
moves one thing from one state to one state, so it cannot draw `Split`, which
consumes one IOU and creates two, or `Duplicate`, which keeps its IOU and
creates another, which is the bug.

`just diagrams` ([`scripts/diagrams.nu`](scripts/diagrams.nu)) writes the
lifecycle of every sample DAR and a sequence diagram of every checked-in
counterexample to [`samples/diagrams/`](samples/diagrams), and of every
counterexample `just quint` and `just vault` left in `target/` to
`target/diagrams/`. The tests fail when the checked-in diagrams differ from
what the tool writes. The lifecycles:
[sample](samples/diagrams/sample.md), [vault](samples/diagrams/vault.md),
[interfaces](samples/diagrams/iface.md), and the approximation fixture
[without](samples/diagrams/approx.md) and
[with `--any-value`](samples/diagrams/approx-any-value.md), which shows
left-out choices.

The redemption by a party that was only shown the contract (section 5), as
`lfaudit trace` draws it:

```mermaid
sequenceDiagram
  participant P1 as alice
  participant P2 as bank
  participant L as Ledger
  Note over P1,L: start: no contracts
  P1->>L: 1. create SloppyIou
  Note over L: + SloppyIou #35;0 {issuer: alice, owner: bank, amount: 100}
  P2->>L: 2. SloppyIou.Reassign
  Note over L: − SloppyIou #35;0 {issuer: alice, owner: bank, amount: 100}<br/>+ SloppyIou #35;1 {issuer: alice, owner: alice, amount: 100}
  rect rgb(253, 231, 233)
  P2->>L: 3. SloppyIou.Redeem
  Note over L: − SloppyIou #35;1 {issuer: alice, owner: alice, amount: 100}
  Note over P1,L: ❌ noTheftSloppyIou is violated in this state
  end
```

What the diagrams leave out:

* **Parties are read, not computed.** A box names the payload fields
  (`owner`), choice argument fields (`arg.actor`), interface view fields
  (`view.holder`) and interface methods (`getOwner(this)`) its party
  expression reads. When the expression does anything else, such as a
  literal, a function call or a field of another contract, the label adds
  `computed` (the approximation fixture's `Club` shows `observer: members,
  computed`, because it observes a function of `members`). `lfaudit check`
  prints the full expression.
* **Pre- and post-consuming choices** are non-consuming choices that archive
  their own contract, as Daml-LF compiles them: a dotted `non-consuming`
  arrow and an `archives` arrow to the same template. A `lookupByKey` shows as `looks up`, because it
  also succeeds when no contract has the key.
* **Arrows say what a choice can do, not when.** They come from every
  `create`, `exercise` and `fetch` reachable in the choice body, whatever
  branch it sits in. The Quint model holds the conditions.
* **Every template's `Archive` choice** is left out of the drawing.
* **Large packages do not fit yet.** Mermaid refuses a diagram past its size
  limits (by default 500 edges and 50,000 characters), so a package with a
  few hundred choices needs splitting
  ([#42](https://github.com/gyorgybalazsi/daml-lf-audit/issues/42)).

## 7. Reproducing the sample

On a machine with `dpm` (SDK 3.7.1):

```
cd daml/sample
dpm build                         # -> .daml/dist/dar-audit-sample-1.0.0.dar (LF 2.3)
dpm build --target=2.dev          # LF 2.dev variant (flag works though not in --help)
dpm damlc inspect .daml/dist/dar-audit-sample-1.0.0.dar
dpm damlc inspect --detail 1 …    # with source locations
dpm damlc inspect --json …        # ArchivePayload with base64 package bytes
dpm damlc inspect-dar --json …
```

`daml.yaml` has `build-options: [-Wno-upgrade-interfaces]`: SDK 3.7.1 rejects
an interface and its implementation in the same package by default (an
upgradeability rule), and the sample keeps both together to stay small.

Package ids are deterministic for a given SDK and source. The committed build
is `d089cfefa76e6092bf0308ff30fb4ae04f3f2ba0c586b3356173899332f4f8c4`
(LF 2.3) and `aeed531e…9737` (LF 2.dev).

## Tool reference

```
lfaudit manifest <dar|dalf>                      zip entries, manifest, packages + hash check
lfaudit inspect  <dar|dalf> [--package NAME|ID] [--detail -2..1] [--width N]
lfaudit raw      <dar|dalf> [--package NAME|ID] [--envelope]
lfaudit check    <dar|dalf> [--all] [--json] [--fail-on SEVERITY]
lfaudit quint    <dar|dalf> [--parties a,b,c] [--amounts 0,10,100] [--multi-party] [--any-value] [--with DAR,...] [--report] [-o FILE]
lfaudit diagram  <dar|dalf> [the same model options as quint] [-o FILE]
lfaudit trace    <itf.json> [--dar DAR] [--with DAR,...] [--violation PROPERTY] [--title TEXT] [-o FILE]
```

The protos are compiled at build time by [`protox`](https://crates.io/crates/protox)
(pure Rust), so no `protoc` install is needed.

## License

Apache-2.0 ([LICENSE](LICENSE)). The Daml-LF protos and the Daml standard
library inside the sample DARs are Digital Asset's, under the same license;
see [NOTICE](NOTICE).
