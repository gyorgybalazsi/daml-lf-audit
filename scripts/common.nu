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

# The Quint command: $env.QUINT if set ("npx quint" style values are split
# on spaces), else `quint` on PATH.
export def quint-cmd [] {
    if ($env.QUINT? | is-not-empty) {
        $env.QUINT | split row " "
    } else if (which quint | is-not-empty) {
        ["quint"]
    } else {
        error make {msg: "Quint not found: run `just setup`, or set QUINT"}
    }
}

export def --wrapped run-quint [...args] {
    let cmd = quint-cmd
    run-external ($cmd | first) ...($cmd | skip 1) ...$args
}
