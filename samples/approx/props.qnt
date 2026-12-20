// Hand-written properties for the `--any-value` fixture (issue #6). Two models
// are generated from lfaudit-approx-1.0.0.dar, both as module lfaudit_approx:
//
//   lfaudit quint samples/approx/lfaudit-approx-1.0.0.dar -o samples/approx/approx.qnt
//   lfaudit quint --any-value samples/approx/lfaudit-approx-1.0.0.dar -o samples/approx/approx_any.qnt
//
// Every Locker choice but Prune needs a value the evaluator cannot compute (a
// hash, a sort of a list of unknown length). By default they are left out of
// approx.qnt, so there only Prune breaks the properties: since #113 its
// `case` on the recursive Shape translates. approx_any.qnt keeps them all,
// and Quint finds the violations through any of them.
// This module imports "./approx"; to check the --any-value model, copy
// approx_any.qnt over a copy named approx.qnt (the tests do so in target/).
//
//   quint run props.qnt --main=props --invariant=onlyGuardianRemovesLocker --backend=typescript
module props {
  import lfaudit_approx.* from "./approx"

  // Only the guardian takes a locker off the ledger. Unlock, TakeSmallest and
  // Prune let the owner do it.
  val onlyGuardianRemovesLocker = prev_Locker_acs.keys().forall(k =>
    Locker_acs.keys().contains(k) or lastActor == prev_Locker_acs.get(k).guardian)

  // The same, with Prune allowed: only the choices the default model drops
  // (Unlock, TakeSmallest) break it, so it holds there and is violated in
  // approx_any.qnt.
  val onlyGuardianOrPruneRemovesLocker = prev_Locker_acs.keys().forall(k =>
    Locker_acs.keys().contains(k) or lastActor == prev_Locker_acs.get(k).guardian
      or lastAction == "Locker.Prune")

  // A Payout made by a top-level create has owner == guardian, because both
  // sign it and a transaction has one submitter. TakeSmallest and Prune pay a
  // locker's owner on the authority of its guardian.
  val payoutsAreSelfIssued = Payout_acs.keys().forall(k => Payout_acs.get(k).owner == Payout_acs.get(k).guardian)
}
