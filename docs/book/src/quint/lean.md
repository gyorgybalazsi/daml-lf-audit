# Theorems about one choice

[Proofs with Veil and Lean](veil.md) proves a hand-written property about the
whole ledger. `lfaudit lean` writes the standard questions about one choice
as Lean theorems, tries to prove each one, and says which Lean accepted:

```sh
lfaudit lean samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar Iou.Split --by issuer --out target/lean --check <Veil workspace>
```

It works through the Quint model, not through a second translation of
Daml-LF ([design](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/docs/design/125-lean.md)).
It runs `lfaudit quint` on the DAR (with `--any-value`, `--multi-party`,
`--with` and `--max-list` as there) and writes into `--out`:

* **`<module>.qnt`**, the model, with one change: the domains `PARTIES`,
  `AMOUNTS`, `NUMS`, `TIMES` and `DISCLOSED` are Quint `const`s instead of
  `pure val`s. Veil makes each `const` that the model uses a parameter of
  every theorem, so a theorem holds for every set of parties and every choice
  argument, not only for the `--amounts` values the simulator draws from.
* **`<Action>.lean`** (`Iou_Split.lean`), which embeds that model with Veil's
  `quint_module`, a small library of sum lemmas, and the theorems below, each
  with a proof attempt and a `#print axioms` line.

With `--check DIR` it runs `lake env lean` on the file in the Veil workspace
`DIR` (the path `quint veil status` prints) and prints each theorem as
`proved` or `open`, with Lean's output in `<Action>.out`. A theorem is proved
when its `#print axioms` line lists only Lean's standard axioms (`propext`,
`Classical.choice`, `Quot.sound`); a failed proof shows up there as
`sorryAx`. **Open is not false**: Lean does not look for a counterexample.
Veil's model checker or the simulator does that.

## The theorems

For a choice `T.C` of a template `T`:

* **`ids_below`**: every contract id is below `nextCid` in every reachable
  state, so a create never overwrites a contract. The conservation proofs use
  it.
* **`<Action>_conserves_<U>_<field>`**, for every template `U` with the field:
  a step of the choice from a reachable state keeps the sum of `field` over
  the contracts of `U`. The field is `--conserve`, by default `T`'s only
  Numeric field. When `T` has none or several and no `--conserve` is given,
  no conservation theorem is written, and a note says why. The sum is per
  template: a choice that turns an `Iou` into a `SloppyIou` of the same
  amount keeps neither sum.
* **`..._by_<by>`**, with `--by`: the same sum, for each value of a Party or
  Text field such as `issuer`.
* **`<Action>_in_range`**: if every top-level Numeric and Int field of every
  contract is in its Daml range before the step, it is after the step. A
  number inside a list, record, optional or map is not range-checked, and a
  note names every field that is not a top-level number, Party or Text. Int64 is
  `[-2^63, 2^63)`. `Numeric n` holds 38 digits, so `|x| < 10^(38-n)`, which
  for the model's fixed point at scale 10 is `|model int| < 10^(48-n)`.

Each theorem is about the choice's case of the model's step only. The step
case is picked by its constructor name, and its first line,
`guard_hyp ha : "Iou.Split" = "Iou.Split"`, fails unless the theorem's
`lastAction` is the one that case sets. Without it, a theorem with a
misspelled action name would hold for no step at all and be proved whatever
it said.

The notes (a Bounded or approximated choice, a template left out, a field
not range-checked) go to stderr and into a comment at the top of the Lean
file. `lfaudit lean` refuses a model that orders or splits text through
its table of literal strings (`STR_RANK`, `STR_SPLIT`, `STR_CHARS`): under
Veil a lookup of a party outside the table gives a default where the
simulator stops (and `strSplit` gives "no split" in both), so with
`PARTIES` a parameter the model would take one branch of each such
comparison or split.

## Results on the sample

`just lean` ([`scripts/lean.nu`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/scripts/lean.nu))
writes and checks the theorems for two choices with `--by issuer`, and
compares each verdict with this table. It takes about 2 minutes once Veil is
set up (`just veil-setup`), and CI does not run it yet
([#128](https://github.com/gyorgybalazsi/daml-lf-audit/issues/128)). The
files it checks are in
[`samples/lean/`](https://github.com/gyorgybalazsi/daml-lf-audit/tree/main/samples/lean),
which a test keeps equal to what `lfaudit lean` writes.

| Theorem | `Iou.Split` | `SloppyIou.Merge` |
|---|---|---|
| `ids_below` | proved | proved |
| total `Iou.amount` kept | proved | proved |
| `Iou.amount` per issuer kept | proved | proved |
| total `SloppyIou.amount` kept | proved | proved |
| `SloppyIou.amount` per issuer kept | proved | **open** |
| stored numbers stay in range | proved | **open** |

Both open theorems are false. `SloppyIou.Merge` adds the amount of a contract
from any issuer to the merger's own, which is the mint that Veil's model
checker finds ([Proofs with Veil and Lean](veil.md)). And two amounts that
are each in range can add up past it: Daml would abort that transaction, but
the model's integers are unbounded, so the model stores the sum
([#3](https://github.com/gyorgybalazsi/daml-lf-audit/issues/3)).

## Limits

* **Overflow inside a computation is not checked.** Only what a choice
  stores is range-checked: Quint integers are unbounded, so an intermediate
  value that leaves the range and comes back is not seen until #3 adds range
  checks to the model.
* **No rounding theorem yet.** #125 asked for "rounding loss at most one
  unit"; it is not generated
  ([#132](https://github.com/gyorgybalazsi/daml-lf-audit/issues/132)).
* **Only what the model holds.** A choice the model drops gets no theorems
  (`lfaudit quint`'s "Not translated" list). For a choice listed as Bounded,
  or with approximated values under `--any-value`, `lfaudit lean` prints a
  note: the theorems cover only the paths the model keeps, and every value an
  approximation could take.
* **One submitter.** Without `--multi-party`, a choice with several
  controllers fires in the model only when they are the same party, and its
  theorems cover only that case.
* **Top-level exercises only.** A theorem is about the choice exercised by a
  submitter, as the model's action is; the same choice exercised inside
  another choice is part of that other action.
* **A choice that can never fire gets every theorem proved.** Nothing checks
  that the choice's step is possible; the simulator or Veil's model checker
  shows that it is.
* **The proof attempt is one tactic**, `grind` with the sum lemmas. A
  theorem it cannot prove is open even when true; drafting proofs for those
  is [#126](https://github.com/gyorgybalazsi/daml-lf-audit/issues/126).
* **Larger models.** Veil elaborates the whole model before any theorem. On
  the vault (`Vault.Vault_Deposit --conserve deposited`), Lean loads the
  model in about 4.5 minutes but proves nothing, `ids_below` included: one
  `grind` closes none of them. With `--multi-party`, the vault
  model does not load at all (a Lean heartbeat timeout).
