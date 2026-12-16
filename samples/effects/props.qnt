// Hand-written properties for the effect-merging fixture (issue #46). This
// module imports "./effects": put a copy of it and the model, named
// effects.qnt, in one directory (the tests use target/effects-test/<name>/),
// generated with or without --no-merge (module lfaudit_effects):
//
//   lfaudit quint lfaudit-effects-1.0.0.dar -o effects.qnt
//   quint run props.qnt --main=props --invariant=routeOk --backend=typescript
//
// Hub.Spread, Hub.Route and Hub.Follow fork on flags whose branches create,
// fetch or archive notes, so their paths merge only with both branches'
// effects. The logs record the inputs, so spreadOk, routeOk and followOk
// restate the Daml: a merge that lost an effect, kept one from the branch not
// taken, or swapped two values would violate them. The no* invariants are
// witnesses: Quint must violate each, so each branch is reachable.
module props {
  import lfaudit_effects.* from "./effects"

  // The logs and notes the last step created. A top-level `create` may
  // create any log, so the properties look only at steps that ran the choice.
  val newNotes: Set[int] = Note_acs.keys().exclude(prev_Note_acs.keys())
  val spread: Set[SpreadLog] =
    if (lastAction == "Hub.Spread")
      SpreadLog_acs.keys().exclude(prev_SpreadLog_acs.keys()).map(k => SpreadLog_acs.get(k))
    else Set()
  val routed: Set[RouteLog] =
    if (lastAction == "Hub.Route")
      RouteLog_acs.keys().exclude(prev_RouteLog_acs.keys()).map(k => RouteLog_acs.get(k))
    else Set()

  val followed: Set[FollowLog] =
    if (lastAction == "Hub.Follow")
      FollowLog_acs.keys().exclude(prev_FollowLog_acs.keys()).map(k => FollowLog_acs.get(k))
    else Set()

  def flagged(l: SpreadLog): Set[int] =
    Set(1, 2, 3, 4, 5, 6, 7).filter(n =>
      (n == 1 and l.a) or (n == 2 and l.b) or (n == 3 and l.c) or (n == 4 and l.d)
      or (n == 5 and l.e) or (n == 6 and l.f) or (n == 7 and l.g))

  // Spread creates one note per flag that is set, tagged with its number,
  // and nothing else.
  val spreadOk = spread.forall(l => newNotes.map(k => Note_acs.get(k).tag) == flagged(l)
    and newNotes.size() == flagged(l).size())

  val routeOk = routed.forall(l => and {
    // `x` is the fetched tag when `a`, else 0; the fetch needs `src`,
    // and refuses tag 3.
    if (l.a) prev_Note_acs.keys().contains(l.src) and l.x == prev_Note_acs.get(l.src).tag
      and l.x != 3
    else l.x == 0,
    // `made` is a new note, tagged x or x + 100.
    newNotes == Set(l.made),
    Note_acs.get(l.made).tag == (if (l.b) l.x else l.x + 100),
    // Without `b`, `src` existed and is archived; with it, it is untouched.
    if (l.b) Note_acs.keys().contains(l.src) == prev_Note_acs.keys().contains(l.src)
    else prev_Note_acs.keys().contains(l.src) and not(Note_acs.keys().contains(l.src)),
    // The record value of the third fork.
    l.info.tag == (if (l.b) l.x else 0),
    l.info.fresh == l.b,
  })

  // Follow fetches the link's target only when `a`, and creates nothing else.
  val followOk = followed.forall(l => and {
    if (l.a) prev_Note_acs.keys().contains(l.target) and l.t == prev_Note_acs.get(l.target).tag
    else l.t == 0,
    Note_acs == prev_Note_acs,
  })

  // Witnesses: each must be violated, i.e. each branch is reachable.
  val noSpreadA = spread.forall(l => not(l.a))
  val noSpreadNotA = spread.forall(l => l.a)
  val noRouteA = routed.forall(l => not(l.a))
  val noRouteNotA = routed.forall(l => l.a)
  val noRouteB = routed.forall(l => not(l.b))
  val noRouteNotB = routed.forall(l => l.b)
  // Tag 3 stops only the branch that fetches it.
  val noRouteTag3 = routed.forall(l => prev_Note_acs.keys().contains(l.src)
    implies prev_Note_acs.get(l.src).tag != 3)
  val noFollowA = followed.forall(l => not(l.a))
  // A link to an archived note: the fetch of `a` must not stop `not a`.
  val noFollowStale = followed.forall(l => prev_Note_acs.keys().contains(l.target))
}
