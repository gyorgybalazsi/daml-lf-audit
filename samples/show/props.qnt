// Hand-written properties for the `show` fixture (issue #50). This module
// imports "./show": put a copy of it and the model, named show.qnt, in one
// directory (the tests use target/show-test/<name>/), generated with or
// without --any-value (module lfaudit_show):
//
//   lfaudit quint lfaudit-show-1.0.0.dar --any-value -o show.qnt
//   quint run props.qnt --main=props --invariant=knownOk --backend=typescript
//
// Desk.Known shows a known Int (7 or -12, and ten times it), so knownOk
// pins the exact texts, signs and digits included. Desk.Unknown shows its
// argument and Desk.Compare branches on `show n == "10"`: their texts are
// unknown, so only --any-value keeps them, and there Compare may take either
// branch. The no* invariants are witnesses: Quint must violate each, so each
// is reachable.
module props {
  import lfaudit_show.* from "./show"

  // The labels the last step created.
  val newLabels: Set[Label] =
    Label_acs.keys().exclude(prev_Label_acs.keys()).map(k => Label_acs.get(k))

  // Known creates "k=7" with "70", or "k=-12" with "-120", and nothing else.
  val knownOk: bool =
    lastAction != "Desk.Known" or newLabels.forall(l =>
      (l.text == "k=7" and l.meta == Map("k" -> "70"))
      or (l.text == "k=-12" and l.meta == Map("k" -> "-120")))

  // Checked creates its label with no text from n: its failure message,
  // which shows n, never reaches the ledger.
  val checkedOk: bool =
    lastAction != "Desk.Checked" or newLabels.forall(l =>
      l.text == "checked" and l.meta == Map())

  val noKnown7: bool = newLabels.forall(l => l.text != "k=7")
  val noKnownMinus12: bool = newLabels.forall(l => l.text != "k=-12")
  val noChecked: bool = lastAction != "Desk.Checked"
  val noUnknown: bool = lastAction != "Desk.Unknown"
  val noTen: bool = newLabels.forall(l => l.text != "ten")
  val noOther: bool = newLabels.forall(l => l.text != "other")
}
