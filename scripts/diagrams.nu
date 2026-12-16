# Mermaid diagrams (issue #41): the contract lifecycle of each sample DAR,
# and a sequence diagram of every Quint trace that violates a property.
# The checked-in ones go to samples/diagrams/ (the tests compare them with
# the generator's output); traces that `just quint` and `just vault` left in
# target/ go to target/diagrams/.
use common.nu *

const OUT = "samples/diagrams"

# Each lifecycle diagram: file name, DAR and the `quint` options it mirrors.
const LIFECYCLES = [
    [name, dar, flags];
    [sample, "samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar", []]
    [vault, "samples/vault/lfaudit-vault-1.0.0.dar", ["--multi-party"]]
    [approx, "samples/approx/lfaudit-approx-1.0.0.dar", []]
    [approx-any-value, "samples/approx/lfaudit-approx-1.0.0.dar", ["--any-value"]]
    [iface, "samples/iface/lfaudit-iface-1.0.0.dar", ["--with", "samples/iface/lfaudit-impl-1.0.0.dar"]]
]

# Where traces are, the DAR their model came from, and how a trace's file
# name gives the property it violates.
const TRACES = [
    [dir, dar, model];
    ["samples/quint/out", "samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar", sample]
    ["samples/vault/out", "samples/vault/lfaudit-vault-1.0.0.dar", vault]
    ["target/quint", "samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar", sample]
    ["target/vault", "samples/vault/lfaudit-vault-1.0.0.dar", vault]
]

# The property a trace violates: `noTheftSloppyIou-disclosed` and
# `Correct-neverEmptied` name `noTheftSloppyIou` and `neverEmptied`.
def property [model: string, name: string] {
    if $model == "vault" { $name | split row "-" | last } else { $name | str replace "-disclosed" "" }
}

# Run lfaudit, write its output to `file`, and say whether it changed.
def --wrapped write [file: string, ...args] {
    let r = (do { ^$LFAUDIT ...$args } | complete)
    if $r.exit_code != 0 { error make {msg: $"lfaudit ($args | str join ' '): ($r.stderr)"} }
    let same = ($file | path exists) and ((open --raw $file | decode utf-8) == $r.stdout)
    mkdir ($file | path dirname)
    $r.stdout | save --force $file
    print $"  ($file) \((if $same { 'same as before' } else { 'UPDATED' })\)"
}

def main [] {
    repo-root
    heading "lfaudit diagram: contract lifecycles"
    for d in $LIFECYCLES {
        write $"($OUT)/($d.name).md" diagram $d.dar ...$d.flags
    }
    heading "lfaudit trace: Quint runs that violate a property"
    for t in $TRACES {
        if not ($t.dir | path exists) { continue }
        let dest = (if ($t.dir | str starts-with "samples") { $"($OUT)/traces" } else { $"target/diagrams/($t.dir | path basename)" })
        for f in (glob $"($t.dir)/*.itf.json" | sort) {
            let name = ($f | path basename | str replace ".itf.json" "")
            let txt = ($f | str replace ".itf.json" ".txt")
            # Quint writes a trace for every run; only a violation's is a counterexample.
            if not (($txt | path exists) and (open --raw $txt | decode utf-8 | str contains "❌")) { continue }
            let prop = (property $t.model $name)
            write $"($dest)/($name).md" trace $f --dar $t.dar --violation $prop --title $"($t.model): ($name)"
        }
    }
    print $"(ansi green_bold)Done.(ansi reset) Open the .md files on GitHub, in Obsidian, or in any Mermaid viewer."
}
