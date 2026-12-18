// Hand-written properties for the order fixture (issue #95). This module
// imports "./order": put a copy of it and the model, named order.qnt, in one
// directory (the tests use target/order-test/):
//
//   lfaudit quint lfaudit-order-1.0.0.dar --amounts 0,50 -o order.qnt
//   quint run props.qnt --main=props --step=holdingStep --invariant=atMost100 --backend=typescript
//
// A Holding is created with an amount of 0 or 50, and Grow adds 0 or 50 to
// an updated copy of its record, refusing a result above 100. Its check
// reads the amount from a Quint record expression (`{ ...r, amount: x }`).
module props {
  import lfaudit_order.* from "./order"

  // Grow's check holds: no amount passes 100.
  val atMost100: bool = Holding_acs.keys().forall(k => Holding_acs.get(k).info.amount <= 100 * SCALE)
  // Witness: Grow reaches 100 (should be violated).
  val below100: bool = Holding_acs.keys().forall(k => Holding_acs.get(k).info.amount < 100 * SCALE)

  action holdingStep = if (Holding_acs.keys().size() == 0) create_Holding
    else any { Holding_Grow, Holding_Check }
}
