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
  val chainLogs: int -> ChainLog = newOf(ChainLog_acs, prev_ChainLog_acs, "Desk.Chain")
  val pokes: int -> PingLog = newOf(PingLog_acs, prev_PingLog_acs, "Desk.Poke")
  val hashLogs: int -> HashLog = newOf(HashLog_acs, prev_HashLog_acs, "Desk.Hash")
  val hashed: int -> Token = newOf(Token_acs, prev_Token_acs, "Desk.Hash")
  val sorted: int -> Token = newOf(Token_acs, prev_Token_acs, "Desk.Sort")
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

  // Total: the receipt holds the sum of the tokens it read, and no running
  // sum passes 100 (a token over the cap anywhere aborts the choice). The
  // tokens are read from before the choice; Total archives none.
  val totalOk = receipts.keys().forall(k => {
    val r = receipts.get(k)
    val known = r.ids.foldl(true, (b, i) => b and prev_Token_acs.keys().contains(i))
    if (not(known)) false else {
      val sums = r.ids.foldl({ s: 0, ok: true }, (acc, i) => {
        val s = acc.s + prev_Token_acs.get(i).amount
        { s: s, ok: acc.ok and s <= 100 }
      })
      sums.ok and r.total == sums.s
    }
  })

  // Chain visits the list backwards: the first link it creates is the last
  // element's and names 0; each later link names the value of the link
  // created just before it. The log gives the list: read in id order, the
  // links' values are the list reversed.
  val chainOk = and {
    links.keys().forall(k =>
      if (links.keys().contains(k - 1)) links.get(k).next == links.get(k - 1).value
      else links.get(k).next == 0
    ),
    chainLogs.keys().forall(c => {
      val amounts = chainLogs.get(c).amounts
      val n = amounts.length()
      val ks = links.keys()
      ks.size() == n and ks.forall(k => {
        val pos = ks.filter(j => j < k).size()
        links.get(k).value == amounts[n - 1 - pos]
      })
    }),
  }

  // Issue creates one token per amount, all the clerk's.
  val issueOk = lastAction == "Desk.Issue" implies Token_acs.keys().exclude(prev_Token_acs.keys()).forall(k => Desk_acs.keys().exists(d => Desk_acs.get(d).clerk == Token_acs.get(k).owner))

  // Sort: a Big gives two tokens of 100 with ids next to each other, a
  // Small one token of 1, a Mid none.
  val sortOk = sorted.keys().forall(k => {
    val t = sorted.get(k)
    val before = sorted.keys().filter(j => j < k and sorted.get(j).amount == 100).size()
    or {
      t.amount == 1,
      t.amount == 100 and (
        if (before % 2 == 0) sorted.keys().contains(k + 1) and sorted.get(k + 1) == t
        else sorted.keys().contains(k - 1) and sorted.get(k - 1) == t
      ),
    }
  })

  // Hash makes at most one token per text it read.
  val hashOk = hashLogs.keys().forall(h => hashed.keys().size() <= hashLogs.get(h).n)

  val allOk = and { mintOk, burnOk, totalOk, chainOk, issueOk, sortOk, hashOk }

  // Witnesses.
  val noBigMint = minted.keys().forall(k => minted.get(k).amount <= 10)
  val noSmallMint = minted.keys().forall(k => minted.get(k).amount > 10)
  val noTwoBurnt = burnt.size() < 2
  val noBigReceipt = receipts.keys().forall(k => receipts.get(k).total < 100)
  val noReceiptOfTwo = receipts.keys().forall(k => receipts.get(k).ids.length() < 2)
  val noLongChain = links.keys().size() < 3
  val noPoke = lastAction != "Desk.Poke"
  // Each implementer's branch runs: a Coin's Ping logs tag 2.
  val noCoinPing = pokes.keys().forall(k => pokes.get(k).implTag != 2)
  val noTokenPing = pokes.keys().forall(k => pokes.get(k).implTag != 1)
  // With --any-value each text's check is its own: some texts match and
  // some do not.
  val noPartialHash = hashLogs.keys().forall(h => {
    val m = hashed.keys().size()
    m == 0 or m == hashLogs.get(h).n
  })
  val noBigSort = sorted.keys().forall(k => sorted.get(k).amount != 100)
  val noAlarm = alarms.keys().size() == 0
  val noAlert = alerts.keys().size() == 0

  // Only the actions Alert's alarm needs (a desk, a coin, the choice), so a
  // few samples reach it: `--step=alertStep`.
  action alertStep = any { create_Desk, create_Coin, Desk_Alert }
}
