# Vault benchmark (issue #10): generate the Quint model from the vault DAR,
# run each property on each vault variant, and compare the results with what
# the book promises (docs/book/src/quint/vault.md). Exits non-zero if a
# result differs. Full Quint output and ITF traces go to target/vault/.
use common.nu *

const VAULT_DAR = "samples/vault/lfaudit-vault-1.0.0.dar"
const MODEL = "samples/vault/vault.qnt"

# Each vault variant, property, how far to search, and what we expect.
const CASES = [
    [variant, invariant, steps, samples, expect, culprit];
    [Correct, singleVault, 6, 2000, "no violation", ""]
    [Correct, neverEmptied, 6, 2000, violated, "Vault.Vault_Withdraw"]
    [AlwaysSplit, singleVault, 6, 2000, "no violation", ""]
    [AlwaysSplit, neverEmptied, 6, 2000, "no violation", ""]
    [NoArchive, singleVault, 6, 2000, violated, "VaultNoArchive.VaultNoArchive_Deposit"]
]

# The Decimal fields of the vault templates, shown as decimals in traces.
const DECIMALS = [amount deposited shares units]

# One line per contract: id, template and payload.
def contracts [state: record] {
    $state | columns | where {|c| ($c | str ends-with "_acs") and not ($c | str starts-with "prev_")} | each {|var|
        $state | get $var | get "#map" | each {|kv|
            let p = ($kv | get 1 | items {|k, v| $"($k)=(if ($v | describe | str starts-with 'record') { if $k in $DECIMALS { decimal $v.'#bigint' } else { $v.'#bigint'? | default $v } } else { $v })" } | str join " ")
            $"#($kv.0.'#bigint') ($var | str replace '_acs' ''){($p)}"
        }
    } | flatten
}

def print-trace [file: string] {
    for st in (open $file | get states) {
        let who = ($st.lastActors.'#set' | str join "+")
        print $"  ($st.'#meta'.index) (if $who == '' { '-' } else { $who }) ($st.lastAction)"
        for c in (contracts $st) { print $"      ($c)" }
    }
}

def main [] {
    repo-root
    heading $"lfaudit quint --multi-party ($VAULT_DAR)"
    let generated = (do { ^$LFAUDIT quint --multi-party $VAULT_DAR } | complete)
    if $generated.exit_code != 0 { error make {msg: $generated.stderr} }
    print ($generated.stderr | str trim)
    let fresh = ($generated.stdout == (open --raw $MODEL | decode utf-8))
    $generated.stdout | save --force $MODEL
    print $"  model: ($MODEL) \(($generated.stdout | lines | length) lines, (if $fresh { 'same as checked in' } else { 'UPDATED' })\)"

    cd samples/vault
    let out = "../../target/vault"
    mkdir $out
    let results = ($CASES | each {|c|
        let name = $"($c.variant)-($c.invariant)"
        heading $"($c.variant): quint run --invariant=($c.invariant)  \(up to ($c.steps) steps, ($c.samples) runs\)"
        let r = (do {
            run-quint run props.qnt --main=props $"--init=init($c.variant)" $"--step=step($c.variant)" $"--invariant=($c.invariant)" $"--max-steps=($c.steps)" $"--max-samples=($c.samples)" --backend=typescript --seed=7 $"--out-itf=($out)/($name).itf.json"
        } | complete)
        let text = $r.stdout + $r.stderr
        $text | save --force $"($out)/($name).txt"
        let violated = ($text | str contains "❌")
        let actions = ($text | lines | parse --regex 'lastAction: "(?<a>[^"]*)"' | get a)
        let last = (if $violated and ($actions | is-not-empty) { $actions | last } else { "" })
        if $violated { print-trace $"($out)/($name).itf.json" }
        let got = (if $violated { "violated" } else if ($text | str contains "[ok]") { "no violation" } else { "error" })
        print $"  result: ($got)(if $last != '' { $', last step ($last)' } else { '' })"
        {
            vault: $c.variant
            property: $c.invariant
            expected: ([$c.expect $c.culprit] | where $it != "" | str join ", ")
            found: ([$got $last] | where $it != "" | str join ", ")
            ok: ($got == $c.expect and $last == $c.culprit)
        }
    })
    heading "Summary"
    for r in $results {
        print $"  (if $r.ok { '✅' } else { '❌' }) ($r.vault | fill --width 12)($r.property | fill --width 14) expected: ($r.expected | fill --width 48) found: ($r.found)"
    }
    if ($results | any {|r| not $r.ok }) {
        error make {msg: "some results differ from the expected ones"}
    }
    print $"(ansi green_bold)All results as expected.(ansi reset) Traces: target/vault/"
}
