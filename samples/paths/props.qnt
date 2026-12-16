// Hand-written properties for the path-merging fixture (issue #27). The tests
// generate the model from lfaudit-paths-1.0.0.dar into a copy named paths.qnt
// next to this file, with and without --no-merge (module lfaudit_paths):
//
//   lfaudit quint samples/paths/lfaudit-paths-1.0.0.dar -o paths.qnt
//   quint run props.qnt --main=props --invariant=feesChecked --backend=typescript
//
// Desk.Settle and Desk.SettleSmall pick a fee and a rate in branches that
// only check something, so their paths merge into one. A merge that lost a
// check would let a receipt through that the ledger rejects (the *Checked
// invariants must hold); a merge that lost a branch would make its value
// unreachable (the no* invariants are witnesses: Quint must violate them).
module props {
  import lfaudit_paths.* from "./paths"

  type R = { clerk: str, amount: int, fee: int, rate: int }

  // The receipts the last step created. A top-level `create Receipt` may
  // create any receipt, so the properties look only at steps that ran a
  // Settle choice.
  def fresh(m: int -> R, prev: int -> R): Set[R] =
    m.keys().exclude(prev.keys()).map(k => m.get(k))
  val settled: Set[R] = if (lastAction == "Desk.Settle") fresh(Receipt_acs, prev_Receipt_acs) else Set()
  val settledSmall: Set[R] =
    if (lastAction == "Desk.SettleSmall") fresh(SmallReceipt_acs, prev_SmallReceipt_acs) else Set()

  // Fee 1 only without an override, which needs an amount up to 10; an
  // override is at most 10.
  def feesOk(rs: Set[R]): bool = rs.forall(r => r.fee <= 10 and (r.fee == 1 implies r.amount <= 10))
  // Rate 2 (express) needs a positive amount; rate 1 an amount below 100.
  def ratesOk(rs: Set[R]): bool =
    rs.forall(r => (r.rate == 2 implies r.amount > 0) and (r.rate == 1 implies r.amount < 100))

  val feesChecked = feesOk(settled)
  val ratesChecked = ratesOk(settled)
  val smallFeesChecked = feesOk(settledSmall)
  val smallRatesChecked = ratesOk(settledSmall)

  // Witnesses: each must be violated, i.e. each branch's value is reachable.
  val noDefaultFee = settled.forall(r => r.fee != 1)
  val noOverrideFee = settled.forall(r => r.fee != 10)
  val noExpress = settled.forall(r => r.rate != 2)
  val noStandard = settled.forall(r => r.rate != 1)
  val smallNoDefaultFee = settledSmall.forall(r => r.fee != 1)
  val smallNoOverrideFee = settledSmall.forall(r => r.fee != 10)
  val smallNoExpress = settledSmall.forall(r => r.rate != 2)
  val smallNoStandard = settledSmall.forall(r => r.rate != 1)
}
