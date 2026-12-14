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

# The Quint command: $env.QUINT if set (split on spaces), else the Quint that
# `bun add -g` installed, run on Bun's runtime (`bun --bun`), so Node.js is
# never needed.
export def quint-cmd [] {
    if ($env.QUINT? | is-not-empty) {
        return ($env.QUINT | split row " ")
    }
    if (which bun | is-empty) {
        error make {msg: "Bun is not installed: https://bun.sh (on a Mac: brew install oven-sh/bun/bun)"}
    }
    let bin = (^bun pm bin -g | str trim | path join quint)
    if not ($bin | path exists) {
        error make {msg: "Quint not found: run `just setup`"}
    }
    ["bun" "--bun" ($bin | path expand)]
}

export def --wrapped run-quint [...args] {
    let cmd = quint-cmd
    run-external ($cmd | first) ...($cmd | skip 1) ...$args
}
