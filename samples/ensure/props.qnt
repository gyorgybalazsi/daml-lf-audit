// Hand-written properties for the ensure fixture (issue #34). This module
// imports "./ensure": put a copy of it and the model, named ensure.qnt, in
// one directory (the test uses target/ensure-test/):
//
//   lfaudit quint lfaudit-ensure-1.0.0.dar -o ensure.qnt
//   quint run props.qnt --main=props --invariant=planRunMakesNoNote --backend=typescript
module props {
  import lfaudit_ensure.* from "./ensure"

  // Whether the last step made a Note.
  val newNote: bool = Note_acs.keys().exclude(prev_Note_acs.keys()).size() > 0

  // Holds: a Plan's pending list is empty on the ledger (its ensure), so a
  // run of a Plan, directly, through HasPending or fetched by a Driver,
  // makes no Note.
  val planRunMakesNoNote: bool =
    not(Set("Plan.Run", "Plan.HasPending.Flush", "Driver.RunFor").contains(lastAction)) or not(newNote)

  // Witnesses (each should be violated): the runs are enabled.
  val noPlanRun: bool = lastAction != "Plan.Run"
  val noDriverRun: bool = lastAction != "Driver.RunFor"
  // A Loose contract may carry pending items (its flag set).
  val looseEmpty: bool = Loose_acs.keys().forall(k => Loose_acs.get(k).pending == [])
}
