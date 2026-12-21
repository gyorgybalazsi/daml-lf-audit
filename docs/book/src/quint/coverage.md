# Splice coverage: the plan to 355 choices

With `--any-value`, and every other Splice DAR given with `--with`, 121 of
Splice's 355 business choices are still dropped. An interface choice of an
interface package counts as translated when at least one implementer's copy
of it is; the model then has those copies only, not every implementer's.
Each reason has an issue:

| Business choices | Why they are dropped | Plan |
|---|---|---|
| 46 | More than 64 paths, or more than 1,024 forks: mostly forks with a branch that returns several paths, the largest group a `case` on each element of a loop of updates (see below) | Run such a loop one element at a time, so that #46 can merge each element's fork ([#87](https://github.com/gyorgybalazsi/daml-lf-audit/issues/87), design first) |
| 43 | The evaluator's step budget runs out, mostly in `DA.Map` code and long lambdas, and since #54 in the code after a loop over an unknown list | Summarise the expensive functions ([#34](https://github.com/gyorgybalazsi/daml-lf-audit/issues/34)) |
| 5 | A value of the recursive type `AnyValue` that #54's loops do not cover | Approximate it ([#24](https://github.com/gyorgybalazsi/daml-lf-audit/issues/24)) |
| 3 | `if c then x else error ...` inside an expression | Translate exactly, as a guard on `c` ([#25](https://github.com/gyorgybalazsi/daml-lf-audit/issues/25)) |
| 22 | Smaller gaps: expressions too large, templates whose payload is not a record, comparing text, and one suspected evaluator bug | Fix each or split it out ([#29](https://github.com/gyorgybalazsi/daml-lf-audit/issues/29)) |
| 2 | An interface no Splice DAR implements (`splice-api-token-burn-mint-v1`) | None: there is nothing to model |

Reading implementers from other DARs
([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)) unblocked 64
choices, but most of them then met the next limit: it added 21, and lost 2
that were translated before (`WalletAppInstall_TransferInstruction_Reject` and
`_Withdraw` in `splice-wallet`, now dropped for `AnyValue` in a newly loaded
implementer), a net 19. Stopping recursion over unknown lists
([#28](https://github.com/gyorgybalazsi/daml-lf-audit/issues/28)) took 16
choices off the budget, but all 16 then met the next gap (13 in #33, 3 in
#29), so the count stayed at 229. Party lists with an unknown branch
([#33](https://github.com/gyorgybalazsi/daml-lf-audit/issues/33), Splice's
extra executors read from metadata) then took 13 off the list: one is
translated, and the other 12 meet the next gap, which also reorders the
reasons of a few others, so the count is 230. Merging paths whose branches
only check something ([#27](https://github.com/gyorgybalazsi/daml-lf-audit/issues/27))
took 8 off the path limit and translated 5 more (235); of the other 3, 2 now
exhaust the budget and 1 is too large. Merging branches that change the
ledger ([#46](https://github.com/gyorgybalazsi/daml-lf-audit/issues/46)) took
10 more off the path limit, but none is translated yet: 7 stop at
`INT64_TO_TEXT`, 2 at sorting a list of unknown length and 1 at the budget. It also cut the paths of the choices already
translated with `--any-value` by a fifth (6,933 to 5,476). Translating `show`
on an `Int` ([#50](https://github.com/gyorgybalazsi/daml-lf-audit/issues/50))
let the 9 choices that stopped there run on, but none is translated yet: 7
(Splice's entry, subscription and renewal payments) stop at text joined to an
unknown text, and 2 at `AnyValue`. An experiment showed that the 7 would then
pass 64 paths. Loops over lists of unknown length
([#54](https://github.com/gyorgybalazsi/daml-lf-audit/issues/54)) took 17
choices off `AnyValue`, and the 7 whose loop ran over a list made of joined
text (that text is still unknown, so #52 stays open), but none is translated yet:
16 then exhaust the budget and 8 pass 64 paths, so the count stays at 235. The
loop that met them is a `mapA` over contract ids read out of an `AnyValue` in
a choice context (Splice's token standard), and the code after it is what
costs (#34). Paths and budget are now 86 of the 120, so they decide
how far coverage gets. They are limits of the translator itself, so
fixing them helps both modes. Interface choices (55 of 101 translated) and
archives have the same reasons. Among interface choices the budget is now the
largest group (26), where `AnyValue` was (28 before #54, 4 after).

A translated choice can still leave out long lists, and is then listed as
"Bounded". Since list arguments count too
([#58](https://github.com/gyorgybalazsi/daml-lf-audit/issues/58)), 37 of the
214 business choices that the main packages translate themselves with
`--any-value` are bounded (25 before), as are 31 of their 114 creates (none
before) and 34 of their 55 interface choices (14 before). Nothing was
translated or dropped differently.

Sorting and deduplicating lists of unknown length
([#70](https://github.com/gyorgybalazsi/daml-lf-audit/issues/70)) matter most
in the default mode, where such a sort drops the choice: 53 of the 369
business choices (interface copies counted once) stopped there. 17 of them
are now translated, so 229 of the 369 are (212 before); among the main
packages' own, 195 of 319 business choices (179), 111 creates (104) and 39
interface choices (38). Of the other 36, 26 still stop at a sort, because the
helper call or the list itself is too large and the action is translated
again as before; 7 meet `AnyValue`, and 3 compare structured values, or text
outside a sort, with `<=`. With `--any-value` the counts do not move (214
business choices, 114 creates, 55 interface choices, 170 archives), because a
sort there was already an unknown value. Precision does: 28 actions are still
approximated because of a sort, down from 50, and 55 are approximated at all,
down from 77 (interface copies counted once, creates included).

Listing a map or a set in Daml's key order
([#74](https://github.com/gyorgybalazsi/daml-lf-audit/issues/74)) is a
correctness fix, but it also moved the counts. The keys now go through one
helper call with a comparison declared once per key type, where the old fold
repeated the map for its values, so expressions are smaller and fewer actions
meet the size limit. In the default mode 230 of the 369 business choices are
translated (229 before); among the main packages' own, 201 of 319 business
choices (195) and 112 creates (111). With `--any-value` the counts stay at
248 business choices, and one more create is translated (115); no action is
approximated because of a sort any more, so 33 actions are approximated at
all, down from 56. These two counts take each action name once across all 34
runs (an interface choice once, creates included), so the baseline is 23 and
56 where the paragraph above, counted per main package, has 28 and 55. No action translated before is lost in either mode.
`DA.Map.toList` itself stayed dropped: it zips two lists of unknown length
([#78](https://github.com/gyorgybalazsi/daml-lf-audit/issues/78)).

A profile of the budget drops
([#34](https://github.com/gyorgybalazsi/daml-lf-audit/issues/34)) counted
each evaluation step against the standard library or Splice function whose
code it runs. It found 45 business choices out of budget with `--any-value`.
17 of them reach the budget only through the test token's implementations
(`splice-test-token-v2`). Of the other 28, the largest group, 8, spends it in
`DA.Map` functions: `fromList`, `merge`, `union` and map equality. The last
three list the map's entries with `toList`. The evaluator now writes
`zip (keys m) (values m)`, which is `toList`, as one call of the Quint helper
`daMapPairs`. This also closes #78.

With `--any-value` that translates 4 more business choices (252 of 369):
- splitwell's two `InitiateTransfer` choices, which exhausted the budget;
- `AmuletConversionRateFeed_Update` and `BatchedMarkersProxy_CreateMarkersV2`,
  which had more than 64 paths.

The default mode translates 1 more (231). Budget drops fall from 45 to 41 with
`--any-value` and from 15 to 11 by default. The two `TransferFactory_Transfer`
choices that left the budget now stop at `AnyValue` (#24).

Choices dropped by default as "a conditional exception inside an expression"
(#78's reason) stay at 6: none of them was a `toList`.

Summarising `fromList` and `union` the same way gained nothing. The maps they
build in `AmuletRules_SetConfig` and `DsoRules_SetSynchronizerNodeConfig` are
too large as expressions. A `zip` of keys and values under an `if` (two lists
that each choose between two maps on one condition) still runs Daml's
definition
([#83](https://github.com/gyorgybalazsi/daml-lf-audit/issues/83)).

No action translated before is lost in either mode. Some change their paths
or stop being bounded, because `DA.Set.toList` (built on `Map.toList`) and
`Map.toList` no longer unroll a list up to the list bound. The fixture's
`Book.SetToList`, `Smallest`, `LegKeys` and `TagKeys` are no longer bounded,
and neither are Splice's `GovernanceLockTransfer` `TransferInstruction_Reject`
and `_Withdraw`. `FeaturedAppRight_CreateActivityMarker` goes from 5 paths
to 1. The counts here take each action name once over the 34 runs, and the
script counts 370 business choices where the chapter keeps 369.

What forks the choices with more than 64 paths
([#76](https://github.com/gyorgybalazsi/daml-lf-audit/issues/76))? The same
error also fires when one action forks more than 1,024 times, merged or not
(since [#100](https://github.com/gyorgybalazsi/daml-lf-audit/issues/100),
counting only forks that keep both sides: one whose other side aborts adds a
check, not a path, and one whose two sides both abort ends the path; such
forks are then bounded only by the evaluation budget and the size limit). A
scratch build logged, for each of these choices, the forks that the merges of
#27 and #46 left unmerged and how many paths each produced. It logged only
forks where both branches return at least one path.

On `splice-amulet`, a second build classified each unmerged fork. All of them
had a branch that returned several paths, the only case #46 never merges.
Elsewhere a few forks returned one path on each side and still stayed
unmerged, because #46's other conditions failed. Examples are
`ClaimExpiredRewards`, `BuyTrafficRequest_Complete` and
`MintingDelegation_AssignAndMint`.

A choice is filed below under the fork that produced the most paths. Four
choices logged no such fork, so they are placed by what they do; they likely
met the 1,024-fork limit instead. These are an `AllocationFactory_Allocate`,
an `AllocationRequest_Reject`, and the two proxies' `AllocationFactory_Allocate`.

| Group | --any-value | default | What forks |
|---|---|---|---|
| Amulet's transfer inputs | 14 | 10 | a `case` on each transfer input inside a loop of updates; the rest of the loop runs inside every alternative |
| Interface implementers | 4 | 2 | one path per implementer: `Holding` (3 to 8 implementers) and `AllocationFactory` |
| `--any-value` alternatives and map lookups | 10 | 0 | ANS and subscription payment collection, `ExpireAmuletAllocations` |
| Weights and beneficiaries | 6 | 2 | `WalletUserProxy`'s choices |
| Loops up to the list bound | 7 | 6 | `ClaimExpiredRewards`, `ConvertFeaturedAppActivityMarkers` and others |
| Other | 5 | 0 | allocation cancels and the V2 `ExpireAmuletAllocations` |

A higher cap is not the fix. At 512 paths, and again at 2048 (the fork limit
raised with it), no choice is dropped for paths. With `--any-value`, 39 of the
46 then exhaust the evaluation budget exploring their paths. 4 are translated,
and 3 meet other limits. By default, 16 of the 20 exhaust the budget, 2 are
translated and 2 stop at `AnyValue`. That gains 4 business choices with
`--any-value` (256 of 369) and 2 by default (233), the same at both caps.

For the largest group, the loop should run one element at a time. Each
element's `case` then forks into one path per branch, which #46 can merge
before the next element runs, unless its other conditions fail. That gains at
most the group's 14 (10 by default), and needs a design document first
([#87](https://github.com/gyorgybalazsi/daml-lf-audit/issues/87)).

Which limit stops the sorts that still dropped
([#77](https://github.com/gyorgybalazsi/daml-lf-audit/issues/77))? After #74
and #34 only 8 business choices stopped at "sorting or deduplicating a list of
unknown length" by default (26 when #77 was filed), and 2 with `--any-value`.
Each had met a limit with the sort helpers first, and was translated again
without them, as before #70, where the sort stopped it. None of the limits was
the size of the helper call. Six had more than 64 paths:
`AppPaymentRequest_Accept`, `MintingDelegation_AssignAndMint`,
`WalletAppInstall_ExecuteBatch` and `WalletUserProxy`'s three
`TransferInstruction` choices, all of which run Amulet's transfer. Two
exhausted the budget: `DsoBootstrap_Bootstrap` and
`DsoRules_AdvanceOpenMiningRounds`. With `--any-value`,
`AcceptedAppPayment_Collect` and `TransferInProgress_CompleteTransfer` exhausted
the budget too. The report now names the limit the helpers met when the retry
stops only at the sort, because that limit is what keeps the choice out. The
counts stay at 231 of 369 by default and 252 with `--any-value`; by default 26
business choices now have more than 64 paths (20 before) and 13 exhaust the
budget (11), and with `--any-value` 43 exhaust the budget (41). These choices
wait for #87 and #34. The issue's suggestion, writing the sorted list once as a
Quint `val` rather than repeating it in the helper call, would gain none of
them, because none is stopped by the size of an expression. The other 18 of the
26 that stopped at a sort when #77 was filed no longer do since #74 (map and
set keys through one helper call) and #34 (`toList` summarised); they now
translate or stop elsewhere.
The budget row of the table above counts 43, from this measurement; it said
40 before, one fewer than #34's own count of 41, so the rows now add up to
121.

`DA.Text` on text from the ledger
([#71](https://github.com/gyorgybalazsi/daml-lf-audit/issues/71)): 36 business
choices were dropped by default at `EXPLODE_TEXT`, which every `DA.Text`
function that reads a text's characters calls. In Splice's own code these are
length limits (`requireTextLength` in `TextLimits`, the validator license's
metadata, CometBFT node limits, a vote reason's URL and body, the wallet's
tracking ids and transfer offer descriptions), an `isPred` check of a
governance lock's subject, and parsing (`splitOn` and `stripPrefix` of a
traffic purchase memo and of a governance lock request, `isPrefixOf` of the
token standard's memo prefix, ISO 8601 timestamps). Now `explode` of an
unknown text reads the model's table of code points, and text compares by
rank everywhere. 8 of the 36 are translated: 239 of 369 business choices by
default (231 before), among the main packages' own 210 of 319 (202) and 115
creates (112). The other 28 meet the next gap: 20 build a new text
(`IMPLODE_TEXT`, from `splitOn`, `stripPrefix` and the like), 5 exhaust the
budget, 2 need `VoteRequest`, and 1 converts text to code points. With
`--any-value` an exploded unknown text, and an ordering of texts outside a
sort, stay unknown values, because on the model's texts (party names) a
length limit never fails, and the count stays at 252 with the same 39
actions approximated. Only literal texts are now exploded exactly there; with
that, 4 choices that stopped at "application of a non-function" (#81) and one
that exhausted the budget now stop at more than 64 paths (51, up from 46; the
budget 42, down from 43). By default 26 business choices have more than 64
paths, as before, and 18 exhaust the budget (13). No choice translated before
is lost in either mode.

Values of different forms on a fork's two sides
([#87](https://github.com/gyorgybalazsi/daml-lf-audit/issues/87), design in
[87-joining-branch-values.md](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/docs/design/87-joining-branch-values.md)):
a fork whose branches update contracts merged only when the two values had the
same shape. A summary field that is `0.0` on one side and a computed amount
on the other, or `None` against `Some`, kept the fork as two paths, and in a
loop the paths multiplied. Each side of such a part is now written whole in
its branch. That translates 3 more business choices by default (242 of 369)
and 4 more with `--any-value` (256 of 369): `AmuletRules_ClaimExpiredRewards`,
`DsoRules_ClaimExpiredRewards` and `DsoRules_MergeValidatorLicense`, and with
`--any-value` also `DsoRules_GarbageCollectAmuletPriceVotes`. All four are
bounded (their argument holds a list), and with `--any-value` the last two
are also approximated (`EXPLODE_TEXT` and a `<=` on text). 16 choices
translated before have fewer paths by default and 17 with `--any-value`; none
is lost, newly bounded or newly approximated. In the design's prototype,
which had no retry, 18 of the 26 choices that had more than 64 paths by
default passed that limit but stopped at "translation too large", because
each part written whole repeats what the parts before it read. An action that meets a limit after such a join is translated again
without it, as before #87, so those choices keep their earlier reason: more
than 64 paths for 24 business choices by default (26 before) and 49 with
`--any-value` (51), the budget for 17 (18) and 40 (42). Amulet's transfer is
among them. In the design's scratch runs, with every fork merged it met the
fork count, then the action's size, then the budget; the likely cause is
that each input's summary is written again inside the next input's fork.
#87 stays open for it.

Deciding a comparison by its Daml type
([#95](https://github.com/gyorgybalazsi/daml-lf-audit/issues/95)): before,
`<=` and its kin were written only when an operand's Quint text did not start
with `{` or `[`, so a Numeric field read from an updated record
(`{ ...r, amount: x }.amount`) dropped the choice by default and approximated
it with `--any-value`. That translates 1 more business choice by default (243
of 369), `BatchedMarkersProxy_CreateMarkersV2`, which is bounded; with
`--any-value` the count stays at 256, and the same choice is no longer
approximated. No choice is lost, and none has more or fewer paths.

Calls of functions outside the Daml standard library as Quint `pure def`s
([#104](https://github.com/gyorgybalazsi/daml-lf-audit/issues/104), see
[Functions as pure defs](translation.md#functions-as-pure-defs)) translate 1
more business choice in each mode, `OTCTrade_RequestAllocations` (bounded):
244 of 369 by default and 257 of 369 with `--any-value`. No choice is lost,
none has more or fewer paths, and no bound or approximation moves. Because
that choice now runs further, the token-standard packages that load the
trading app with `--with` import a few more templates (`GovernanceLock`,
`AmuletTransferInstruction`, ...), so the number of create actions grows.
The models are smaller: splice-amulet's 4.2 MB become 3.4 MB by default
(6.5 → 5.7 MB with `--any-value`), and splice-dso-governance's 9.0 MB become
7.4 MB (13.4 → 11.8 MB).

Writing an action's paths as a tree
([#105](https://github.com/gyorgybalazsi/daml-lf-audit/issues/105), see
[From the DAR to a Quint model](translation.md)) changes no count: 244 of
369 by default and 257 of 369 with `--any-value`, the same paths, bounds and
approximations. It changes the size. The 34 models together shrink from
104.5 MB to 102.3 MB by default and from 178.9 MB to 161.0 MB with
`--any-value`. An action with forks shrinks by up to half: in
splice-api-token-allocation-instruction-v2's model,
`LockedAmulet_ExpireAmuletV2` falls from 0.12 to 0.06 MB by default, and
`AmuletAllocationV2`'s `Allocation_Cancel` from 1.4 to 0.9 MB with
`--any-value` (sizes of the action's body). Merging (#27) already
leaves most actions with one path, and the largest actions are single
paths, for example `OTCTrade_Archive` and
`OTCTrade_AllocationRequest_Archive` at 6.3 to 6.4 MB, which the tree does
not touch. What makes those large is one value written out in full where
it is used, which is a question for the next stage, not for the tree.

Cheaper merged forks
([#100](https://github.com/gyorgybalazsi/daml-lf-audit/issues/100)) translate
6 more business choices with `--any-value`, 263 of 369, all bounded and
approximated: `TransferCommand_Send`, `TransferPreapproval_Send` and
`TransferPreapproval_SendV2` (the Amulet transfer's callers),
`MintingDelegation_Mint`, `Allocation_Cancel` and `AllocationRequest_Reject`.
By default the count stays at 244. No choice is lost, and no path, bound or
approximation moves. Each fix turned off in turn, with `--any-value`:
writing a merged fork once (one `val r` instead of `ok` and `j`, see
[Merging paths](merging-paths.md)) gives the four transfer and minting
choices (259 without it); counting only forks that keep both sides gives
`Allocation_Cancel` and `AllocationRequest_Reject` (261 without it); writing
a joined operand of `+`, `-` or an Int64 `*` as one Quint `if` gains nothing
on Splice, but turns the exponential chain of the `forks` fixture's
`Desk.Spend` into one expression. An operand whose branches, up to 8 levels
of `if`, are all known numbers is still applied branch by branch, so each
branch keeps a known result.

`IMPLODE_TEXT`
([#109](https://github.com/gyorgybalazsi/daml-lf-audit/issues/109)) now
concatenates a known list of known texts, where before any choice that
reached it was dropped. On Splice this changes no count (244 by default,
263 with `--any-value`): each of the 20 choices that stopped at
`IMPLODE_TEXT` by default imploded pieces of an unknown text, a party list
read from metadata and split on `","` (`partiesFromMeta`), and Quint strings
cannot be concatenated. Those choices now stop at the same reason as
`APPEND_TEXT`, "text concatenation of symbolic text", which `--any-value`
approximates as before.

Unfolding recursive variants one level
([#113](https://github.com/gyorgybalazsi/daml-lf-audit/issues/113)) lets a
`case` on Splice's `AnyValue` translate, as when a choice reads a contract
id out of its choice context. Only the values inside an `AV_List` or
`AV_Map` stay unknown. Over all 34 packages the count does not move (244 of 369 by default,
263 with `--any-value`),
because the interface choices it unblocks reach the token-standard example
implementations, which then stop at other limits. Without the five example
packages (#55, measured over the other 29 packages as both the choices
counted and the `--with` set) it gains 10 by default (228 to 238 of 338) and none with `--any-value`
(258 of 338). With `--any-value` nine choices are now translated without
approximation that were approximated before (exact over the model's
domains: a text read out of a payload is one of `PARTIES`).
`Allocation_Settle` reads a contract id out of an `AV_ContractId`, whose
`AnyContract` no template implements, and fetches through it after a
coercion; that payload stays unknown, so the choice is still left out. The
Amulet transfer gets past `AnyValue` and then stops at the budget and at
the size limit.

`DA.Text.splitOn` of an unknown text
([#117](https://github.com/gyorgybalazsi/daml-lf-audit/issues/117)) is, by
default, a lookup in a table of the pieces of every string of the model (see
[From the DAR to a Quint model](translation.md)), instead of an implode of
slices of the text's code points, which Quint cannot write. 16 of the 18
business choices that stopped at "text concatenation of symbolic text" in
the 29 packages without the examples got there through `partiesFromMeta`
(the extra executors of an allocation, split on `","`). Over the 29 packages
the count rises by 9 by default, from 238 to 247 of 338: the `Allocation`
interface's `Allocation_Cancel` and `Allocation_Withdraw` (V1 and V2), the
wallet and proxy choices that call `Allocation_Withdraw`, and
`AmuletAllocation_DsoExpire`. 8 of the 9 are bounded, by the loop over the
parties. No Splice string holds a `,`, so by default the metadata text is
always one piece and these choices are modelled with exactly one extra
executor (see the translation chapter). The other 7 of the 16 stop at the
next limit: 4 at more than 64 paths, 1 at a contract id of `AnyContract`,
1 at `translation too large` and 1 at `TEXT_TO_NUMERIC`. Over all 34 packages it rises by 5, from 244 to 249 of 369 (the
proxy and wallet choices still reach the test token there). `--any-value`
does not change (258 of 338, 263 of 369), and no choice is lost, nor does any
path count move. The 2 direct drops left are splitwell's `InitiateTransfer`
choices, which `show` a party (`"'" <> p <> "'"`). The 7 payment choices
whose list of events is unknown because a `DA.Map` value holds a joined text
are [#116](https://github.com/gyorgybalazsi/daml-lf-audit/issues/116): in a
scratch run that let every joined text through (unsound, a ceiling only),
they stopped at more than 64 paths.

Reading a contract's `ensure`
([#34](https://github.com/gyorgybalazsi/daml-lf-audit/issues/34), see
[From the DAR to a Quint model](translation.md#what-a-contracts-ensure-says))
gives 8 more business choices in both modes. Of the 20 choices of the 29
packages without the examples that exhausted the evaluation budget by
default (21 with `--any-value`), a profile of the steps by function showed
no single cause: `DA.Map` union and insert, list concatenation, `mapA`,
`getValueAsOf` and comparisons each led a few. `getValueAsOf` reads the
`AmuletRules` config schedule, whose `futureValues` its `ensure` keeps
empty; once that list is `[]`, 8 choices translate:
`AmuletRules_AdvanceOpenMiningRounds`, `AmuletRules_Bootstrap_Rounds`,
`AmuletRules_ConvertFeaturedAppActivityMarkers`,
`AmuletRules_UpdateExternalPartyConfigStates`, `DsoBootstrap_Bootstrap`
and the three `DsoRules` choices that call them. 4 of the 8 are bounded.
Over the 29 packages the count rises from 247 to 255 of 338 by default and
from 258 to 266 with `--any-value`; over all 34, from 249 to 257 and from
263 to 271 of 369. No choice is lost and no path count moves. Budget drops
fall from 20 to 10 by default and from 21 to 11 with `--any-value` over the
29 packages; the others move on to the path limit. A budget eight times as
large, tried in a scratch run on the code before this change, gains only 2 in each mode: most of the
remaining budget drops then pass 64 paths.

"Application of a non-function"
([#81](https://github.com/gyorgybalazsi/daml-lf-audit/issues/81)) was a
contract key query: Splice's `GovernanceLock` code calls `lookupNByKey`,
which compiles to Daml-LF's `QueryNByKey`, an update that takes the number
of contracts and the key as arguments (as `FetchByKey` takes the key;
`typeOfUpdate` in Canton's
[`Typing.scala`](https://github.com/digital-asset/canton/blob/main/community/daml-lf/validation/src/main/scala/com/digitalasset/daml/lf/validation/Typing.scala)). The evaluator applied that update and
had no name for what went wrong. Contract keys are not modelled, so the 10
business choices with `--any-value` that reach it (transfer instructions and
factories through `GovernanceLockTransfer`, the token-standard
`AccountConfig`, wallet and proxy choices) are still left out, now with the
reason "contract key updates", which running any other key update already
gave. No count moves (257 and 271 of 369); by default these choices stop
earlier, at other limits.

Writing a loop that changes the ledger as one Quint `foldl`
([#57](https://github.com/gyorgybalazsi/daml-lf-audit/issues/57), see
[Loops as folds](translation.md#loops-as-folds)) takes such loops past the
path limit and the list bound. Over all 34 packages the count rises from
257 to 262 of 369 by default and from 271 to 275 with `--any-value`; over
the 29 packages without the examples, from 255 to 261 of 338 and from 266
to 270. No choice is lost and no path count grows. By default the gains
are `AmuletRules_Amulet_ExpireTransferInstructions`,
`ExternalPartyAmuletRules_ExpireAmuletAllocations` and
`DsoRules_ExpireAmuletAllocations` (their steps exercise through an
interface, one path per implementer), `DsoRules_SetSynchronizerNodeConfig`,
and the token standard's `AllocationFactory_Allocate` and
`TransferFactory_Transfer` (counted once each as interface choices).
With `--any-value` the gains include `AmuletRules_Transfer`, the Amulet
transfer, whose loop over its inputs was the largest single cause of the
64-path drops ([#76](https://github.com/gyorgybalazsi/daml-lf-audit/issues/76)).
A scratch run that cut every such loop to one element gave the ceiling
for this change: 262 and 279. The 4 choices `--any-value` misses
(`ExpireAmuletAllocations` there, `AllocationRequest_Reject`, the V2
`AllocationRequest_Accept` and `_Reject`) fork on an unknown value inside
the step, which the fold leaves unrolled; they stop at 64 paths or the
evaluation budget.
