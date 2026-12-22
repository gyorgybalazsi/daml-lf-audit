# Check the sample's Quint properties with Quint's Veil backend (#124):
# model check every property up to 3 contract ids, and check the Lean proof
# that safeIou holds in every reachable state (samples/quint/props_proofs.lean).
# Compares each result with the table in docs/book/src/quint/veil.md and exits
# non-zero if one differs. Full output goes to target/veil/.
use common.nu *

# Each model check: the invariants (checked together), whether the model has
# DISCLOSED = true, what Veil should report, and the last step of the trace.
const CHECKS = [
    [invariants, disclosed, expect, culprit];
    [[safeIou noTheftSloppyIou], false, "no violation", ""]
    [[noMintSloppyIou], false, violated, "SloppyIou.Duplicate"]
    [[noMintSloppyIouBesidesDuplicate], false, violated, "SloppyIou.Merge"]
    [[noTheftSloppyIou], true, violated, "SloppyIou.Redeem"]
]

def fill-to [s: string, n: int] { $s | fill --width $n }

def main [] {
    repo-root
    heading "Veil"
    let status = (do { run-quint veil status } | complete)
    if not ($status.stdout | str starts-with "ready") {
        print "  Veil is not set up: running `quint veil install` (downloads Lean and Veil, builds them once, ~10 min)"
        let r = (do { run-quint veil install } | complete)
        if $r.exit_code != 0 {
            print ($r.stdout + $r.stderr)
            error make {msg: "quint veil install failed; in the cloud sandbox see docs/book/src/quint/veil.md#setting-up-veil"}
        }
    }
    print $"  ($status.stdout | str trim)"

    let out = ("target/veil" | path expand)
    mkdir $"($out)/disclosed"
    open --raw samples/quint/dar_audit_sample.qnt | decode utf-8
        | str replace "pure val DISCLOSED: bool = false" "pure val DISCLOSED: bool = true"
        | save --force $"($out)/disclosed/dar_audit_sample.qnt"
    cp samples/quint/props.qnt samples/quint/bounded.qnt $"($out)/disclosed/"

    let checks = ($CHECKS | each {|c|
        let name = ($c.invariants | str join "+") + (if $c.disclosed { "-disclosed" } else { "" })
        heading $"quint verify --backend veil --invariants ($c.invariants | str join ' ')(if $c.disclosed { ' with DISCLOSED = true' } else { '' })  \(up to 3 contract ids\)"
        cd (if $c.disclosed { $"($out)/disclosed" } else { "samples/quint" | path expand })
        let r = (do {
            run-quint verify bounded.qnt --backend veil --main bounded --state-constraints small --invariants ...$c.invariants --verbosity 3
        } | complete)
        repo-root
        let text = $r.stdout + $r.stderr
        $text | save --force $"($out)/($name).txt"
        let violated = ($text | str contains "[violation]")
        let actions = ($text | lines | parse --regex 'lastAction: "(?<a>[^"]*)"' | get a)
        let last = (if $violated and ($actions | is-not-empty) { $actions | last } else { "" })
        let got = (if $violated { "violated" } else if ($text | str contains "[ok] No violation found") { "no violation" } else { "error" })
        let states = ($text | parse --regex 'Explored (?<n>[0-9]+) states' | get n | first | default "")
        print $"  result: ($got)(if $last != '' { $', last step ($last)' } else { '' })(if $states != '' { $', ($states) states' } else { '' })"
        {
            check: $"model check ($name)"
            expected: ([$c.expect $c.culprit] | where $it != "" | str join ", ")
            found: ([$got $last] | where $it != "" | str join ", ")
            ok: ($got == $c.expect and $last == $c.culprit)
        }
    })

    heading "quint verify --backend veil --proofs props_proofs.lean --invariants safeIou  (every reachable state)"
    cd samples/quint
    let r = (do { run-quint verify props.qnt --backend veil --main props --proofs props_proofs.lean --invariants safeIou } | complete)
    repo-root
    let text = $r.stdout + $r.stderr
    $text | save --force $"($out)/proof-safeIou.txt"
    let got = (if ($text | str contains "[ok] Every proof checks") { "proved" } else { "not proved" })
    print $"  result: ($got)"
    let results = ($checks | append {check: "Lean proof safeIou", expected: "proved", found: $got, ok: ($got == "proved")})

    heading "Summary"
    for r in $results {
        print $"  (if $r.ok { '✅' } else { '❌' }) (fill-to $r.check 52) expected: (fill-to $r.expected 31) found: ($r.found)"
    }
    if ($results | any {|r| not $r.ok }) {
        error make {msg: "some results differ from the expected ones"}
    }
    print $"(ansi green_bold)All results as expected.(ansi reset) Output: target/veil/"
}
