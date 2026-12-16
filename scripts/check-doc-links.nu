# Check every relative Markdown link, and every link to this repository's main branch, in the
# tracked Markdown files: each must name a tracked file or folder. `just check-links` runs it, and
# so does CI's docs workflow.
#
# Usage: nu scripts/check-doc-links.nu [repository root]
# Anchors (#...) are not checked, and neither are links to other sites.
# Adapted from alt-canton's scripts/check-doc-links.nu (2026-12-16).

const repo = "https://github.com/gyorgybalazsi/daml-lf-audit/"

# Resolve `.` and `..` in a relative path without touching the file system.
def normalize [p: string] {
    $p | split row "/" | reduce --fold [] {|seg, acc|
        match $seg {
            "" | "." => $acc
            ".." => ($acc | drop 1)
            _ => ($acc | append $seg)
        }
    } | str join "/"
}

# The link targets in one Markdown text, with code blocks and inline code removed first.
def targets [text: string] {
    let prose = ($text
        | str replace --all --regex '(?s)```.*?```' ''
        | str replace --all --regex '(?s)~~~.*?~~~' ''
        | str replace --all --regex '`[^`\n]*`' '')
    let inline = ($prose | parse --regex '\]\((?<t>[^)\s]+)(?:\s+"[^"]*")?\)' | get t)
    let defs = ($prose | parse --regex '(?m)^\[[^\]]+\]:\s*(?<t>\S+)' | get t)
    $inline | append $defs
}

def main [root: path = "."] {
    let tracked = (^git -C $root ls-files | lines)
    let folders = ($tracked | each {|p|
        let parts = ($p | split row "/")
        1..<($parts | length) | each {|i| $parts | first $i | str join "/" }
    } | flatten | uniq)
    let known = ($tracked | append $folders)
    let bad = ($tracked
        | where {|f| $f | str ends-with ".md" }
        | each {|f|
            let dir = ($f | path dirname)
            targets (open --raw ($root | path join $f)) | each {|target|
                let url = ($target | split row "#" | first | url decode)
                let path = if ($url | is-empty) {
                    null
                } else if ($url | str starts-with $"($repo)blob/main/") or ($url | str starts-with $"($repo)tree/main/") {
                    $url | split row "/main/" | skip 1 | str join "/main/" | str trim --right --char "/"
                } else if ($url =~ '^[a-z]+:') {
                    null
                } else if ($url | str starts-with "/") {
                    $url | str trim --left --char "/"
                } else {
                    normalize $"($dir)/($url)"
                }
                if $path != null and $path not-in $known { $"($f): ($target)" }
            }
        }
        | flatten)
    if ($bad | is-empty) {
        print "every link names a tracked file"
    } else {
        $bad | each {|line| print $line } | ignore
        exit 1
    }
}
