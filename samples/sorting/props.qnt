// Hand-written properties for the sorting fixture (issue #70). This module
// imports "./sorting": put a copy of it and the model, named sorting.qnt, in
// one directory (the tests use target/sorting-test/<name>/):
//
//   lfaudit quint lfaudit-sorting-1.0.0.dar --max-list 3 -o sorting.qnt
//   quint run props.qnt --main=props --step=bookStep --invariant=asDaml --backend=typescript
//
//   lfaudit quint lfaudit-sorting-1.0.0.dar --max-list 4 --amounts 0,1,2 -o sorting.qnt
//   quint run props.qnt --main=props --step=ringStep --invariant=ringAsDaml --backend=typescript
//
// Each Book choice sorts or deduplicates a list field and records the result
// in an Out contract. `asDaml` checks every result against a reference
// written here from Daml's documented behaviour, independently of the
// helpers lfaudit writes: sorted and a permutation, the first occurrence
// kept, stable on tied keys. Parties and texts are ordered as Daml orders
// them, alice < bank < bob (the default --parties).
module props {
  import lfaudit_sorting.* from "./sorting"

  // Daml's order of the model's strings (code points).
  pure val R: str -> int = Map("alice" -> 0, "bank" -> 1, "bob" -> 2)

  pure def count(l: List[a], x: a): int = l.foldl(0, (n, y) => if (y == x) n + 1 else n)
  pure def perm(a: List[a], b: List[a]): bool =
    a.length() == b.length() and a.foldl(true, (ok, x) => ok and count(a, x) == count(b, x))
  // l[i - 1] <= l[i] (strictly: <) by key k, for every i.
  pure def nondec(l: List[a], k: a => int): bool =
    range(0, l.length()).foldl(true, (ok, i) => ok and (if (i == 0) true else k(l[i - 1]) <= k(l[i])))
  pure def incr(l: List[a], k: a => int): bool =
    range(0, l.length()).foldl(true, (ok, i) => ok and (if (i == 0) true else k(l[i - 1]) < k(l[i])))
  pure def elems(l: List[a]): Set[a] = l.foldl(Set(), (s, x) => s.union(Set(x)))
  // The first element of each class of k, in input order.
  pure def firstsBy(l: List[a], k: a => b): List[a] =
    l.foldl([], (acc, x) => if (acc.foldl(false, (f, y) => f or k(y) == k(x))) acc else acc.append(x))
  pure def keep(l: List[a], p: a => bool): List[a] = l.foldl([], (acc, x) => if (p(x)) acc.append(x) else acc)
  pure def side(s: Side): int = if (s == Side_Send) 0 else 1
  pure def legKey(g: { who: str, side: Side }): int = 10 * R.get(g.who) + side(g.side)
  pure def uniq(l: List[a]): bool = elems(l).size() == l.length()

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
      if (o.tag == "sort") perm(b.ps, o.ps) and nondec(o.ps, x => R.get(x))
      else if (o.tag == "dedupSort") elems(o.ps) == elems(b.ps) and incr(o.ps, x => R.get(x))
      else if (o.tag == "dedup") o.ps == firstsBy(b.ps, x => x)
      else if (o.tag == "unique") o.ok == uniq(b.ps)
      else if (o.tag == "sortBy") perm(b.ps, o.ps) and nondec(o.ps, x => 0 - R.get(x))
      else if (o.tag == "dedupSortBy") elems(o.ps) == elems(b.ps) and incr(o.ps, x => 0 - R.get(x))
      // Stable: the Send legs in input order, then the Recv legs.
      else if (o.tag == "sortOn")
        o.legs == keep(b.legs, g => g.side == Side_Send).concat(keep(b.legs, g => g.side == Side_Recv))
      else if (o.tag == "dedupOn" or o.tag == "dedupBy") o.legs == firstsBy(b.legs, g => g.side)
      else if (o.tag == "uniqueOn" or o.tag == "uniqueBy") o.ok == (firstsBy(b.legs, g => g.side) == b.legs)
      else if (o.tag == "sortLegs") perm(b.legs, o.legs) and nondec(o.legs, g => legKey(g))
      else if (o.tag == "sortTags") perm(b.tags, o.tags) and nondec(o.tags, x => R.get(x))
      else if (o.tag == "sortPrefixed") perm([b.owner].concat(b.ps), o.ps) and nondec(o.ps, x => R.get(x))
      // unique (if none then [] else ps): true whenever ps is unique.
      else if (o.tag == "uniqueIf") o.ok == (o.n == 1 or uniq(b.ps))
      else if (o.tag == "sortPair") perm([b.owner, b.clerk, b.owner], o.ps) and nondec(o.ps, x => R.get(x))
      else if (o.tag == "dedupPair") o.ps == firstsBy([b.owner, b.clerk, b.owner], x => x)
      else if (o.tag == "uniquePair") o.ok == (b.owner != b.clerk)
      else if (o.tag == "sortStrict") o.ns.length() == 2 and o.ns[0] < o.ns[1]
      else false
    }

  // Create a book, then exercise one of its choices, and again.
  action bookStep = if (Book_acs.keys().size() == 0) create_Book
    else any {
      Book_Sort, Book_DedupSort, Book_Dedup, Book_Unique, Book_SortBy, Book_DedupSortBy,
      Book_SortOn, Book_DedupOn, Book_DedupBy, Book_UniqueOn, Book_UniqueBy,
      Book_SortLegs, Book_SortTags, Book_SortPrefixed, Book_UniqueIf, Book_SortPair,
    }

  // Daml's sortBy with a comparator that is not a total preorder
  // (rock-paper-scissors: 0 < 1 < 2 < 0), for every list of length 4 or less
  // over 0, 1, 2. Computed from DA/List.daml's sortBy, mergeBy,
  // combinePairs and foldBalanced1 by hand-checked recursion; an insertion
  // sort differs on 18 of the lists of length 4, such as [0, 0, 1, 2].
  pure val RPS: List[int] -> List[int] = Map(
    [] -> [], [0] -> [0], [1] -> [1], [2] -> [2], [0, 0] -> [0, 0], [0, 1] -> [0, 1],
    [0, 2] -> [2, 0], [1, 0] -> [0, 1], [1, 1] -> [1, 1], [1, 2] -> [1, 2], [2, 0] -> [2, 0], [2, 1] -> [1, 2],
    [2, 2] -> [2, 2], [0, 0, 0] -> [0, 0, 0], [0, 0, 1] -> [0, 0, 1], [0, 0, 2] -> [2, 0, 0], [0, 1, 0] -> [0, 0, 1], [0, 1, 1] -> [0, 1, 1],
    [0, 1, 2] -> [2, 0, 1], [0, 2, 0] -> [2, 0, 0], [0, 2, 1] -> [1, 2, 0], [0, 2, 2] -> [2, 2, 0], [1, 0, 0] -> [0, 0, 1], [1, 0, 1] -> [0, 1, 1],
    [1, 0, 2] -> [2, 0, 1], [1, 1, 0] -> [0, 1, 1], [1, 1, 1] -> [1, 1, 1], [1, 1, 2] -> [1, 1, 2], [1, 2, 0] -> [0, 1, 2], [1, 2, 1] -> [1, 1, 2],
    [1, 2, 2] -> [1, 2, 2], [2, 0, 0] -> [2, 0, 0], [2, 0, 1] -> [1, 2, 0], [2, 0, 2] -> [2, 2, 0], [2, 1, 0] -> [0, 1, 2], [2, 1, 1] -> [1, 1, 2],
    [2, 1, 2] -> [1, 2, 2], [2, 2, 0] -> [2, 2, 0], [2, 2, 1] -> [1, 2, 2], [2, 2, 2] -> [2, 2, 2], [0, 0, 0, 0] -> [0, 0, 0, 0], [0, 0, 0, 1] -> [0, 0, 0, 1],
    [0, 0, 0, 2] -> [2, 0, 0, 0], [0, 0, 1, 0] -> [0, 0, 0, 1], [0, 0, 1, 1] -> [0, 0, 1, 1], [0, 0, 1, 2] -> [0, 0, 1, 2], [0, 0, 2, 0] -> [2, 0, 0, 0], [0, 0, 2, 1] -> [0, 0, 1, 2],
    [0, 0, 2, 2] -> [2, 2, 0, 0], [0, 1, 0, 0] -> [0, 0, 0, 1], [0, 1, 0, 1] -> [0, 0, 1, 1], [0, 1, 0, 2] -> [2, 0, 0, 1], [0, 1, 1, 0] -> [0, 0, 1, 1], [0, 1, 1, 1] -> [0, 1, 1, 1],
    [0, 1, 1, 2] -> [0, 1, 1, 2], [0, 1, 2, 0] -> [2, 0, 0, 1], [0, 1, 2, 1] -> [0, 1, 1, 2], [0, 1, 2, 2] -> [2, 2, 0, 1], [0, 2, 0, 0] -> [2, 0, 0, 0], [0, 2, 0, 1] -> [2, 0, 0, 1],
    [0, 2, 0, 2] -> [2, 2, 0, 0], [0, 2, 1, 0] -> [2, 0, 0, 1], [0, 2, 1, 1] -> [1, 1, 2, 0], [0, 2, 1, 2] -> [1, 2, 2, 0], [0, 2, 2, 0] -> [2, 2, 0, 0], [0, 2, 2, 1] -> [1, 2, 2, 0],
    [0, 2, 2, 2] -> [2, 2, 2, 0], [1, 0, 0, 0] -> [0, 0, 0, 1], [1, 0, 0, 1] -> [0, 0, 1, 1], [1, 0, 0, 2] -> [2, 0, 0, 1], [1, 0, 1, 0] -> [0, 0, 1, 1], [1, 0, 1, 1] -> [0, 1, 1, 1],
    [1, 0, 1, 2] -> [0, 1, 1, 2], [1, 0, 2, 0] -> [2, 0, 0, 1], [1, 0, 2, 1] -> [0, 1, 1, 2], [1, 0, 2, 2] -> [2, 2, 0, 1], [1, 1, 0, 0] -> [0, 0, 1, 1], [1, 1, 0, 1] -> [0, 1, 1, 1],
    [1, 1, 0, 2] -> [1, 1, 2, 0], [1, 1, 1, 0] -> [0, 1, 1, 1], [1, 1, 1, 1] -> [1, 1, 1, 1], [1, 1, 1, 2] -> [1, 1, 1, 2], [1, 1, 2, 0] -> [1, 1, 2, 0], [1, 1, 2, 1] -> [1, 1, 1, 2],
    [1, 1, 2, 2] -> [1, 1, 2, 2], [1, 2, 0, 0] -> [0, 0, 1, 2], [1, 2, 0, 1] -> [0, 1, 1, 2], [1, 2, 0, 2] -> [1, 2, 2, 0], [1, 2, 1, 0] -> [0, 1, 1, 2], [1, 2, 1, 1] -> [1, 1, 1, 2],
    [1, 2, 1, 2] -> [1, 1, 2, 2], [1, 2, 2, 0] -> [1, 2, 2, 0], [1, 2, 2, 1] -> [1, 1, 2, 2], [1, 2, 2, 2] -> [1, 2, 2, 2], [2, 0, 0, 0] -> [2, 0, 0, 0], [2, 0, 0, 1] -> [2, 0, 0, 1],
    [2, 0, 0, 2] -> [2, 2, 0, 0], [2, 0, 1, 0] -> [2, 0, 0, 1], [2, 0, 1, 1] -> [1, 1, 2, 0], [2, 0, 1, 2] -> [1, 2, 2, 0], [2, 0, 2, 0] -> [2, 2, 0, 0], [2, 0, 2, 1] -> [1, 2, 2, 0],
    [2, 0, 2, 2] -> [2, 2, 2, 0], [2, 1, 0, 0] -> [0, 0, 1, 2], [2, 1, 0, 1] -> [0, 1, 1, 2], [2, 1, 0, 2] -> [1, 2, 2, 0], [2, 1, 1, 0] -> [0, 1, 1, 2], [2, 1, 1, 1] -> [1, 1, 1, 2],
    [2, 1, 1, 2] -> [1, 1, 2, 2], [2, 1, 2, 0] -> [1, 2, 2, 0], [2, 1, 2, 1] -> [1, 1, 2, 2], [2, 1, 2, 2] -> [1, 2, 2, 2], [2, 2, 0, 0] -> [2, 2, 0, 0], [2, 2, 0, 1] -> [2, 2, 0, 1],
    [2, 2, 0, 2] -> [2, 2, 2, 0], [2, 2, 1, 0] -> [2, 2, 0, 1], [2, 2, 1, 1] -> [1, 1, 2, 2], [2, 2, 1, 2] -> [1, 2, 2, 2], [2, 2, 2, 0] -> [2, 2, 2, 0], [2, 2, 2, 1] -> [1, 2, 2, 2],
    [2, 2, 2, 2] -> [2, 2, 2, 2]
  )

  val ringGone: Set[int] = prev_Ring_acs.keys().exclude(Ring_acs.keys())
  val ringOut: str = if (made.size() == 1) Out_acs.get(made.getOnlyElement()).tag else ""
  val rpsAsDaml: bool =
    if (ringGone.size() != 1 or ringOut != "sortRps") true
    else RPS.get(prev_Ring_acs.get(ringGone.getOnlyElement()).ns) == Out_acs.get(made.getOnlyElement()).ns

  // The differential test: Ring.Concrete sorts concrete lists, which the
  // evaluator runs through Daml's own definitions and writes into the model
  // as literals. The helpers lfaudit writes must give the same lists.
  def intCmp(a: int, b: int): Ordering = if (a < b) Ordering_LT else if (a == b) Ordering_EQ else Ordering_GT
  def rpsCmp(a: int, b: int): Ordering =
    if (a == b) Ordering_EQ else if ((b - a + 3) % 3 == 1) Ordering_LT else Ordering_GT
  def byTen(a: int, b: int): Ordering = intCmp(a / 10, b / 10)
  def ltgt(a: int, b: int): Ordering = if (a / 10 < b / 10) Ordering_LT else Ordering_GT
  def near(a: int, b: int): Ordering = if (a - b <= 1 and b - a <= 1) Ordering_EQ else intCmp(a, b)
  def sortQ(l: List[a], c: (a, a) => Ordering): List[a] = daSortBy(l, c, Ordering_GT)
  def strCmp(a: str, b: str): Ordering =
    if (a == b) Ordering_EQ else if (STR_RANK.get(a) <= STR_RANK.get(b)) Ordering_LT else Ordering_GT
  def heads(l: List[a], c: (a, a) => Ordering): List[a] = daGroupHeads(sortQ(l, c), c, Ordering_EQ)
  def dedupQ(l: List[a], c: (a, a) => Ordering): List[a] =
    sortQ(
      daGroupHeads(
        sortQ(l.foldl([], (acc, x) => acc.append({ e: x, i: acc.length() })), (p, q) => c(p.e, q.e)),
        (p, q) => c(p.e, q.e), Ordering_EQ),
      (p, q) => intCmp(p.i, q.i))
    .foldl([], (acc, p) => acc.append(p.e))
  val concreteAsDaml: bool =
    val xs = [2, 0, 1, 1, 0, 2, 1, 0]
    val ys = [21, 13, 25, 11, 30, 17]
    if (ringOut != "concrete") true
    else
      val o = Out_acs.get(made.getOnlyElement())
      and {
        o.ns == sortQ(xs, rpsCmp)
          .concat(heads(xs, rpsCmp))
          .concat(dedupQ(xs, rpsCmp))
          .concat(sortQ(ys, byTen))
          .concat(dedupQ(ys, byTen))
          .concat([
            if (heads([2, 0, 1], rpsCmp).length() == 3) 1 else 0,
            if (heads([3, 1, 3], intCmp).length() == 3) 1 else 0,
          ])
          .concat(sortQ([12, 25, 15, 11, 20], ltgt))
          .concat(heads([3, 1, 2, 7, 6, 5], near))
          .concat(dedupQ([3, 1, 2, 7, 6, 5], near)),
        o.tags == heads(["b", "a#", "aZ", "c", "a#", "a~", "a b"], strCmp),
      }
  val ringAsDaml: bool = rpsAsDaml and concreteAsDaml

  action ringStep = if (Ring_acs.keys().size() == 0) create_Ring else any { Ring_SortRps, Ring_Concrete }
}
