# Command line

```
lfaudit manifest <dar|dalf>                      zip entries, manifest, packages + hash check
lfaudit inspect  <dar|dalf> [--package NAME|ID] [--detail -2..1] [--width N]
lfaudit raw      <dar|dalf> [--package NAME|ID] [--envelope]
lfaudit check    <dar|dalf> [--all] [--json] [--fail-on SEVERITY]
lfaudit quint    <dar|dalf> [--parties a,b,c] [--amounts 0,10,100] [--multi-party] [--any-value] [--no-merge] [--no-fold] [--no-defs] [--with DAR,...] [--max-list N] [--report] [-o FILE]
lfaudit lean     <dar|dalf> <Template.Choice> [--conserve FIELD] [--by FIELD] [--any-value] [--multi-party] [--with DAR,...] [--max-list N] [--out DIR] [--check VEIL_WORKSPACE [--draft] [--rounds N]]
lfaudit plain-lean <dar> -o FILE [--json]
```

`quint --parties` names must be ASCII, as Daml party ids are: sorting orders
parties by code point ([From the DAR to a Quint model](../quint/translation.md#types)).

The protos are compiled at build time by [`protox`](https://crates.io/crates/protox)
(pure Rust), so no `protoc` install is needed.

`lean` writes Lean theorems about one choice and, with `--check`, checks
them with Lean ([Theorems about one choice](../quint/lean.md)).

`plain-lean` translates a DAR straight from Daml-LF into one plain Lean 4
file, with no Quint model in between; `--json` prints its report
([From the DAR to plain Lean](../lean/plain-lean.md)).

`quint --no-fold` unrolls every loop over a list argument instead of
writing it as a Quint `foldl` ([Loops as folds](../quint/translation.md#loops-as-folds)).

`quint --max-list N` (0 to 16) sets every list bound of the model: a loop
over a list argument that is not a fold is unrolled N deep (4 without the flag), nondeterministic
lists and the lists in a domain hold at most N elements (2), and with
`--any-value` a loop over a list of unknown length runs at most N times (2).
Longer lists are left out, and an action that cuts a loop, or whose
argument holds a list anywhere (a choice argument, or a create's payload,
through records, optionals, maps and variants), is listed as "Bounded". A
position that holds a recursive type inside itself (the elements of
`AnyValue`'s `AV_List`) is one placeholder value; a list of such
placeholders is bounded as any list. The header and `--report`'s `"list_bounds"` state the bounds. To
choose N, ask the model's authors how long a list can be: small lists (0, 1,
2) find most bugs, because duplicates and order need two elements, but code
that compares a length or a sum to a constant ("at most 10 accounts") needs N
above that constant. Each loop over an unknown list multiplies the paths by
N + 1, and a choice over 64 paths is dropped. The model grows fast with N:
on the nine-choice sample `lfaudit-unknown-lists` with `--any-value`, N = 6
gives a 190 KB module that `quint typecheck` takes about a minute on, and
N = 10 (526 KB) took longer than 100 s, so keep N small. A map argument
holds at most one entry, and is not yet listed as bounded
([#66](https://github.com/gyorgybalazsi/daml-lf-audit/issues/66)).

The binary is named in one place (`[[bin]]` in `Cargo.toml`); `check` also
answers to its old name `audit`.
