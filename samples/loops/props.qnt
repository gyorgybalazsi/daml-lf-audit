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

  // Issue's result, logged: one id per amount, in order, each a new token
  // of the clerk with that amount.
  val issueLogs: int -> IssueLog = newOf(IssueLog_acs, prev_IssueLog_acs, "Desk.Issue")
  val issueOk = issueLogs.keys().forall(k => {
    val l = issueLogs.get(k)
    l.ids.length() == l.amounts.length() and
    0.to(l.ids.length() - 1).forall(i =>
      if (issued.keys().contains(l.ids[i]))
        issued.get(l.ids[i]).amount == l.amounts[i] and issued.get(l.ids[i]).owner == l.clerk
      else false)
    and issued.keys().size() == l.ids.length()
  })

  // Read's result, logged: the amount of each token it read, in order.
  val readLogs: int -> ReadLog = newOf(ReadLog_acs, prev_ReadLog_acs, "Desk.Read")
  val readOk = readLogs.keys().forall(k => {
    val l = readLogs.get(k)
    l.ids.length() == l.amounts.length() and
    0.to(l.ids.length() - 1).forall(i =>
      if (prev_Token_acs.keys().contains(l.ids[i])) prev_Token_acs.get(l.ids[i]).amount == l.amounts[i]
      else false)
  })

  // Nest: one new token per number of every batch; NestIf only for
  // batches of more than one. The ids are distinct keys, so a collision
  // would lose a token.
  val nestLogs: int -> NestLog = newOf(NestLog_acs, prev_NestLog_acs, "Desk.Nest")
  val nestIfLogs: int -> NestLog = newOf(NestLog_acs, prev_NestLog_acs, "Desk.NestIf")
  val nested: int -> Token = newOf(Token_acs, prev_Token_acs, "Desk.Nest")
  val nestedIf: int -> Token = newOf(Token_acs, prev_Token_acs, "Desk.NestIf")
  val nestOk = and {
    nestLogs.keys().forall(k =>
      nested.keys().size() == nestLogs.get(k).batches.foldl(0, (n, b) => n + b.length())),
    nestIfLogs.keys().forall(k =>
      nestedIf.keys().size() == nestIfLogs.get(k).batches.foldl(0, (n, b) => if (b.length() > 1) n + b.length() else n)),
    // nextCid moved past every new contract.
    (lastAction == "Desk.Nest" or lastAction == "Desk.NestIf") implies
      Token_acs.keys().forall(k => k < nextCid),
  }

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

  val allOk = and { mintOk, burnOk, totalOk, chainOk, issueOk, readOk, nestOk, sortOk, hashOk }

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
  val noIssueOfTwo = issueLogs.keys().forall(k => issueLogs.get(k).ids.length() < 2)
  val noReadOfTwo = readLogs.keys().forall(k => readLogs.get(k).ids.length() < 2)
  val noNestOfThree = nested.keys().size() < 3
  val noNestIf = nestedIf.keys().size() == 0
  val noBigSort = sorted.keys().forall(k => sorted.get(k).amount != 100)
  val noAlarm = alarms.keys().size() == 0
  val noAlert = alerts.keys().size() == 0

  // The Desk choices and the contracts they read, without the logs' own
  // creates, which pick from every list of lists (NestLog's batches) at
  // each step. `loopStep3` also leaves out Nest and NestIf: at
  // --max-list 3 Quint's TypeScript simulator takes about 4 s per run of
  // their nested folds, so the tests check them at --max-list 2.
  action loopStep3 = any {
    create_Coin, create_Desk, create_Token, Coin_Archive, Token_Archive,
    Desk_Burn, Desk_Mint, Desk_Issue, Desk_Read, Desk_Total, Desk_Chain, Desk_Poke,
    Desk_Stack, Desk_Alert, Desk_Recheck, Desk_Sort,
    Coin_Asset_Ping, Token_Asset_Ping,
  }
  action loopStep = any { loopStep3, Desk_Nest, Desk_NestIf }

  // Only the actions Alert's alarm needs (a desk, a coin, the choice), so a
  // few samples reach it: `--step=alertStep`.
  action alertStep = any { create_Desk, create_Coin, Desk_Alert }
}
