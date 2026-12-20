// Hand-written properties for the splitOn fixture (issue #117). This module
// imports "./split": put a copy of it and the model, named split.qnt, in one
// directory (the test uses target/split-test/):
//
//   lfaudit quint lfaudit-split-1.0.0.dar --multi-party -o split.qnt
//   quint run props.qnt --main=props --invariant=noTwoTags --backend=typescript
module props {
  import lfaudit_split.* from "./split"

  // The counts of the Badges made since the last step.
  val newCounts: Set[int] =
    Badge_acs.keys().exclude(prev_Badge_acs.keys()).map(k => Badge_acs.get(k).count)

  // Witnesses (each should be violated):
  // Claim on "silver,gold" (Desk.Offer) counts two pieces.
  val noTwoTags: bool = lastAction != "Listing.Claim" or not(newCounts.contains(2))
  // Claim on "gold" (Desk.OfferPlain), which has no separator, counts one.
  val noOneTag: bool = lastAction != "Listing.Claim" or not(newCounts.contains(1))
  // ClaimKey finds ["k", "gold"] among "j=silver&k=gold" split on "&", then "=".
  val noKeyClaim: bool = lastAction != "Listing.ClaimKey"
  // An empty separator gives the text back whole: one piece.
  val noWhole: bool = lastAction != "Listing.Whole" or not(newCounts.contains(101))
  // The Shared that Desk.Share made, whose controllers are "alice,bob"
  // split on ",", is touched. Both must submit, so this needs --multi-party.
  val shareTouched: bool = lastAction == "Shared.Touch"
    and prev_Shared_acs.keys().exists(k => prev_Shared_acs.get(k).extra == "alice,bob"
      and not(Shared_acs.keys().contains(k)))
  val noShareTouch: bool = not(shareTouched)

  // Holds: only alice and bob touch it, so bank never submits the touch.
  val onlyListedTouch: bool = not(shareTouched) or Set("alice", "bob").contains(lastActor)
}
