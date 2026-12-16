# `.dalf` vs `dpm damlc inspect`

`damlc inspect` ([source](https://github.com/digital-asset/daml/blob/main/sdk/compiler/damlc/lib/DA/Cli/Damlc.hs))
does exactly this:

1. Decode `Archive`, then `ArchivePayload`, then `daml_lf_2.Package` into
   damlc's Haskell AST (`DA.Daml.LF.Proto3.DecodeV2`). This step resolves
   interning and unmangles names.
2. Pretty-print that AST (`DA.Daml.LF.Ast.Pretty`).

So the inspect output is the `.dalf` with nothing added and nothing semantic
removed. The differences from the raw protobuf are presentation only:

| raw protobuf | `damlc inspect` |
|---|---|
| interned indices | names, types, expressions inlined |
| mangled `$$sel$u003aowner…` | `$sel:owner:Iou` |
| `App { fun, args: [a, b] }`, `Abs { params: [x, y] }` | `f a b`, `\(x : T) (y : U). …`; nested lambdas, lets, foralls and `ubind`s are merged |
| `Cons { front: [a, b], tail }` | `cons @T a (cons @T b tail)` |
| `Expr.location` on any node | dropped at `--detail 0`, `@location(line:col-line:col)` at `--detail 1` (0-based lines) |
| optional choice fields | `observer Just (…)`, `authority Nothing` (Haskell `Maybe`) |
| `package_imports` | `imports Right {…}` (Haskell `Either`) |
| package ids on every cross-package reference | shown at detail ≥ 0, hidden at -1; -2 also hides types |

Other facts about `inspect` (from the captured `inspect-help.txt` and outputs):

* `damlc inspect x.dar` prints the main `.dalf` only; output is identical to
  inspecting that `.dalf`.
* **`damlc inspect --json` is not a JSON AST.** It prints the
  `ArchivePayload`: `{"Sum":{"daml_lf_2":"<base64>"},"minor":"3","patch":0}`.
  The base64 is the raw package bytes (test:
  `damlc_json_is_just_the_archive_payload`). For a structured dump use
  `lfaudit raw`.
* `damlc inspect-dar [--json]` lists the zip entries and the
  `name-version-id` of each package; it does not decode them.

`lfaudit inspect` re-implements step 1 and 2 in about 1,000 lines of Rust over
the prost-generated types ([`src/pretty.rs`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/src/pretty.rs)). Line breaks
differ (Haskell's HughesPJ vs a Wadler printer), but the token stream is
identical to damlc's for every package we compared. That shows the
`.dalf` → inspect mapping is fully understood.

## What compilation does to your code

Reading compiled Daml takes some getting used to, because damlc 3.x
restructures it. From the sample (`samples/sdk-3.7.1/damlc-output/inspect-main.txt`):

```
template SloppyIou this where
  signatory Bank.Sloppy:$csignatory this
  observer Bank.Sloppy:$cobserver this
  ensure case Bank.Sloppy:$censure this of
           true -> true
           false -> throw @Bool @…:PreconditionFailed (…)
  non-consuming choice Duplicate (self : ContractId Bank.Sloppy:SloppyIou) (arg : Bank.Sloppy:Duplicate) : ContractId Bank.Sloppy:SloppyIou
    controller Bank.Sloppy:$$sc_SloppyIou_3 this arg
    observer Just (nil @Party)
    authority Nothing
    do Bank.Sloppy:$$sc_SloppyIou_5 self this arg
```

* **Comments and Daml syntax are gone.** `with`, `do`, record dot syntax and
  `this with owner = p` become `ubind`, `RecProj`, `RecUpd`.
* **Choice bodies, controllers, signatories and the `ensure` predicate are
  lifted into top-level values** (`$$sc_SloppyIou_5`, `$csignatory`,
  `$censure`). The template itself only holds calls, so any analysis has to
  follow value references.
* **An `ensure` clause always exists in compiled form.** Without one in the
  source, `$censure` is the constant `True`. The `case … throw
  PreconditionFailed` wrapper is generated either way.
* **Lambdas and `let`s interleave**: `\this. let ds1 = owner this in \arg. toParties ds1`.
* **Type classes become dictionary records**: `create this` is a call through
  `$fHasCreateSloppyIou`; `debug` and `partyFromText` are calls into
  `daml-stdlib`, where the `TRACE` and `TEXT_TO_PARTY` builtins live.
* **Every template gets an `Archive` choice**, controlled by the signatories.
* **Every choice argument is a record type** named after the choice
  (`record Merge = {other : ContractId SloppyIou}`).
* **Choice locations** are not set on `TemplateChoice` in SDK 3.7.1, and the
  lifted bodies carry none either. The choice argument record does keep its
  location (the `with` line of the choice). `lfaudit` uses that.
