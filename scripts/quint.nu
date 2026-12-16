# Generate the Quint model from the sample DAR, run every property, and
# compare each result with what the book promises
# (docs/book/src/quint/properties.md). Exits non-zero if a result differs.
# Full Quint output and ITF traces go to target/quint/.
use common.nu *

const MODEL = "samples/quint/dar_audit_sample.qnt"

# Each property, how far to search, and what we expect Quint to report.
# `disclosed` runs the property on a copy of the model with DISCLOSED = true:
# every party may use every contract, as with explicit disclosure.
const CASES = [
    [invariant, disclosed, steps, samples, expect, culprit];
    [noMintSloppyIou, false, 3, 5000, violated, "SloppyIou.Duplicate"]
    [noMintSloppyIouBesidesDuplicate, false, 3, 5000, violated, "SloppyIou.Merge"]
    [noTheftSloppyIou, false, 5, 20000, "no violation", ""]
    [noTheftSloppyIou, true, 3, 5000, violated, "SloppyIou.Redeem"]
    [safeIou, false, 8, 10000, "no violation", ""]
]


# One line per contract: id, template, issuer -> owner, amount.
def contracts [state: record] {
    $state | columns | where {|c| ($c | str ends-with "_acs") and not ($c | str starts-with "prev_")} | each {|var|
        $state | get $var | get "#map" | each {|kv|
            let p = ($kv | get 1)
            $"#($kv.0.'#bigint') ($var | str replace '_acs' '') ($p.issuer)->($p.owner) (decimal $p.amount.'#bigint')"
        }
    } | flatten
}

# Print a Quint ITF trace: step, who submitted it, what, and the contracts after it.
def print-trace [file: string] {
    print $"  (fill-to 'step' 5)(fill-to 'actor' 7)(fill-to 'action' 22)contracts after the step \(id template issuer->owner amount\)"
    for st in (open $file | get states) {
        let cs = (contracts $st | str join ", ")
        print $"  (fill-to ($st.'#meta'.index | into string) 5)(fill-to $st.lastActor 7)(fill-to $st.lastAction 22)(if $cs == '' { '-' } else { $cs })"
    }
}

def fill-to [s: string, n: int] { $s | fill --width $n }

def main [] {
    repo-root
    heading $"lfaudit quint ($DAR)"
    let generated = (do { ^$LFAUDIT quint $DAR } | complete)
    if $generated.exit_code != 0 { error make {msg: $generated.stderr} }
    print ($generated.stderr | str trim)
    let fresh = ($generated.stdout == (open --raw $MODEL | decode utf-8))
    $generated.stdout | save --force $MODEL
    print $"  model: ($MODEL) \(($generated.stdout | lines | length) lines, (if $fresh { 'same as checked in' } else { 'UPDATED' })\)"

    let out = ("target/quint" | path expand)
    mkdir $"($out)/disclosed"
    # The DISCLOSED = true copy of the model, next to a copy of the properties.
    open --raw $MODEL | decode utf-8
        | str replace "pure val DISCLOSED: bool = false" "pure val DISCLOSED: bool = true"
        | save --force $"($out)/disclosed/dar_audit_sample.qnt"
    cp samples/quint/props.qnt $"($out)/disclosed/props.qnt"
    let results = ($CASES | each {|c|
        let name = (if $c.disclosed { $"($c.invariant)-disclosed" } else { $c.invariant })
        heading $"quint run --invariant=($c.invariant)(if $c.disclosed { ' with DISCLOSED = true' } else { '' })  \(up to ($c.steps) steps, ($c.samples) runs\)"
        cd (if $c.disclosed { $"($out)/disclosed" } else { "samples/quint" | path expand })
        let r = (do {
            run-quint run props.qnt --main=props $"--invariant=($c.invariant)" $"--max-steps=($c.steps)" $"--max-samples=($c.samples)" --backend=typescript --seed=7 $"--out-itf=($out)/($name).itf.json"
        } | complete)
        repo-root
        let text = $r.stdout + $r.stderr
        $text | save --force $"($out)/($name).txt"
        let violated = ($text | str contains "❌")
        let actions = ($text | lines | parse --regex 'lastAction: "(?<a>[^"]*)"' | get a)
        let last = (if $violated and ($actions | is-not-empty) { $actions | last } else { "" })
        if $violated { print-trace $"($out)/($name).itf.json" }
        let got = (if $violated { "violated" } else if ($text | str contains "[ok]") { "no violation" } else { "error" })
        let ok = ($got == $c.expect and $last == $c.culprit)
        print $"  result: ($got)(if $last != '' { $', last step ($last)' } else { '' })"
        {
            property: $name
            expected: ([$c.expect $c.culprit] | where $it != "" | str join ", ")
            found: ([$got $last] | where $it != "" | str join ", ")
            ok: $ok
        }
    })
    heading "Summary"
    for r in $results {
        print $"  (if $r.ok { '✅' } else { '❌' }) (fill-to $r.property 33) expected: (fill-to $r.expected 31) found: ($r.found)"
    }
    if ($results | any {|r| not $r.ok }) {
        error make {msg: "some results differ from the expected ones"}
    }
    print $"(ansi green_bold)All results as expected.(ansi reset) Traces: target/quint/"
}
