# Write Lean theorems about two of the sample's choices with `lfaudit lean`
# (#125) and check them with Lean in Quint's Veil workspace. Compares each
# theorem's verdict with EXPECTED below, which mirrors the table in
# docs/book/src/quint/lean.md, and exits non-zero if one differs. Sets Veil up
# first if it is not ready (scripts/veil-setup.nu). Output goes to target/lean/.
use common.nu *
use veil-setup.nu [ensure-veil veil-env]

# Each choice, the field to sum per value of (`--by`), and the verdict of
# every theorem `lfaudit lean` writes for it.
const EXPECTED = [
    [choice, by, theorem, verdict];
    ["Iou.Split", issuer, ids_below, proved]
    ["Iou.Split", issuer, Iou_Split_conserves_Iou_amount, proved]
    ["Iou.Split", issuer, Iou_Split_conserves_Iou_amount_by_issuer, proved]
    ["Iou.Split", issuer, Iou_Split_conserves_SloppyIou_amount, proved]
    ["Iou.Split", issuer, Iou_Split_conserves_SloppyIou_amount_by_issuer, proved]
    ["Iou.Split", issuer, Iou_Split_in_range, proved]
    ["SloppyIou.Merge", issuer, ids_below, proved]
    ["SloppyIou.Merge", issuer, SloppyIou_Merge_conserves_Iou_amount, proved]
    ["SloppyIou.Merge", issuer, SloppyIou_Merge_conserves_Iou_amount_by_issuer, proved]
    ["SloppyIou.Merge", issuer, SloppyIou_Merge_conserves_SloppyIou_amount, proved]
    ["SloppyIou.Merge", issuer, SloppyIou_Merge_conserves_SloppyIou_amount_by_issuer, open]
    ["SloppyIou.Merge", issuer, SloppyIou_Merge_in_range, open]
]

def main [] {
    repo-root
    heading "Veil"
    let ws = (ensure-veil)
    ^cargo build --release
    let out = ("target/lean" | path expand)
    mkdir $out
    let env_vars = (veil-env $out)

    let found = ($EXPECTED | get choice | uniq | each {|choice|
        let by = ($EXPECTED | where choice == $choice | get by | first)
        heading $"lfaudit lean ($choice) --by ($by) --check  \(every reachable state\)"
        let r = (with-env $env_vars {
            do { ^./target/release/lfaudit lean samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar $choice --by $by --out $out --check $ws } | complete
        })
        print ($r.stdout + $r.stderr)
        $r.stdout | lines | parse --regex '^(?<verdict>proved|open)\s+(?<theorem>\S+)' | insert choice $choice
    } | flatten)

    heading "Summary"
    let rows = ($EXPECTED | each {|e|
        let f = ($found | where choice == $e.choice and theorem == $e.theorem | get verdict | first | default "missing")
        {theorem: $e.theorem, expected: $e.verdict, found: $f, ok: ($f == $e.verdict)}
    })
    for r in $rows {
        print $"  (if $r.ok { '✅' } else { '❌' }) ($r.theorem | fill --width 56) expected: ($r.expected | fill --width 7) found: ($r.found)"
    }
    let extra = ($found | where {|f| not ($EXPECTED | any {|e| $e.choice == $f.choice and $e.theorem == $f.theorem }) })
    for x in $extra { print $"  ❌ ($x.theorem) is not in the expected table" }
    if ($rows | any {|r| not $r.ok }) or ($extra | is-not-empty) {
        error make {msg: "some verdicts differ from the expected ones"}
    }
    print $"(ansi green_bold)All verdicts as expected.(ansi reset) Output: target/lean/"
}
