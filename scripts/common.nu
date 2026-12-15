# Shared helpers for the Nushell scripts behind the justfile.

export const DAR = "samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar"
export const LFAUDIT = "target/release/lfaudit"
export const QUINT_VERSION = "0.35.0"

# Run from the repository root, wherever `just` or `nu` was started.
export def --env repo-root [] {
    cd ($env.FILE_PWD | path dirname)
}

export def heading [text: string] {
    print $"\n(ansi cyan_bold)== ($text)(ansi reset)"
}

# Where `bun add -g` puts Quint, or null without Bun.
export def bun-quint [] {
    if (which bun | is-empty) { return null }
    let r = (do { ^bun pm bin -g } | complete)
    let bin = ($r.stdout | str trim | path join quint)
    if ($r.exit_code == 0) and ($bin | path exists) { $bin | path expand } else { null }
}

# The Quint command: $env.QUINT if set (split on spaces); else the Quint that
# Bun installed, run on Bun's runtime (`bun --bun`, no Node.js needed); else,
# without Bun, a `quint` on PATH (from npm).
export def quint-cmd [] {
    if ($env.QUINT? | is-not-empty) {
        return ($env.QUINT | split row " ")
    }
    let b = (bun-quint)
    if $b != null {
        ["bun" "--bun" $b]
    } else if (which bun | is-empty) and (which quint | is-not-empty) {
        ["quint"]
    } else {
        error make {msg: "Quint not found: run `just setup`"}
    }
}

export def --wrapped run-quint [...args] {
    let cmd = quint-cmd
    run-external ($cmd | first) ...($cmd | skip 1) ...$args
}

# A Decimal from a Quint trace: the model stores Numeric values as
# fixed-point ints (n stands for n / SCALE, SCALE = 10^10).
export def decimal [n: string] {
    let i = ($n | into int)
    if ($i mod 10000000000) == 0 { $i // 10000000000 | into string } else { $i / 1e10 | into string }
}
