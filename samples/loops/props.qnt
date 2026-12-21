// Hand-written properties for the loops fixture (issue #57). This module
// imports "./loops": put a copy of it and the model, named loops.qnt, in one
// directory (the tests use target/loops-test/<name>/), generated with or
// without --no-fold (module lfaudit_loops):
//
//   lfaudit quint lfaudit-loops-1.0.0.dar --max-list 3 -o loops.qnt
//   quint run props.qnt --main=props --invariant=chainOk --backend=typescript
//
// Each *Ok invariant restates what the Daml does over the contracts a
// choice leaves: a fold that ran its step in the wrong order, lost a create
// or let a failed step through would violate one. The no* invariants are
// witnesses: Quint must violate each, so the branch is reachable.
module props {
  import lfaudit_loops.* from "./loops"

  def newOf(acs: int -> a, prev: int -> a, name: str): int -> a =
    if (lastAction == name) acs.keys().exclude(prev.keys()).mapBy(k => acs.get(k)) else Map()
  val minted: int -> Token = newOf(Token_acs, prev_Token_acs, "Desk.Mint")
  val issued: int -> Token = newOf(Token_acs, prev_Token_acs, "Desk.Issue")
  val links: int -> Link = newOf(Link_acs, prev_Link_acs, "Desk.Chain")
  val receipts: int -> Receipt = newOf(Receipt_acs, prev_Receipt_acs, "Desk.Total")
  val alarms: int -> Alarm = newOf(Alarm_acs, prev_Alarm_acs, "Desk.Stack")
  val alerts: int -> Alarm = newOf(Alarm_acs, prev_Alarm_acs, "Desk.Alert")
  val burnt: Set[int] =
    if (lastAction == "Desk.Burn") prev_Token_acs.keys().exclude(Token_acs.keys()) else Set()

  // Mint: an amount above 10 gives two tokens with ids next to each other,
  // any other amount one. So, read in id order, a token above 10 is the
  // first of a pair exactly when an even number of such tokens came before.
  val mintOk = minted.keys().forall(k => {
    val t = minted.get(k)
    val before = minted.keys().filter(j => j < k and minted.get(j).amount > 10).size()
    t.amount > 10 implies (
      if (before % 2 == 0) minted.keys().contains(k + 1) and minted.get(k + 1) == t
      else minted.keys().contains(k - 1) and minted.get(k - 1) == t
    )
  })

  // Burn archives tokens only, and each one it archives is gone.
  val burnOk = lastAction == "Desk.Burn" implies and {
    Token_acs.keys().subseteq(prev_Token_acs.keys()),
    Coin_acs == prev_Coin_acs,
  }

  // Total: the running sum never passes 100, so neither does the receipt.
  val totalOk = receipts.keys().forall(k => receipts.get(k).total <= 100)

  // Chain visits the list backwards: the first link it creates is the last
  // element's and names 0; each later link names the value of the link
  // created just before it.
  val chainOk = links.keys().forall(k =>
    if (links.keys().contains(k - 1)) links.get(k).next == links.get(k - 1).value
    else links.get(k).next == 0
  )

  // Issue creates one token per amount, all the clerk's.
  val issueOk = lastAction == "Desk.Issue" implies Token_acs.keys().exclude(prev_Token_acs.keys()).forall(k => Desk_acs.keys().exists(d => Desk_acs.get(d).clerk == Token_acs.get(k).owner))

  val allOk = and { mintOk, burnOk, totalOk, chainOk, issueOk }

  // Witnesses.
  val noBigMint = minted.keys().forall(k => minted.get(k).amount <= 10)
  val noSmallMint = minted.keys().forall(k => minted.get(k).amount > 10)
  val noTwoBurnt = burnt.size() < 2
  val noBigReceipt = receipts.keys().forall(k => receipts.get(k).total < 100)
  val noLongChain = links.keys().size() < 3
  val noPoke = lastAction != "Desk.Poke"
  val noAlarm = alarms.keys().size() == 0
  val noAlert = alerts.keys().size() == 0

  // Only the actions Alert's alarm needs (a desk, a coin, the choice), so a
  // few samples reach it: `--step=alertStep`.
  action alertStep = any { create_Desk, create_Coin, Desk_Alert }
}
