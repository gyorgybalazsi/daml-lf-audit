# Diagrams of the model and its counterexamples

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

`just diagrams` ([`scripts/diagrams.nu`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/scripts/diagrams.nu)) writes the
lifecycle of every sample DAR and a sequence diagram of every checked-in
counterexample to [`samples/diagrams/`](https://github.com/gyorgybalazsi/daml-lf-audit/tree/main/samples/diagrams), and of every
counterexample `just quint` and `just vault` left in `target/` to
`target/diagrams/`. The tests fail when the checked-in diagrams differ from
what the tool writes. The lifecycles:
[sample](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/diagrams/sample.md), [vault](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/diagrams/vault.md),
[interfaces](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/diagrams/iface.md), and the approximation fixture
[without](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/diagrams/approx.md) and
[with `--any-value`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/diagrams/approx-any-value.md), which shows
left-out choices.

The sample package, as `lfaudit diagram` draws it:

```mermaid
flowchart LR
  classDef modelled fill:#e6f4ea,stroke:#1e7b34,color:#000
  classDef approx fill:#fff4ce,stroke:#a67c00,color:#000
  classDef dropped fill:#fde7e9,stroke:#b3261e,stroke-dasharray:5 3,color:#000
  classDef iface fill:#eef2ff,stroke:#3b4cca,color:#000
  classDef external fill:#f4f4f4,stroke:#888,stroke-dasharray:2 2,color:#000
  subgraph M_Bank_Asset["Bank.Asset"]
    I9{{"<b>Asset</b><br/>interface"}}:::iface
    C10(["GiveAway<br/>controller: view.holder"]):::modelled
  end
  subgraph M_Bank_Iou["Bank.Iou"]
    T1["<b>Iou</b><br/>signatory: issuer<br/>observer: owner"]:::modelled
    C2(["Transfer<br/>controller: owner"]):::modelled
    C3(["Split<br/>controller: owner"]):::modelled
  end
  subgraph M_Bank_Sloppy["Bank.Sloppy"]
    T4["<b>SloppyIou</b><br/>signatory: issuer<br/>observer: owner"]:::modelled
    C5(["Duplicate<br/>controller: owner"]):::modelled
    C6(["Redeem<br/>controller: arg.actor"]):::modelled
    C7(["Merge<br/>controller: owner"]):::modelled
    C8(["Reassign<br/>controller: owner"]):::modelled
  end
  C2 ==>|consumes| T1
  C3 ==>|consumes| T1
  C5 -.->|non-consuming| T4
  C6 ==>|consumes| T4
  C7 ==>|consumes| T4
  C8 ==>|consumes| T4
  C10 ==>|consumes| I9
  T1 -. implements .-> I9
  C2 -->|creates| T1
  C3 -->|creates| T1
  C5 -->|creates| T4
  C7 -->|creates| T4
  C7 -->|archives| T4
  C7 -.->|fetches| T4
  C8 -->|creates| T4
  C10 -->|creates| I9
```

The redemption by a party that was only shown the contract (see
[Properties and results](properties.md)), as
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
