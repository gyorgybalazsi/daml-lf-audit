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
* **`src/`**: `dar-audit`, a Rust tool built directly on the Daml-LF protos. It
  - decodes DARs and `.dalf`s and checks every package hash,
  - re-implements `damlc inspect`; its output is **token-for-token identical**
    to damlc's (checked on the sample package at detail levels 0 and 1, on an
    LF 2.dev build, and on the whole 110k-token `daml-stdlib`),
  - runs security checks on the compiled code, with no access to source.
* **`samples/sdk-3.7.1`**: the DAR built with Daml SDK 3.7.1 (`dpm` 1.1.1) and
  the real `damlc inspect` / `inspect-dar` output captured on the same machine,
  used by the tests.

```
cargo test                                   # 10 end-to-end tests
cargo run --release -- audit samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar
```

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

`dar-audit manifest <dar>` lists all of it, with each package's id, LF version,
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
  modified `.dalf` gets a new id. `dar-audit` recomputes it too and reports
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
expression trees. `dar-audit raw <dar>` dumps the package in this raw form as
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
  `dar-audit raw`.
* `damlc inspect-dar [--json]` lists the zip entries and the
  `name-version-id` of each package; it does not decode them.

`dar-audit inspect` re-implements step 1 and 2 in about 1,000 lines of Rust over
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
  location (the `with` line of the choice). `dar-audit` uses that.

## 4. Using the compiled code for a security audit

`dar-audit audit <dar>` works only on the decoded `.dalf`s. For each choice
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
[hyperledger-labs/splice](https://github.com/hyperledger-labs/splice/tree/main/daml/dars),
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

## 5. Reproducing the sample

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
dar-audit manifest <dar|dalf>                      zip entries, manifest, packages + hash check
dar-audit inspect  <dar|dalf> [--package NAME|ID] [--detail -2..1] [--width N]
dar-audit raw      <dar|dalf> [--package NAME|ID] [--envelope]
dar-audit audit    <dar|dalf> [--all] [--json] [--fail-on SEVERITY]
```

The protos are compiled at build time by [`protox`](https://crates.io/crates/protox)
(pure Rust), so no `protoc` install is needed.
