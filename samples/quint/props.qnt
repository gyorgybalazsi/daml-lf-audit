// Hand-written properties for the model that `lfaudit quint` generates from
// the sample DAR (dar_audit_sample.qnt). Regenerating the model leaves this
// file alone.
//
//   quint run props.qnt --main=props --invariant=noMintSloppyIou --backend=typescript
module props {
  import dar_audit_sample.* from "./dar_audit_sample"

  // Total amount issued by `issuer` in a contract map.
  pure def supply(m: int -> { issuer: str, owner: str, amount: int }, issuer: str): int =
    m.keys().fold(0, (acc, k) => if (m.get(k).issuer == issuer) acc + m.get(k).amount else acc)

  // Total amount held by `owner`.
  pure def balance(m: int -> { issuer: str, owner: str, amount: int }, owner: str): int =
    m.keys().fold(0, (acc, k) => if (m.get(k).owner == owner) acc + m.get(k).amount else acc)

  def sloppy(m: int -> SloppyIou): int -> { issuer: str, owner: str, amount: int } =
    m.keys().mapBy(k => { issuer: m.get(k).issuer, owner: m.get(k).owner, amount: m.get(k).amount })
  def iou(m: int -> Iou): int -> { issuer: str, owner: str, amount: int } =
    m.keys().mapBy(k => { issuer: m.get(k).issuer, owner: m.get(k).owner, amount: m.get(k).amount })

  // No mint: an issuer's total supply only grows in a transaction the issuer submitted.
  val noMintSloppyIou = PARTIES.forall(i =>
    lastActor == i or supply(sloppy(SloppyIou_acs), i) <= supply(sloppy(prev_SloppyIou_acs), i))
  val noMintIou = PARTIES.forall(i =>
    lastActor == i or supply(iou(Iou_acs), i) <= supply(iou(prev_Iou_acs), i))

  // No theft: an owner's holdings of one issuer's IOUs only shrink when the
  // owner, or that issuer, submitted the transaction.
  def heldFrom(m: int -> { issuer: str, owner: str, amount: int }, o: str, i: str): int =
    m.keys().fold(0, (acc, k) =>
      if (m.get(k).owner == o and m.get(k).issuer == i) acc + m.get(k).amount else acc)
  val noTheftSloppyIou = tuples(PARTIES, PARTIES).forall(((o, i)) =>
    lastActor == o or lastActor == i or
    heldFrom(sloppy(SloppyIou_acs), o, i) >= heldFrom(sloppy(prev_SloppyIou_acs), o, i))
  val noTheftIou = tuples(PARTIES, PARTIES).forall(((o, i)) =>
    lastActor == o or lastActor == i or
    heldFrom(iou(Iou_acs), o, i) >= heldFrom(iou(prev_Iou_acs), o, i))

  val safe = noMintSloppyIou and noMintIou and noTheftSloppyIou and noTheftIou
  val safeIou = noMintIou and noTheftIou

  // The same property with the first bug (Duplicate) taken out, to find the next one.
  val noMintSloppyIouBesidesDuplicate =
    lastAction == "SloppyIou.Duplicate" or noMintSloppyIou
}
