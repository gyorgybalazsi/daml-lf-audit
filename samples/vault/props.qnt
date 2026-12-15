// Hand-written properties for the vault benchmark (issue #10). The model,
// vault.qnt, is generated from lfaudit-vault-1.0.0.dar with
//
//   lfaudit quint --multi-party samples/vault/lfaudit-vault-1.0.0.dar -o samples/vault/vault.qnt
//
// --multi-party is needed because Deposit and Withdraw have two controllers,
// the depositor and the operator. With one submitter they would have to be
// the same party, and the AlwaysSplit bug would be hidden.
//
// Each vault variant gets its own start state and its own step, so the three
// variants never share tokens or shares:
//
//   quint run props.qnt --main=props --init=initCorrect --step=stepCorrect --invariant=singleVault --backend=typescript
module props {
  import lfaudit_vault.* from "./vault"

  // The start state: bank runs one empty vault for bank-issued USD; alice
  // holds 100 USD and bob holds 10 USD. Nobody else holds USD, so the pool
  // only ever contains what was deposited.
  action start(correct: int -> Vault, split: int -> VaultAlwaysSplit, noArchive: int -> VaultNoArchive): bool = all {
    Vault_acs' = correct,
    prev_Vault_acs' = correct,
    VaultAlwaysSplit_acs' = split,
    prev_VaultAlwaysSplit_acs' = split,
    VaultNoArchive_acs' = noArchive,
    prev_VaultNoArchive_acs' = noArchive,
    Share_acs' = Map(),
    prev_Share_acs' = Map(),
    Token_acs' = TOKENS,
    prev_Token_acs' = TOKENS,
    nextCid' = 10,
    lastActor' = "",
    lastActors' = Set(),
    lastAction' = "init",
  }
  // Decimal amounts are fixed-point ints in the model: 100.0 is 100 * SCALE.
  pure val TOKENS: int -> Token = Map(
    1 -> { issuer: "bank", owner: "alice", symbol: "USD", amount: 100 * SCALE },
    2 -> { issuer: "bank", owner: "bob", symbol: "USD", amount: 10 * SCALE },
  )
  pure val EMPTY = { operator: "bank", issuer: "bank", symbol: "USD", deposited: 0, shares: 0 }

  action initCorrect = start(Map(0 -> EMPTY), Map(), Map())
  action initAlwaysSplit = start(Map(), Map(0 -> EMPTY), Map())
  action initNoArchive = start(Map(), Map(), Map(0 -> EMPTY))

  // What users and the operator can do: use the vault, and split or merge
  // their tokens. Tokens change hands only through the vault (a gift to the
  // operator would refill the pool), and no new tokens, shares or vaults
  // appear out of thin air.
  action tokens = any { Token_Token_Split, Token_Token_Merge }
  action stepCorrect = any { Vault_Vault_Deposit, Vault_Vault_Withdraw, tokens }
  action stepAlwaysSplit = any {
    VaultAlwaysSplit_VaultAlwaysSplit_Deposit, VaultAlwaysSplit_VaultAlwaysSplit_Withdraw, tokens
  }
  action stepNoArchive = any {
    VaultNoArchive_VaultNoArchive_Deposit, VaultNoArchive_VaultNoArchive_Withdraw, tokens
  }

  // Safety: a vault replaces itself, so there is never more than one.
  val singleVault = all {
    Vault_acs.keys().size() <= 1,
    VaultAlwaysSplit_acs.keys().size() <= 1,
    VaultNoArchive_acs.keys().size() <= 1,
  }

  // Reachability, written as an invariant that should FAIL: "no withdrawal
  // ever empties the vault". A violation is a trace in which the depositors
  // get everything back. If it holds, the last withdrawal can never succeed.
  def emptied(shares: Set[int]): bool = shares.size() > 0 and shares.forall(s => s == 0)
  val neverEmptied = not(all {
    lastAction.in(Set(
      "Vault.Vault_Withdraw",
      "VaultAlwaysSplit.VaultAlwaysSplit_Withdraw",
      "VaultNoArchive.VaultNoArchive_Withdraw",
    )),
    or {
      emptied(Vault_acs.keys().map(k => Vault_acs.get(k).shares)),
      emptied(VaultAlwaysSplit_acs.keys().map(k => VaultAlwaysSplit_acs.get(k).shares)),
      emptied(VaultNoArchive_acs.keys().map(k => VaultNoArchive_acs.get(k).shares)),
    },
  })
}
