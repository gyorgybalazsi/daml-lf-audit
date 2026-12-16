# Security checks on the compiled code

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
compiler's restructuring described in
[What compilation does to your code](../daml-lf/inspect.md#what-compilation-does-to-your-code).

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

## Run on real code: Splice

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

## Limits

* The effect analysis over-approximates: it follows every value a choice
  references, including type-class dictionaries, so a "may reach" can include
  unused methods. It does not yet follow `call_interface` to the implementing
  templates' methods, or `exercise` into the exercised choice's body.
* Rules are pattern-based and need judgement: `flexible-controller` and
  `nonconsuming-create` are often intended (factories, delegation).
* Only Daml-LF 2 is decoded (Daml SDK 3.x / Canton 3.x).
* Variable shadowing is not tracked in the data-flow check (it errs towards
  reporting).
