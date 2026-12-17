// Hand-written properties for the unknown-lists fixture (issue #54). This
// module imports "./unknown_lists": put a copy of it and the model, named
// unknown_lists.qnt, in one directory (the tests use
// target/unknown-lists-test/<name>/), generated with --any-value (module
// lfaudit_unknown_lists), with or without --max-list:
//
//   lfaudit quint lfaudit-unknown-lists-1.0.0.dar --any-value -o unknown_lists.qnt
//   quint run props.qnt --main=props --step=sweepStep --invariant=noSweep2 --backend=typescript
//
// Desk.Sweep archives every id it reads out of a recursive value, a list
// whose length lfaudit cannot know. With --any-value the loop runs 0 to N
// times (N is 2, or --max-list). `sweepStep` creates a desk, then three
// items, then sweeps, so the simulator spends its samples on the sweep. The
// noSweep<k> invariants are witnesses: Quint violates one exactly when a
// sweep that archives k items is reachable.
module props {
  import lfaudit_unknown_lists.* from "./unknown_lists"

  // How many items the last step archived.
  val archived: int = prev_Item_acs.keys().exclude(Item_acs.keys()).size()

  action sweepStep = if (Desk_acs.keys().size() == 0) create_Desk
    else if (Item_acs.keys().size() < 3 and lastAction != "Desk.Sweep") create_Item
    else Desk_Sweep

  val noSweep0: bool = not(lastAction == "Desk.Sweep" and archived == 0)
  val noSweep1: bool = not(lastAction == "Desk.Sweep" and archived == 1)
  val noSweep2: bool = not(lastAction == "Desk.Sweep" and archived == 2)
  val noSweep3: bool = not(lastAction == "Desk.Sweep" and archived == 3)
}
