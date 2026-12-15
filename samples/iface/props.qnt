// Hand-written property for the `--with` fixture (issue #26). The model is
// generated from lfaudit-iface-1.0.0.dar (the Token interface and a Wallet
// that uses it), with the implementer Coin taken from lfaudit-impl-1.0.0.dar:
//
//   lfaudit quint samples/iface/lfaudit-iface-1.0.0.dar --with samples/iface/lfaudit-impl-1.0.0.dar -o samples/iface/iface.qnt
//
// Without --with the model has no Coin, and Wallet.Send and the Token
// choices are left out ("no modelled template implements Token").
//
//   quint run props.qnt --main=props --invariant=onlyIssuerRemovesCoin --backend=typescript
module props {
  import lfaudit_iface.* from "./iface"

  // Only a coin's issuer takes it off the ledger. Token's Transfer, reached
  // directly or through Wallet.Send, lets its owner do it.
  val onlyIssuerRemovesCoin = prev_Coin_acs.keys().forall(k =>
    Coin_acs.keys().contains(k) or lastActor == prev_Coin_acs.get(k).issuer)

  // A witness, not a safety property: Wallet.Send, which fetches and
  // exercises a coin through the Token interface, can fire. A model that
  // dropped it would satisfy this.
  val sendNeverFires = lastAction != "Wallet.Send"
}
