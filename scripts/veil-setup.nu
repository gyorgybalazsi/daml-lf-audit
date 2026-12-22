# Set up Quint's Veil backend (#124): `quint veil install` downloads elan and a
# Lean toolchain, then Lake fetches and builds Veil (about 10 minutes, once).
# Where elan's toolchain host, release.lean-lang.org, is refused (the cloud
# sandbox), the toolchain comes from the Lean release on GitHub instead and is
# linked into elan under the name the Veil workspace asks for.
use common.nu *

const ELAN_HOME = "~/.quint/veil/elan"

# The Veil workspace's path and whether it is ready, from `quint veil status`
# ("ready <path>" or "not installed <path>").
def veil-status [] {
    let line = (do { run-quint veil status } | complete).stdout | str trim
    let path = ($line | parse --regex '(?<p>/\S+)$' | get p | first | default "")
    # `quint veil status` looks at the workspace's files only, so also ask elan
    # whether the toolchain that the workspace pins is there.
    let elan = ($ELAN_HOME | path expand)
    let toolchain = ($path != "") and ($path | path exists) and ($"($elan)/bin/elan" | path exists) and (
        (do { cd $path; with-env {ELAN_HOME: $elan} { ^$"($elan)/bin/elan" which lean } } | complete).exit_code == 0)
    {ready: (($line | str starts-with "ready") and $toolchain), toolchain: $toolchain, workspace: $path, line: $line}
}

def install [] { do { run-quint veil install } | complete }

# Download the toolchain the workspace pins from GitHub and link it into elan.
def link-toolchain-from-github [workspace: string] {
    let pin = (open --raw $"($workspace)/lean-toolchain" | decode utf-8 | str trim)   # leanprover/lean4:v4.35.0
    let version = ($pin | split row ":v" | last)
    let elan = ($ELAN_HOME | path expand)
    let dir = ($"($elan)/github-toolchains" | path expand)
    let unpacked = $"($dir)/lean-($version)-linux"
    if not ($unpacked | path exists) {
        mkdir $dir
        let archive = $"($dir)/lean-($version)-linux.tar.zst"
        let url = $"https://github.com/leanprover/lean4/releases/download/v($version)/lean-($version)-linux.tar.zst"
        print $"  downloading ($url)"
        http get --raw $url | save --force --raw $archive
        if (which zstd | is-not-empty) {
            ^tar --zstd -xf $archive -C $dir
        } else {
            # No zstd binary (the cloud sandbox): decompress with Python's zstandard.
            if ((do { ^python3 -c "import zstandard" } | complete).exit_code != 0) {
                ^pip install --quiet zstandard
            }
            ^python3 -I -c "import sys, zstandard; zstandard.ZstdDecompressor().copy_stream(open(sys.argv[1], 'rb'), open(sys.argv[2], 'wb'))" $archive $"($dir)/lean.tar"
            ^tar -xf $"($dir)/lean.tar" -C $dir
            rm $"($dir)/lean.tar"
        }
        rm $archive
    }
    with-env {ELAN_HOME: $elan} { ^$"($elan)/bin/elan" toolchain link $pin $unpacked }
    print $"  linked ($pin) to ($unpacked)"
}

# Set up Veil unless `quint veil status` says ready and elan has the
# toolchain that the workspace pins. Returns the workspace's path.
export def ensure-veil [] {
    let s = (veil-status)
    if $s.ready { print $"  ($s.line)"; return $s.workspace }
    print "  Veil is not set up: running `quint veil install` (downloads Lean and Veil, builds them once, ~10 min)"
    let r = (install)
    let s1 = (veil-status)
    if not $s1.ready {
        # Only a missing toolchain is recovered: elan's toolchain host can be
        # refused (it is in the cloud sandbox). The workspace, and elan, exist
        # once the first install has run. Any other failure is reported as is.
        let ws = $s1.workspace
        let fixable = ($s1.toolchain == false) and ($ws != "") and ($ws | path join "lean-toolchain" | path exists) and ($"($ELAN_HOME | path expand)/bin/elan" | path exists)
        if not $fixable {
            print ($r.stdout + $r.stderr)
            error make {msg: "quint veil install failed"}
        }
        if not (($nu.os-info.name == "linux") and ($nu.os-info.arch == "x86_64")) {
            print ($r.stdout + $r.stderr)
            error make {msg: $"quint veil install could not get the Lean toolchain; the GitHub fallback only knows the linux x86_64 build, not ($nu.os-info.name) ($nu.os-info.arch)"}
        }
        print "  the Lean toolchain is missing: taking it from GitHub's release instead of elan's host"
        link-toolchain-from-github $ws
        let r2 = (install)
        if $r2.exit_code != 0 {
            print ($r2.stdout + $r2.stderr)
            error make {msg: "quint veil install failed"}
        }
    }
    let after = (veil-status)
    if not $after.ready { error make {msg: $"Veil is still not ready: ($after.line)"} }
    print $"  ($after.line)"
    $after.workspace
}

# The environment `lake env lean` needs to check a file that embeds a Quint
# model: elan's home and binaries, and QUINT_BIN for the Quint that parses it.
export def veil-env [dir: string] {
    let elan = ($ELAN_HOME | path expand)
    let wrapper = ($dir | path join "quint.sh")
    $"#!/bin/sh\nexec (quint-cmd | str join ' ') \"$@\"\n" | save --force $wrapper
    chmod +x $wrapper
    {ELAN_HOME: $elan, PATH: ($env.PATH | prepend $"($elan)/bin"), QUINT_BIN: $wrapper}
}

def main [] {
    repo-root
    heading "Veil setup"
    ensure-veil | ignore
}
