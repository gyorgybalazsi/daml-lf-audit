# Properties and results

The properties are hand-written in [`samples/quint/props.qnt`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/quint/props.qnt),
which imports the generated module, so regenerating doesn't touch them:

* `noMint…`: an issuer's total supply grows only in a transaction the issuer
  submitted.
* `noTheft…`: an owner's holdings of one issuer's IOUs shrink only when the
  owner or that issuer submitted the transaction.

`just quint` ([`scripts/quint.nu`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/scripts/quint.nu)) regenerates the model, runs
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

## Limits

* Choices the evaluator can't translate are dropped, so Quint may miss
  violations that go through them. `--any-value` approximates unknown values
  instead, but not choices that hit the evaluation budget or path limit. In the sample nothing is
  dropped; on Splice, see the coverage numbers in
  [#6](https://github.com/gyorgybalazsi/daml-lf-audit/issues/6).
* Where a choice walks a symbolic list (a recursive function or a fold whose
  step is an update) and the walk is not written as a Quint fold
  ([Loops as folds](translation.md#loops-as-folds)), lists are unrolled up to
  4 elements (or `--max-list N`, see
  [Command line](../reference/command-line.md)) and longer ones are left
  out. Such actions are listed as "Bounded" at the top of the module, and so
  is every action whose choice argument or create payload holds a list, since
  such an argument is picked from lists of at most 2 elements (or N).
* The simulator samples random runs, so "none found" is evidence, not proof.
  `just veil` model checks the same properties up to 3 contract ids and
  proves `safeIou` in Lean for every reachable state
  ([Proofs with Veil and Lean](veil.md)). Symbolic checking with Apalache
  needs bounded integers ([#3](https://github.com/gyorgybalazsi/daml-lf-audit/issues/3)).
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
* `lfaudit lean` proves conservation and stored ranges for one choice in Lean ([Theorems about one choice](lean.md)); overflow inside a computation is [#3](https://github.com/gyorgybalazsi/daml-lf-audit/issues/3).
