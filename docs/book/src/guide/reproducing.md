# Reproducing the sample

On a machine with `dpm` (SDK 3.7.1):

```
cd daml/sample
dpm build                         # -> .daml/dist/dar-audit-sample-1.0.0.dar (LF 2.3)
dpm build --target=2.dev          # LF 2.dev variant (flag works though not in --help)
dpm damlc inspect .daml/dist/dar-audit-sample-1.0.0.dar
dpm damlc inspect --detail 1 …    # with source locations
dpm damlc inspect --json …        # ArchivePayload with base64 package bytes
dpm damlc inspect-dar --json …
```

`daml.yaml` has `build-options: [-Wno-upgrade-interfaces]`: SDK 3.7.1 rejects
an interface and its implementation in the same package by default (an
upgradeability rule), and the sample keeps both together to stay small.

Package ids are deterministic for a given SDK and source. The committed build
is `d089cfefa76e6092bf0308ff30fb4ae04f3f2ba0c586b3356173899332f4f8c4`
(LF 2.3) and `aeed531e…9737` (LF 2.dev).
