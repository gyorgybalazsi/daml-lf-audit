# Check prerequisites and install Quint with Bun if it is missing.
use common.nu *

def main [] {
    repo-root
    heading "Prerequisites"
    for tool in [cargo bun] {
        if (which $tool | is-empty) {
            error make {msg: $"($tool) is not installed \(cargo: https://rustup.rs, bun: https://bun.sh\)"}
        }
        print $"  ($tool): ok"
    }
    let bin = (^bun pm bin -g | str trim | path join quint)
    if ($env.QUINT? | is-empty) and not ($bin | path exists) {
        heading $"Installing Quint ($QUINT_VERSION) with Bun"
        ^bun add -g $"@informalsystems/quint@($QUINT_VERSION)"
    }
    print $"  quint: (run-quint --version | str trim)"
}
