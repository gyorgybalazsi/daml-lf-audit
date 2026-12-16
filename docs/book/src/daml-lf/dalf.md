# What exactly is in a `.dalf`

Three nested protobuf messages, defined in
[`proto/daml_lf.proto`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/proto/daml_lf.proto) and
[`proto/daml_lf2.proto`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/proto/daml_lf2.proto). The protos now live in the
[canton repo](https://github.com/digital-asset/canton/tree/main/community/daml-lf/archive/src/main/protobuf/com/digitalasset/daml/lf/archive);
the daml repo pulls them in from a Maven artifact (details in
[`proto/README.md`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/proto/README.md)).

```text
.dalf = daml_lf.Archive {
    hash_function = SHA256
    hash          = "d089cfef…f8c4"            <- package id = hex(sha256(payload))
    payload       = bytes: daml_lf.ArchivePayload {
        minor     = "3"                        <- Daml-LF 2.3 ("dev" for 2.dev)
        patch     = 0
        daml_lf_2 = bytes: daml_lf_2.Package { <- the program
            metadata              { name, version, upgraded_package_id }
            package_imports       [ ids of every package referenced ]   (LF >= 2.3)
            modules [ Module {
                data_types  records / variants / enums (incl. one record per choice argument)
                values      every top-level definition, incl. compiler-generated ones
                templates   signatories, observers, precond (ensure), choices, interface instances
                interfaces  methods, view type, choices
                exceptions, synonyms
            } ]
            interned_strings      [ "SloppyIou", "this", "Duplicate", … ]   533 entries
            interned_dotted_names [ [i, j] -> "Bank.Sloppy" … ]             388
            interned_types        [ … ]                                     687
            interned_kinds        [ … ]                                       3
            interned_exprs        [ … ]                                    2415
        }
    }
}
```

`payload` and `daml_lf_2` are typed `bytes` on purpose: the hash is computed
over exact bytes (protobuf encoding is not canonical), and the inner package
can be decoded with a different recursion limit. (Daml-LF expressions nest
deeply. With `prost` you need the `no-recursion-limit` feature, or decoding
the stdlib fails.)

**Interning.** Almost nothing is stored inline. A template is
`{ tycon_interned_dname: 259, param_interned_str: 88, precond: {InternedExpr: 2343}, … }`
and a choice is `{ name_interned_str: 386, consuming: false, controllers: {InternedExpr: 2354}, … }`.
Resolving those indices gives `SloppyIou`, `this`, `Duplicate` and the
expression trees. `lfaudit raw <dar>` dumps the package in this raw form as
JSON; [`src/ctx.rs`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/src/ctx.rs) undoes the interning.

**Name mangling.** Daml-LF identifiers may only use `[A-Za-z0-9_$]`, so
damlc mangles names: `$` becomes `$$` and any other character becomes
`$uXXXX`. The record selector `$sel:owner:Iou` is stored as
`$$sel$u003aowner$u003aIou`.

**Daml-LF 1** (Daml SDK 2.x, Canton 2.x) uses `daml_lf_1` in the same envelope.
Its proto is included for reference; the tool only decodes LF 2.
