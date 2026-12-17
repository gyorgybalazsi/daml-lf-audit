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
   constant ("at most 10 accounts"), `--max-list` must exceed it.
5. **Can a choice have several controllers acting together?** Then use
   `--multi-party`.
6. **Are contracts shared by explicit disclosure?** Then run the properties
   with `DISCLOSED = true` as well.

## Rules

1. **Start with `lfaudit check`.** Its findings are leads, not verdicts: a
   pattern such as a controller taken from a choice argument
   ([Checks on the compiled code](../checks/static-checks.md)). The Quint
   model then shows whether a lead can be exploited.
2. **Generate the model in both modes.** The default mode drops what it
   cannot compute exactly. `--any-value` keeps it, replacing each value it
   cannot compute with any value of its type
   ([Approximating unknown values](../quint/any-value.md)).
3. **Read the module's header first.** It lists every action that was
   "Not translated", "Approximated" or "Bounded", and the domains and list
   bounds used. A property can hold only because the choice that would break
   it is in the first list.
4. **Write properties in a module of your own** that imports the generated
   one, as
   [`samples/quint/props.qnt`](https://github.com/gyorgybalazsi/daml-lf-audit/blob/main/samples/quint/props.qnt)
   does. Then a regenerated model leaves them untouched
   ([Properties and results](../quint/properties.md)).
5. **Run the simulator long enough.** `quint run` samples random runs, with
   `--max-steps` and `--max-samples` setting how many. Raise both until a
   planted bug is found reliably.

### How to read a result

| Result | Default mode | `--any-value` |
|---|---|---|
| A violation | The Daml code can do it, within the model's limits below (an `Int` overflow the model ignores, say). Confirm it with a replay ([#2](https://github.com/gyorgybalazsi/daml-lf-audit/issues/2)). | It may be a false alarm. Check whether the trace goes through an "Approximated" action's unknown value. |
| No violation found | Weak: a dropped choice or a cut list may hide one. | Stronger: no violation within the domains, the list bounds and the runs sampled. Dropped and bounded actions still count against it. |

No result means "safe". The best a clean run says is "no violation within
these bounds and these runs".

## Limitations

| What | What it can hide | Where it is explained |
|---|---|---|
| A choice that is not translated (both modes: budget, more than 64 paths, size, code not in the DAR; default mode also: hashes, text, recursive types) | Any violation that goes through that choice | [What can't be translated](../quint/limits.md), [Splice coverage](../quint/coverage.md) |
| An approximated value (`--any-value`) | Nothing within the domains, but it can add false alarms | [Approximating unknown values](../quint/any-value.md) |
| A bounded action: a list longer than the bound | A violation that needs a longer list | [Command line](../reference/command-line.md) |
| Map arguments with at most one entry | A violation that needs two entries ([#66](https://github.com/gyorgybalazsi/daml-lf-audit/issues/66)) | [Command line](../reference/command-line.md) |
| Values outside `--parties` and `--amounts` | A violation that needs another amount or party | [Approximating unknown values](../quint/any-value.md) |
| One submitter per transaction (without `--multi-party`) | A choice that needs two different controllers | [Properties and results](../quint/properties.md#limits) |
| Visibility of a Daml 3 ledger (without `DISCLOSED`) | Attacks through disclosed or divulged contracts | [Properties and results](../quint/properties.md#limits) |
| `Int64` and `Numeric` overflow are not modelled | Code that relies on an overflow to reject a transaction | [Properties and results](../quint/properties.md#limits) |
| Interface implementers in other versions of the interface's package | A violation through such an implementer, which joins without warning | [Interfaces and other DARs](../quint/interfaces.md) |
| Random simulation | Any violation the sampled runs did not reach | [Properties and results](../quint/properties.md#limits) |

## Parameters

| Parameter | Default | What it changes | Question that sets it |
|---|---|---|---|
| `--parties` | `alice,bob,bank` | The parties every party value ranges over | Which roles, plus an outsider? |
| `--amounts` | `0,10,100` | The values of every `Int` and `Numeric` | Which thresholds, limits and smallest unit? |
| `--any-value` | off | Unknown values are approximated instead of dropping the choice | Use it to ask whether the code is safe; leave it off to confirm a finding |
| `--with` | none | Implementers from other DARs join the model | Which DARs make up the application? |
| `--max-list N` | 4 / 2 / 2 | The unrolling depth of loops, the length of list values, and the length of unknown lists | How long can a list be, and which length does the code compare to a constant? |
| `--multi-party` | off | A second submitter, `coActor` | Do several controllers act together? |
| `--no-merge` | merging on | Keeps every path of a fork instead of merging them ([Merging paths](../quint/merging-paths.md)) | Only to compare two translations |
| `DISCLOSED` (in the model) | `false` | Any party may use any contract | Are contracts shared by explicit disclosure? |
| `quint run --max-steps`, `--max-samples` | set per run | How long and how many runs the simulator tries | How many steps does an attack need? |

These limits are fixed in the code. A choice that reaches one is dropped
and listed with the reason:
- an evaluation budget of 200,000 steps per action;
- 64 paths per action;
- 20,000 characters per expression;
- 8 rounds of loading templates from `--with`;
- 32 nested decisions on unknown values (`--any-value`).

[Command line](../reference/command-line.md) lists every flag.
