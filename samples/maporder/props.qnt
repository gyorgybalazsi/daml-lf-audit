// Hand-written properties for the maporder fixture (issue #74). This module
// imports "./maporder": put a copy of it and the model, named maporder.qnt,
// in one directory (the tests use target/maporder-test/):
//
//   lfaudit quint lfaudit-maporder-1.0.0.dar -o maporder.qnt
//   quint run props.qnt --main=props --step=bookStep --invariant=asDaml --backend=typescript
//
// Each Book choice builds a map or a set and lists it into an Out contract.
// `asDaml` checks every result against Daml's documented key order, written
// here independently of the helpers lfaudit writes: ascending keys, one per
// key, and for a map built by `fromList` the value of the key's last pair.
// Parties are ordered as Daml orders them, alice < bank < bob (the default
// --parties); a variant by its constructor's rank in the declaration (Send
// before Recv, Num before Name); a record field by field in declaration
// order (who, then side). Quint's own set order puts Recv before Send.
module props {
  import lfaudit_maporder.* from "./maporder"

  // The default parties, in Daml's order (code points).
  pure val ORDER: List[str] = ["alice", "bank", "bob"]
  pure val R: str -> int = Map("alice" -> 0, "bank" -> 1, "bob" -> 2)

  pure def elems(l: List[a]): Set[a] = l.foldl(Set(), (s, x) => s.union(Set(x)))
  // Strictly ascending by the key k.
  pure def incr(l: List[a], k: a => int): bool =
    range(0, l.length()).foldl(true, (ok, i) => ok and (if (i == 0) true else k(l[i - 1]) < k(l[i])))
  // The default parties among ps, in Daml's order.
  pure def inOrder(ps: Set[str]): List[str] = ORDER.select(p => ps.contains(p))
  pure def sideRank(s: Side): int = match s { | Side_Send => 0 | Side_Recv => 1 }
  pure def legKey(g: { who: str, side: Side }): int = 10 * R.get(g.who) + sideRank(g.side)
  // Num before Name; amounts are below 1000.
  pure def tagKey(t: Tag): int = match t { | Tag_Num(n) => n | Tag_Name(p) => 1000 + R.get(p) }
  pure def optKey(o: Set[int]): int = if (o == Set()) -1 else o.getOnlyElement()
  // fromList [(owner, 1), (payer, 2), (clerk, 3)]: a later pair replaces an
  // earlier one with the same key.
  pure def valueOf(owner: str, payer: str, clerk: str, p: str): int =
    if (p == clerk) 3 else if (p == payer) 2 else 1

  // The book the last step exercised, and the Out it created.
  val gone: Set[int] = prev_Book_acs.keys().exclude(Book_acs.keys())
  val made: Set[int] = Out_acs.keys().exclude(prev_Out_acs.keys())

  // Holds after every step that is not a Book choice; after one, the Out
  // agrees with Daml.
  val asDaml: bool =
    if (gone.size() != 1 or made.size() != 1) true
    else {
      val b = prev_Book_acs.get(gone.getOnlyElement())
      val o = Out_acs.get(made.getOnlyElement())
      val ps = inOrder(Set(b.owner, b.payer, b.clerk))
      val vs = ps.foldl([], (acc, p) => acc.append(valueOf(b.owner, b.payer, b.clerk, p)))
      if (o.tag == "keys" or o.tag == "setToList") o.ps == ps
      else if (o.tag == "toList")
        o.kvs == ps.foldl([], (acc, p) => acc.append({ _1_: p, _2_: valueOf(b.owner, b.payer, b.clerk, p) }))
      else if (o.tag == "values" or o.tag == "textMapToList") o.ns == vs
      else if (o.tag == "intKeys") incr(o.ns, n => n) and elems(o.ns) == Set(b.x, b.y, 0)
      else if (o.tag == "smallest" or o.tag == "firstKey") o.ps == [ps[0]]
      else if (o.tag == "sideKeys") {
        val s = Set(if (b.x > 0) Side_Recv else Side_Send, if (b.y > 0) Side_Recv else Side_Send)
        o.sides == [Side_Send, Side_Recv].select(x => s.contains(x))
      }
      else if (o.tag == "legKeys")
        incr(o.legs, legKey)
        and elems(o.legs) == Set({ who: b.owner, side: Side_Recv }, { who: b.payer, side: Side_Send }, { who: b.clerk, side: Side_Recv })
      else if (o.tag == "tagKeys")
        incr(o.tags, tagKey) and elems(o.tags) == Set(Tag_Name(b.owner), Tag_Num(b.x), Tag_Name(b.payer), Tag_Num(b.y))
      else if (o.tag == "optKeys")
        incr(o.opts, optKey) and elems(o.opts) == Set(if (b.x > 0) Set(b.x) else Set(), Set(b.y))
      else false
    }

  // Witnesses that the runs reach the orders that tell Daml's apart from
  // Quint's: both sides in one list, and a record list whose `who` and
  // `side` disagree. Each should be violated.
  val noBothSides: bool = Out_acs.keys().forall(c => Out_acs.get(c).sides.length() < 2)
  val noMixedLegs: bool = Out_acs.keys().forall(c => Out_acs.get(c).legs.length() < 3)

  // Create a book, then exercise one of its choices, and again.
  action bookStep = if (Book_acs.keys().size() == 0) create_Book
    else any {
      Book_Keys, Book_Values, Book_ToList, Book_SetToList, Book_TextMapToList, Book_IntKeys,
      Book_Smallest, Book_FirstKey, Book_SideKeys, Book_LegKeys, Book_TagKeys, Book_OptKeys,
    }
}
