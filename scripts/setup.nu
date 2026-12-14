# Check prerequisites and install Quint: with Bun, or with npm if Bun is
# not installed.
use common.nu *

def main [] {
    repo-root
    heading "Prerequisites"
    if (which cargo | is-empty) {
        error make {msg: "cargo is not installed: https://rustup.rs"}
    }
    print "  cargo: ok"
    let installer = (if (which bun | is-not-empty) { "bun" } else if (which npm | is-not-empty) { "npm" } else {
        error make {msg: "neither Bun (https://bun.sh) nor npm (https://nodejs.org) is installed"}
    })
    print $"  ($installer): ok"
    let have = ($env.QUINT? | is-not-empty) or (if $installer == "bun" { (bun-quint) != null } else { which quint | is-not-empty })
    if not $have {
        heading $"Installing Quint ($QUINT_VERSION) with ($installer)"
        let pkg = $"@informalsystems/quint@($QUINT_VERSION)"
        if $installer == "bun" { ^bun add -g $pkg } else { ^npm install -g $pkg }
    }
    print $"  quint: (run-quint --version | str trim)"
}
