// Hand-written properties for the joins fixture (issue #87). This module
// imports "./joins": put a copy of it and the model, named joins.qnt, in one
// directory (the tests use target/joins-test/<name>/), generated with or
// without --no-merge (module lfaudit_joins):
//
//   lfaudit quint lfaudit-joins-1.0.0.dar -o joins.qnt
//   quint run props.qnt --main=props --invariant=tallyOk --backend=typescript
//
// Desk.Tally, Desk.Build and Desk.Apply fork on values whose branches return
// parts of different forms. The logs record the inputs, so tallyOk, buildOk
// and applyOk restate the Daml: a join that swapped two branches' values or
// lost one would violate them. The no* invariants are witnesses: Quint must
// violate each, so each branch is reachable.
module props {
  import lfaudit_joins.* from "./joins"

  val newNotes: Set[int] = Note_acs.keys().exclude(prev_Note_acs.keys())
  def newOf(acs: int -> a, prev: int -> a, name: str): Set[a] =
    if (lastAction == name) acs.keys().exclude(prev.keys()).map(k => acs.get(k)) else Set()
  val tallied: Set[TallyLog] = newOf(TallyLog_acs, prev_TallyLog_acs, "Desk.Tally")
  val built: Set[BuildLog] = newOf(BuildLog_acs, prev_BuildLog_acs, "Desk.Build")
  val applied: Set[ApplyLog] = newOf(ApplyLog_acs, prev_ApplyLog_acs, "Desk.Apply")

  // Daml's fold, restated: a Coin adds to the total and is the first amount
  // if none is yet; a Skip changes nothing.
  pure def expected(items: List[Item]): { total: int, first: Set[int] } =
    items.foldl({ total: 0, first: Set() }, (acc, it) => match it {
      | Item_Coin(x) => { total: acc.total + x, first: if (acc.first == Set()) Set(x) else acc.first }
      | Item_Skip => acc
    })
  pure def coins(items: List[Item]): List[int] =
    items.foldl([], (acc, it) => match it { | Item_Coin(x) => acc.append(x) | _ => acc })
  pure def isSkip(it: Item): bool = match it { | Item_Skip => true | _ => false }
  pure def isCoin(it: Item): bool = match it { | Item_Coin(_) => true | _ => false }

  val tallyOk = tallied.forall(l => and {
    l.summary == expected(l.items),
    // A coin of 0 aborts the choice, so no log holds it.
    l.items.select(it => it == Item_Coin(0)).length() == 0,
    // One note per Coin, with its amount.
    newNotes.size() == coins(l.items).length(),
    newNotes.map(k => Note_acs.get(k).amount) == coins(l.items).foldl(Set(), (s, x) => s.union(Set(x))),
  })

  val buildOk = built.forall(l => and {
    l.count == (if (l.a) 2 else 0),
    l.total == (if (l.a) prev_Note_acs.get(l.src).amount else 0),
    l.first == (if (l.a) Set(prev_Note_acs.get(l.src).amount) else Set()),
    if (l.a) prev_Note_acs.keys().contains(l.src)
      and newNotes.map(k => Note_acs.get(k).amount)
        == Set(prev_Note_acs.get(l.src).amount, prev_Note_acs.get(l.src).amount + SCALE)
    else newNotes == Set(),
  })

  val applyOk = applied.forall(l => l.out == (if (l.a) l.n + 1 else l.n * 2))

  val allOk = tallyOk and buildOk and applyOk

  // Witnesses.
  val noCoinAndSkip = tallied.forall(l => not(l.items.select(isCoin).length() > 0 and l.items.select(isSkip).length() > 0))
  val noTwoCoins = tallied.forall(l => l.items.select(isCoin).length() < 2)
  val noFullBuild = built.forall(l => l.count < 2)
  val noEmptyBuild = built.forall(l => l.count > 0)
  val noApplyA = applied.forall(l => not(l.a))
}
