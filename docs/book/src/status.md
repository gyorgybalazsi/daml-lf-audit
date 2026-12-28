# Status: an ongoing experiment

This is a research prototype, started in November 2026. What it shows so far:

* **The decoder agrees with the compiler.** `lfaudit inspect` reproduces
  `damlc inspect` token for token on the sample package, an LF 2.dev build and
  all of `daml-stdlib` ([`.dalf` vs `damlc inspect`](daml-lf/inspect.md)). Only Daml-LF 2 (Daml SDK 3.x) is decoded.
* **The static checks find the planted bugs.** On the sample, all five planted
  bugs are reported at the right source lines, with no finding on the safe
  `Iou` ([Security checks](checks/static-checks.md)). On real code they map the attack surface rather than
  decide what is a bug: most of what they flag in Splice is by design.
* **Generated Quint models turn bugs into concrete attack traces.** The
  choices are never modelled by hand. The properties are, and for the vault
  benchmark so are its start state and step. On the sample, Quint finds a
  `Duplicate` that mints, and a `Merge` that mints for another issuer. When
  contracts are shared by explicit disclosure, it also finds a `Redeem` by a
  party that only saw the contract. On our own vault benchmark, it tells both
  buggy variants apart from the correct one. One leaves a duplicate vault. The
  other was never emptied in 2,000 random runs, while the correct one was
  ([Properties and results](quint/properties.md), [the vault benchmark](quint/vault.md)).
* **On real code, a growing share of the choices is translated.** Across the
  34 main packages of Canton Network's
  [Splice](https://github.com/canton-network/splice), `lfaudit quint`
  translates 184 of 355 business choices into the model, up from 0 at the
  start. With `--any-value`, which approximates values it cannot compute, the
  number is 210 ([#6](https://github.com/gyorgybalazsi/daml-lf-audit/issues/6)),
  229 when interface implementers are read from the other Splice DARs
  with `--with` ([#26](https://github.com/gyorgybalazsi/daml-lf-audit/issues/26)),
  230 with party lists read from metadata
  ([#33](https://github.com/gyorgybalazsi/daml-lf-audit/issues/33)), and 235
  when an `if` whose branches only check something becomes one path
  ([#27](https://github.com/gyorgybalazsi/daml-lf-audit/issues/27)).
  Merging the branches that change the ledger too
  ([#46](https://github.com/gyorgybalazsi/daml-lf-audit/issues/46)) takes 10
  more choices past the path limit, but each then stops at another gap, so the
  count stays at 235, as it does once `show` on an `Int` translates
  ([#50](https://github.com/gyorgybalazsi/daml-lf-audit/issues/50)) and once
  a loop over a list of unknown length runs up to a bound
  ([#54](https://github.com/gyorgybalazsi/daml-lf-audit/issues/54)): the
  choices it reaches then exhaust the evaluation budget or exceed 64 paths.
  Counted over all 369 business choices of the 34 packages, by default and
  with `--any-value`, the count is 262 and 275 since a loop that changes the
  ledger is one Quint fold
  ([#57](https://github.com/gyorgybalazsi/daml-lf-audit/issues/57)); the
  steps in between are in [Splice coverage](quint/coverage.md).
  No properties have been checked on Splice yet.

Still open:

* **Whether it scales to a whole real application is unproven.** 107 Splice
  business choices are still left out of the model by default (94 with
  `--any-value`), and a choice left out can
  hide a violation. The plan to close that gap is in [Splice coverage](quint/coverage.md).
  The models are also large: one Splice package gives 7.8 MB of Quint, which
  Quint's typechecker did not finish in 50 minutes
  ([#6](https://github.com/gyorgybalazsi/daml-lf-audit/issues/6)).
* **Proofs cover the sample only.** On the sample, `safeIou` (no mint, no
  theft for `Iou`) is proved in Lean for every reachable state of the model,
  through Quint's Veil backend ([Proofs with Veil and Lean](quint/veil.md)),
  and `lfaudit lean` proves that `Iou.Split` keeps the amounts and keeps
  stored numbers in range ([Theorems about one choice](quint/lean.md)).
  Elsewhere a clean Quint result is evidence, not proof: the simulator
  samples random runs. Veil's SMT checks refuse the generated models
  ([#127](https://github.com/gyorgybalazsi/daml-lf-audit/issues/127)), and a
  direct Daml-LF to Lean translation is
  [#131](https://github.com/gyorgybalazsi/daml-lf-audit/issues/131). Its spike
  ([report](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/docs/design/131-plain-lean.md))
  proved, with generated proofs and no Claude, that a choice Quint drops keeps
  the amounts. Its translator is now `lfaudit plain-lean`
  ([From the DAR to plain Lean](lean/plain-lean.md)): every sample DAR's file
  type-checks, and 23 of Splice's 34 package names do; it states no theorem
  yet ([#139](https://github.com/gyorgybalazsi/daml-lf-audit/issues/139)).
* **Authorization is enforced, but not yet recorded.** Every action in the
  model is guarded by Daml's authorization rules. The model does not yet
  record whose authority each nested action used, or who learns which
  contract through divulgence, so properties about those cannot be written yet
  ([#9](https://github.com/gyorgybalazsi/daml-lf-audit/issues/9)).

The open work is tracked in the
[issues](https://github.com/gyorgybalazsi/daml-lf-audit/issues).
