# Check prerequisites and install Quint with npm if it is missing.
use common.nu *

def main [] {
    repo-root
    heading "Prerequisites"
    for tool in [cargo node npm] {
        if (which $tool | is-empty) {
            error make {msg: $"($tool) is not installed (cargo: https://rustup.rs, node/npm: https://nodejs.org)"}
        }
        print $"  ($tool): ok"
    }
    if ($env.QUINT? | is-empty) and (which quint | is-empty) {
        heading $"Installing Quint ($QUINT_VERSION) with npm"
        ^npm install -g $"@informalsystems/quint@($QUINT_VERSION)"
    }
    print $"  quint: (run-quint --version | str trim)"
}
