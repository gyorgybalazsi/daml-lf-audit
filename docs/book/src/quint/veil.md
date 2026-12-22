# Proofs with Veil and Lean

The simulator in [Properties and results](properties.md) samples random runs,
so a property it does not break is only evidence. Quint's Veil backend
(`quint verify --backend veil`, Quint 0.35) adds two stronger checks of the
same model and the same properties:

* **Model checking**: Veil's compiled checker visits every reachable state up
  to a bound, here 3 contract ids.
* **A Lean proof**: a theorem, checked by Lean's kernel, that a property holds
  in every reachable state, for any number of steps and contracts.

Veil works by embedding, not by translating. A Lean file names the Quint spec
with `quint_module "props.qnt"`, and Lean reads the spec again at every check,
so there is no second copy of the model that could drift from it. Quint's
types become Lean types, its definitions become Lean definitions, and every
Quint builtin has a Lean definition in Quint's `Builtins.lean`. The background
is in [Quint and Lean](https://quint.sh/posts/quint-and-lean).

`just veil` ([`scripts/veil.nu`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/scripts/veil.nu))
runs every check below on the checked-in model
[`samples/quint/dar_audit_sample.qnt`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/quint/dar_audit_sample.qnt)
and compares each result with this table. It takes about 6 minutes, once Veil
is set up. CI does not run it yet
([#128](https://github.com/gyorgybalazsi/daml-lf-audit/issues/128)).

| Check | Result | Holds for |
|---|---|---|
| `safeIou` and `noTheftSloppyIou`, model checking | no violation, 4,284,055 states | every execution up to 3 contract ids |
| `noMintSloppyIou`, model checking | ❌ violated: alice issues bob 100 → bob runs **Duplicate** | |
| `noMintSloppyIouBesidesDuplicate`, model checking | ❌ violated: alice issues bob 0, bob issues alice 100 → bob **Merges** alice's IOU into his | |
| `noTheftSloppyIou` with `DISCLOSED = true`, model checking | ❌ violated: alice issues bob 100 → bank **Redeems** it | |
| `safeIou`, Lean proof | **proved** | every reachable state, any number of steps |

The model-checking bound is the instance
[`samples/quint/bounded.qnt`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/quint/bounded.qnt):
a state constraint (a condition that stops Veil from exploring a state further)
`nextCid <= 3`. Without a bound the state space is infinite, since every
create takes a new contract id. The three violations are the ones the
simulator finds, each reached in the fewest steps.

## The proof of `safeIou`

[`samples/quint/props_proofs.lean`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/quint/props_proofs.lean)
proves `holds% safeIou`: no mint and no theft for `Iou` in every reachable
state. Lean's kernel checks it on Lean's standard axioms (`propext`,
`Classical.choice`, `Quot.sound`), with no SMT solver and no `sorry`. The check
is

```sh
cd samples/quint
quint verify props.qnt --backend veil --main props --proofs props_proofs.lean --invariants safeIou
```

The proof goes over the steps that Veil's `#gen_steps` states: one case for
each action of the model. It shows that every initial state has a property
`Inv` and that every step keeps it. `Inv` is `safeIou` for every party, not
only the three in `PARTIES`, together with one more fact: every `Iou`
contract id is below `nextCid`. That fact is what makes the property
inductive (true after a step whenever it was true before), because it means a
new contract never lands on the id of an existing one and overwrites it.

`supply` and `heldFrom` in `props.qnt` fold over the keys of a map. The proof
first shows that such a fold is a sum, whatever order the set stores its
elements in, and then that creating a contract adds its term to the sum and
archiving one takes its term away. With that, each step is arithmetic:

* `Iou.Transfer` and `Iou.Asset.GiveAway` move an amount between owners
  under the same issuer, so no supply changes, and the old owner, whose
  holdings shrink, is the controller who submitted it.
* `Iou.Split` replaces an amount `a` with `s` and `a - s`, so supply stays
  the same, and both new contracts keep the owner, who submitted it.
* `Iou.Archive` and `Iou.Asset.Archive` take an amount away, and the issuer,
  their controller, submitted it.
* A create of an `Iou` needs the issuer's authority and only adds.
* Every `SloppyIou` action leaves the `Iou` contracts alone.

The proof is about the model, and it uses the model's guards: the controller
checks (`owner` for `Transfer` and `Split`, `issuer` for `Archive`), the
signatory check on create, and `Split`'s amount arithmetic. A change to any
of these that breaks the property breaks the proof. One sabotage row was run:
changing `Split`'s second contract to keep the full amount (`amount:
x11.amount` instead of `x11.amount - a_splitAmount`) makes the check fail
with `safeIou is not proved`.

## What the result relies on

* **Model checking** relies on the embedding of Quint in Lean, Veil's model
  checker, and the Lean and C compilers that build it, and covers only
  executions up to 3 contract ids with the three parties and amounts of the
  model.
* **The Lean proof** relies on the embedding and Veil's definitions, and Lean's
  kernel checks every step of it. Quint's parser and typechecker read the spec
  first.
* Both are about the generated model, so everything the model leaves out
  ([Properties and results](properties.md#limits)) is left out here too: one
  submitter per transaction, Int and Numeric overflow (Quint ints are
  unbounded, [#3](https://github.com/gyorgybalazsi/daml-lf-audit/issues/3)),
  and anything a dropped choice would do. In the sample no choice is dropped.
* The Quint team calls the Veil backend early-stage.

## What Veil refuses

Veil's SMT-based checks (`--inductive-invariant`, which proves an invariant
inductive with an SMT solver, `--synthesize-invariant` and `--symbolic`)
refuse the generated model before they look at any property:

```
quint_module: an uncertified fold dependency keys is not supported
```

The generator archives a contract with
`m.keys().exclude(Set(self)).mapBy(k => m.get(k))`, and `mapBy` is a fold over
a set that the SMT encoding does not know to be finite. `props.qnt`'s `supply`
and `heldFrom` fold over `keys()` too. Every model with a consuming choice is
refused, so those checks cannot run on a generated model today
([#127](https://github.com/gyorgybalazsi/daml-lf-audit/issues/127)). Model
checking and the Lean proof over the steps accept the model as it is.

## Setting up Veil

`just veil` runs `quint veil install` when `quint veil status` does not say
`ready`. It downloads `elan` and a Lean toolchain, and Lake then fetches and
builds Veil and its dependencies, about 10 minutes, once.

In the cloud sandbox the proxy refuses elan's toolchain host,
`release.lean-lang.org`, so install the toolchain from GitHub's release first.
The version is the one in the Veil workspace's `lean-toolchain`
(`leanprover/lean4:v4.35.0` for Quint 0.35):

```sh
curl -sSLO https://github.com/leanprover/lean4/releases/download/v4.35.0/lean-4.35.0-linux.tar.zst
pip install zstandard   # the sandbox has no zstd binary
python3 -c "import zstandard; zstandard.ZstdDecompressor().copy_stream(open('lean-4.35.0-linux.tar.zst','rb'), open('lean.tar','wb'))"
tar xf lean.tar
ELAN_HOME=~/.quint/veil/elan ~/.quint/veil/elan/bin/elan toolchain link leanprover/lean4:v4.35.0 "$PWD/lean-4.35.0-linux"
quint veil install
```

`elan` itself is in `~/.quint/veil/elan` after the first, failed `quint veil
install`. Run `quint` through Bun as `just` does (`bun --bun $(bun pm bin -g)/quint`).
