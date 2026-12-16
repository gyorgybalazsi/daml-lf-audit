# Command line

```
lfaudit manifest <dar|dalf>                      zip entries, manifest, packages + hash check
lfaudit inspect  <dar|dalf> [--package NAME|ID] [--detail -2..1] [--width N]
lfaudit raw      <dar|dalf> [--package NAME|ID] [--envelope]
lfaudit check    <dar|dalf> [--all] [--json] [--fail-on SEVERITY]
lfaudit quint    <dar|dalf> [--parties a,b,c] [--amounts 0,10,100] [--multi-party] [--any-value] [--no-merge] [--with DAR,...] [--report] [-o FILE]
lfaudit diagram  <dar|dalf> [the same model options as quint] [-o FILE]
lfaudit trace    <itf.json> [--dar DAR] [--with DAR,...] [--violation PROPERTY] [--title TEXT] [-o FILE]
```

The protos are compiled at build time by [`protox`](https://crates.io/crates/protox)
(pure Rust), so no `protoc` install is needed.

The binary is named in one place (`[[bin]]` in `Cargo.toml`); `check` also
answers to its old name `audit`.
