# Benchmark: a token vault with two planted bugs

Issue [#10](https://github.com/gyorgybalazsi/daml-lf-audit/issues/10) asks
whether the approach finds bugs that are not about minting or theft. The
benchmark is our own small vault, in [`daml/vault`](https://github.com/gyorgybalazsi/daml-lf-audit/tree/main/daml/vault): users deposit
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

[`samples/vault/props.qnt`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/vault/props.qnt) gives each variant its own
start state (an empty vault run by bank; alice holds 100 USD, bob 10 USD) and
its own step (the vault's Deposit and Withdraw, plus splitting and merging
tokens). It has two properties:

* `singleVault`: there is never more than one vault.
* `neverEmptied`: no withdrawal ever empties the vault. This one is written to
  *fail*: a violation is a trace in which the depositors get everything back.

`just vault` ([`scripts/vault.nu`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/scripts/vault.nu)) regenerates the model and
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
