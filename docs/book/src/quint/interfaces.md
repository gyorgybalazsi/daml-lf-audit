# Interfaces and other DARs

## Interfaces and other packages

A choice that exercises, fetches or
creates through an interface is split into one path per modelled template that
implements it, and interface methods and views are evaluated in that
template's instance. Every interface choice a template implements also becomes
an action, `T.I.C` (in the sample, `Iou.Asset.GiveAway`). Templates from other
packages of the DAR are added to the model when a choice of the main package
uses them.

## `--with`: implementers from other DARs

An interface's implementers live
in packages that depend on the interface's package, so the interface's own DAR
never contains them. Splice's token standard is built this way: the
`splice-api-token-*` packages declare interfaces, and `splice-amulet`
implements them. Without implementers, a choice that uses the interface is
dropped ("no modelled template implements …"), and so are the interface's own
choices ("no template in the model implements this interface"). `--with
other.dar` (repeatable, or comma-separated) loads further DARs. Their
templates join the model only as implementers of interfaces the model uses or
declares, and as templates those implementers' choices use. A package that is
already loaded is not loaded again. The header names the DARs given.

Three departures from the ledger come with it. Every DAR carries its own
copy of its dependencies, so the same implementer can arrive in several
versions of one package (Splice's DARs hold 18 versions of `splice-amulet`).
Smart contract upgrades make them one template, so only the highest version
of each implementer joins the model, and contracts created under an older
version are modelled with the newest code. An implementer built against a
different version of the interface's package does not implement that
interface at all, because an interface is identified by its exact package id
and is not upgraded; it contributes nothing, without a warning. And templates
are added in at most 8 rounds (a template's code can use further templates);
a template still missing after that drops the choice that uses it with
"is not modelled (import stopped after 8 rounds)". More implementers also
mean more paths, and a choice is dropped if any implementer's path cannot be
translated, so `--with` can drop a choice that was translated before. In the fixture `samples/iface`, `Wallet.Send` exercises
Token's `Transfer`, and Coin, its implementer, is in `lfaudit-impl-1.0.0.dar`;
Quint finds the owner moving a coin only with `--with`. Pass, in the same DAR,
implements Badge, an interface nothing uses, and joins the model for it
([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)).
