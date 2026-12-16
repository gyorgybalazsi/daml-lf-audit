# What is in a DAR

A DAR is a zip file (JAR layout). For the sample:

```
META-INF/MANIFEST.MF                    Main-Dalf, Dalfs, Sdk-Version, Name, Format: daml-lf
<name>-<pkgid>/<name>-<pkgid>.dalf      the main package, compiled
<name>-<pkgid>/daml-stdlib-3.7.0-<id>.dalf      every dependency, compiled, one .dalf each
<name>-<pkgid>/daml-prim-<id>.dalf              (30 dependency packages even in this tiny project)
<name>-<pkgid>/Bank/Sloppy.daml         the source code
<name>-<pkgid>/Bank/Sloppy.hi / .hie    GHC interface files (compiler/IDE only)
<name>-<pkgid>/data/<name>.conf         package database config for the compiler
```

`lfaudit manifest <dar>` lists all of it, with each package's id, LF version,
hash check and whether it is the main package, an SDK package or a third-party
dependency.

Points that matter for an audit:

* **Only the `.dalf` files are uploaded to and executed by the ledger.** The
  `.daml` sources in the DAR are a convenience copy. Nothing checks that they
  match the `.dalf`, so a review based only on the shipped source can be
  misled. Review the `.dalf` (or check that a build from the reviewed source
  produces the same package id).
* **The package id is the SHA-256 of the package bytes**, so it identifies the
  code exactly. If you audit package `d089cf…` and the ledger runs package
  `d089cf…`, it is the same code. Participants recompute the hash on upload; a
  modified `.dalf` gets a new id. `lfaudit` recomputes it too and reports
  `package-hash-mismatch` (test: `tampered_dalf_is_detected`).
* **All dependencies are included, compiled.** You can audit third-party
  libraries the same way, see exactly which versions are linked (Splice's
  `splice-amulet` DAR ships two different `daml-stdlib` builds, 3.4.11 and
  3.3.0), and spot packages compiled for LF `2.dev`, which production ledgers
  reject.
