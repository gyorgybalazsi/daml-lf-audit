// Hand-written properties for the path-merging fixture (issue #27). This
// module imports "./paths": put a copy of it and the model, named paths.qnt,
// in one directory (the tests use target/paths-test/<name>/), generated with
// or without --no-merge (module lfaudit_paths):
//
//   lfaudit quint lfaudit-paths-1.0.0.dar -o paths.qnt
//   quint run props.qnt --main=props --invariant=settleChecked --backend=typescript
//
// Desk.Settle and Desk.SettleSmall pick a fee and a rate, and check flags, in
// branches that only check something, so their paths merge into one. The
// receipts record the inputs, so the *Checked invariants restate the Daml:
// they must hold for any --amounts. A merge that lost a check, or swapped the
// two values of a fork, would violate them. The no* invariants are witnesses:
// Quint must violate each, so each branch is reachable.
module props {
  import lfaudit_paths.* from "./paths"

  // The receipts the last step created. A top-level `create Receipt` may
  // create any receipt, so the properties look only at steps that ran a
  // Settle choice.
  def fresh(m: int -> Receipt, prev: int -> Receipt): Set[Receipt] =
    m.keys().exclude(prev.keys()).map(k => m.get(k))
  def freshSmall(m: int -> SmallReceipt, prev: int -> SmallReceipt): Set[SmallReceipt] =
    m.keys().exclude(prev.keys()).map(k => m.get(k))
  val settled: Set[Receipt] =
    if (lastAction == "Desk.Settle") fresh(Receipt_acs, prev_Receipt_acs) else Set()
  val settledSmall: Set[SmallReceipt] =
    if (lastAction == "Desk.SettleSmall") freshSmall(SmallReceipt_acs, prev_SmallReceipt_acs) else Set()

  // pickFee: without an override, fee 1 and an amount up to 10; with one,
  // the override itself, at most 10.
  def feeOk(amount: int, feeOverride: Set[int], fee: int): bool =
    if (feeOverride.size() == 0) amount <= 10 and fee == 1
    else feeOverride.getOnlyElement() <= 10 and fee == feeOverride.getOnlyElement()
  // pickRate: express is rate 2 with a positive amount, else rate 1 below 100.
  def rateOk(amount: int, express: bool, rate: int): bool =
    if (express) amount > 0 and rate == 2 else amount < 100 and rate == 1

  val settleChecked = settled.forall(r => and {
    feeOk(r.amount, r.feeOverride, r.fee),
    rateOk(r.amount, r.express, r.rate),
    r.a implies r.amount != 0,
    r.b implies r.amount != 10,
    r.c implies r.amount != 100,
    r.d implies r.amount != 0,
    r.e implies r.amount != 10,
  })
  val smallChecked = settledSmall.forall(r => and {
    feeOk(r.amount, r.feeOverride, r.fee),
    rateOk(r.amount, r.express, r.rate),
    r.a implies r.amount != 10,
  })

  // Witnesses: each must be violated, i.e. each branch is reachable.
  val noDefaultFee = settled.forall(r => r.feeOverride.size() != 0)
  val noOverrideFee = settled.forall(r => r.feeOverride.size() == 0)
  val noExpress = settled.forall(r => not(r.express))
  val noStandard = settled.forall(r => r.express)
  val noFlag = settled.forall(r => not(r.a or r.b or r.c or r.d or r.e))
  val smallNoDefaultFee = settledSmall.forall(r => r.feeOverride.size() != 0)
  val smallNoOverrideFee = settledSmall.forall(r => r.feeOverride.size() == 0)
  val smallNoExpress = settledSmall.forall(r => not(r.express))
  val smallNoStandard = settledSmall.forall(r => r.express)
  val smallNoFlag = settledSmall.forall(r => not(r.a))
}
