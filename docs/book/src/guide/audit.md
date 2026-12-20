# Running an audit: rules, limits and parameters

This chapter is the checklist to read before an audit with `lfaudit`. It
says how to run one, what each kind of result means, what the model can
hide, and which parameters change a verdict. The chapters it links to
explain each point in full.

## Before you start: questions for the model's authors

A model is a finite part of the ledger
([the core challenge](../introduction.md#the-core-challenge-a-finite-model-of-an-infinite-ledger)),
and its size should come from the code's own constants. Ask:

1. **Which DARs make up the application?** Every package that implements an
   interface the audited package declares or uses goes into `--with`.
2. **Which roles take part?** Give `--parties` one party per role, plus one
   outsider who should be able to do nothing.
3. **Which amounts matter?** The thresholds and limits in the code, the
   smallest unit (`0.0000000001` for a `Decimal`), and zero go into
   `--amounts`.
4. **How long can a list be?** If the code compares a length or a sum to a
   constant ("at most 10 accounts"), `--max-list` must exceed it. The flag
   stops at 16, and above about 6 the model grows too large for Quint to
   check quickly, so a larger constant cannot be reached today
   ([#57](https://github.com/gyorgybalazsi/daml-lf-audit/issues/57) aims to
   lift this).
5. **Can a choice have several controllers acting together?** Then use
   `--multi-party`.
6. **Are contracts shared by explicit disclosure, or is the target a Daml 2
   ledger or one where parties read as others (`readAs`)?** Then also run
   the properties on a copy of the model with `DISCLOSED = true`, as
   `just quint` does. The generated module itself is never edited.

## Rules

1. **Start with `lfaudit check`.** Its findings are leads, not verdicts: a
   pattern such as a controller taken from a choice argument
   ([Checks on the compiled code](../checks/static-checks.md)). The Quint
   model then shows whether a lead can be exploited.
2. **Generate the model in both modes.** The default mode drops what it
   cannot compute exactly. `--any-value` keeps it, replacing each value it
   cannot compute with any value of its type
   ([Approximating unknown values](../quint/any-value.md)).
3. **Read the module's header first.** It states the mode and the list
   bounds, and lists the actions that were "Not translated", "Approximated"
   or "Bounded". The domains are the `PARTIES`, `AMOUNTS`, `NUMS` and `TIMES`
   values just below it. A property can hold only because the choice that
   would break it is "Not translated". An action that cuts only a map
   argument is not yet listed as "Bounded"
   ([#66](https://github.com/gyorgybalazsi/daml-lf-audit/issues/66)).
4. **Write properties in a module of your own** that imports the generated
   one, as
   [`samples/quint/props.qnt`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/quint/props.qnt)
   does. Then a regenerated model leaves them untouched
   ([Properties and results](../quint/properties.md)).
5. **Run the simulator long enough.** `quint run` samples random runs, with
   `--max-steps` and `--max-samples` setting how long and how many. Raise both until a
   planted bug is found reliably.

### How to read a result

| Result | Default mode | `--any-value` |
|---|---|---|
| A violation | The Daml code can do it, unless it goes through one of the over-permissive points below (an overflow or an unused failing value the model ignores). Confirm it with a replay ([#2](https://github.com/gyorgybalazsi/daml-lf-audit/issues/2)). | It may be a false alarm. Check whether the trace goes through an "Approximated" action's unknown value. |
| No violation found | Weak: a dropped choice or a cut list may hide one. | Stronger: no violation within the domains, the list bounds and the runs sampled. Dropped and bounded actions still count against it. |

No result means "safe". The best a clean run says is "no violation within
these bounds and these runs".

## Limitations

The model can do less than the ledger (it hides violations) or more (it adds
false alarms). Each row says which.

| What | Effect | Where it is explained |
|---|---|---|
| A choice that is not translated. In both modes: a limit of the translation (the fixed limits below), code or a template not in the DAR or not modelled, an interface with no modelled implementation, an update that depends on a value of a recursive type ([#24](https://github.com/gyorgybalazsi/daml-lf-audit/issues/24)), an `if` whose branch fails inside an expression ([#25](https://github.com/gyorgybalazsi/daml-lf-audit/issues/25)), and an unknown value of a generic type parameter. Sorting contract ids. In the default mode also anything the evaluator cannot compute: hashes, text processing that builds new text (`implode`, `take`, `stripPrefix`, joining unknown texts) or reads code points as numbers (`toCodePoints`) | Hides any violation that goes through that choice | [What can't be translated](../quint/limits.md), [Approximating unknown values](../quint/any-value.md), [Splice coverage](../quint/coverage.md) |
| An approximated value (`--any-value`) | Adds false alarms; hides nothing within the domains | [Approximating unknown values](../quint/any-value.md) |
| A sort of a list that is not fully known whose comparator cannot be translated (on a list of known length, Daml's definition runs instead, as before #70), or whose helper call makes the action meet a limit (the action is then translated as before [#70](https://github.com/gyorgybalazsi/daml-lf-audit/issues/70)): dropped by default, any list of its type with `--any-value` | Default: hides what goes through that choice. `--any-value`: adds false alarms | [From the DAR to a Quint model](../quint/translation.md#types), [Approximating unknown values](../quint/any-value.md) |
| Listing a map or a set whose keys are contract ids, lists, maps or of a recursive type, or of a generic type the evaluator could not name ([#74](https://github.com/gyorgybalazsi/daml-lf-audit/issues/74)): dropped by default, any list of its type with `--any-value` | Default: hides what goes through that choice. `--any-value`: adds false alarms | [From the DAR to a Quint model](../quint/translation.md#types) |
| A bounded action: a list longer than the bound | Hides a violation that needs a longer list | [Command line](../reference/command-line.md) |
| Map arguments with at most one entry | Hides a violation that needs two entries ([#66](https://github.com/gyorgybalazsi/daml-lf-audit/issues/66)) | [Command line](../reference/command-line.md) |
| Values outside `--parties` and `--amounts` | Hides a violation that needs another amount or party | [Approximating unknown values](../quint/any-value.md) |
| One submitter per transaction (without `--multi-party`) | Hides a choice that needs two different controllers | [Properties and results](../quint/properties.md#limits) |
| Visibility of a Daml 3 ledger (without `DISCLOSED`) | Hides attacks through disclosed or divulged contracts, and through `readAs` | [Properties and results](../quint/properties.md#limits) |
| `Int64` and `Numeric` overflow are not modelled | Adds false alarms: code that relies on an overflow to reject a transaction looks more permissive |
| Lazy evaluation: a value that would throw but is never used does not reject the transaction | Adds false alarms, in both modes | [Properties and results](../quint/properties.md#limits) |
| Only the highest version of each implementer joins the model, and contracts created under an older version run the newest code | Hides a violation that only an older version allows | [Interfaces and other DARs](../quint/interfaces.md) |
| An implementer built against another version of the interface's package does not implement it | Hides a violation through that implementer, without a warning | [Interfaces and other DARs](../quint/interfaces.md) |
| `--with` adds implementers, and a choice is dropped if any implementer's path fails to translate | Can drop a choice that was translated without `--with` | [Interfaces and other DARs](../quint/interfaces.md) |
| `Numeric`: a type or literal with more than 10 decimals is not translated; integer division truncates towards zero | Hides what goes through such a value | [Properties and results](../quint/properties.md#limits) |
| Random simulation | Hides any violation the sampled runs did not reach | [Properties and results](../quint/properties.md#limits) |
| Parties and text are ordered by `STR_RANK`, in sorts, in a map's key order and since [#71](https://github.com/gyorgybalazsi/daml-lf-audit/issues/71) by default in every comparison, which ranks every string of the model; by default `STR_CHARS` lists their code points for `explode` and the `DA.Text` functions built on it, and `STR_SPLIT` their pieces for `splitOn` ([#117](https://github.com/gyorgybalazsi/daml-lf-audit/issues/117)), pieces that join both tables. A ledger text is a party name, so by default the split of one is a single piece: Splice's `partiesFromMeta` gives exactly one extra party. Quint's simulator stops on a string outside `STR_RANK` or `STR_CHARS`, while `strSplit` returns a string outside `STR_SPLIT` whole, without stopping; Apalache would give such a string an arbitrary value. No model can hold one today | None today. A future feature that builds new strings must add them to all three tables ([#70](https://github.com/gyorgybalazsi/daml-lf-audit/issues/70)) | [From the DAR to a Quint model](../quint/translation.md#types) |
| Default mode: a text from the ledger or an argument is a party's name, and the model holds no other text but the module's literals. So `DA.Text.length`, `isDigit` and the like are exact on the model's texts, but a check such as `length t <= 280` never fails. With `--any-value` such a check, and an ordering of unknown texts outside a sort, takes both ways, as before #71. A loop over the code points of an unknown text runs up to the list bound | Default: hides a violation that needs a long text or one with particular characters ([#71](https://github.com/gyorgybalazsi/daml-lf-audit/issues/71)) | [From the DAR to a Quint model](../quint/translation.md#types) |

## Parameters

| Parameter | Default | What it changes | Question that sets it |
|---|---|---|---|
| `--parties` | `alice,bob,bank` | The parties every party value ranges over | Which roles, plus an outsider? |
| `--amounts` | `0,10,100` | The values that nondeterministic `Numeric`s take; `Int`s take the whole ones | Which thresholds, limits and smallest unit? |
| `--any-value` | off | Unknown values are approximated instead of dropping the choice | Use it to ask whether the code is safe; leave it off to confirm a finding |
| `--with` | none | Implementers from other DARs join the model | Which DARs make up the application? |
| `--max-list N` | 4 / 2 / 2 | The unrolling depth of loops, the length of list values, and the length of unknown lists | How long can a list be, and which length does the code compare to a constant? |
| `--multi-party` | off | A second submitter, `coActor` | Do several controllers act together? |
| `--no-merge` | merging on | Keeps every path of a fork instead of merging them ([Merging paths](../quint/merging-paths.md)) | Only to compare two translations |
| `--no-defs` | defs on | Inlines every function call instead of writing some as Quint `pure def`s ([From the DAR to a Quint model](../quint/translation.md#functions-as-pure-defs)) | Only to compare two translations |
| `DISCLOSED` (in the model) | `false` | Any party may use any contract | Are contracts shared by explicit disclosure? |
| `quint run --max-steps`, `--max-samples` | Quint's own; `just quint` sets them per property | How long and how many runs the simulator tries | How many steps does an attack need? |

These limits are fixed in the code, so no question to the model's authors
sets them. A choice that reaches one is dropped and listed with the reason:
- an evaluation budget of 200,000 steps per action;
- 64 paths per action, and a translation too large overall;
- 20,000 characters per expression, 100 elements per list literal or party
  list, and a type too large to translate;
- 8 rounds of loading templates from the DAR's other packages and from
  `--with`.

Past 32 nested decisions on unknown values (`--any-value`), a plain value
becomes unknown, and only an update decided that deep drops the choice.

[Command line](../reference/command-line.md) lists every flag.
