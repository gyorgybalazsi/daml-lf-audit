// Hand-written properties for the recursive fixture (issue #113). This
// module imports "./recursive": put a copy of it and the model, named
// recursive.qnt, in one directory (the test uses target/recursive-test/):
//
//   lfaudit quint lfaudit-recursive-1.0.0.dar --parties alice,to -o recursive.qnt
//
// (A TextMap's keys range over the parties, so `to` makes "to" a key.)
//   quint run props.qnt --main=props --invariant=payGoesToTo --backend=typescript
module props {
  import lfaudit_recursive.* from "./recursive"

  // A Slip that Pay creates goes to the party the exercised Desk stores
  // under "to" as a VParty: Pay's case on the unfolded value picks the right
  // party. (Pay is nonconsuming, so the Desk is still there.)
  val payGoesToTo: bool = lastAction != "Desk.Pay" or
    Slip_acs.keys().exclude(prev_Slip_acs.keys()).forall(k => {
      val s = Slip_acs.get(k)
      Desk_acs.keys().exists(d => {
        val c = Desk_acs.get(d).context
        Desk_acs.get(d).clerk == s.clerk and c.keys().contains("to")
          and c.get("to") == Val_VParty(s.to)
      })
    })
  // Witness: Pay is reached (should be violated).
  val noPay: bool = lastAction != "Desk.Pay"
}
