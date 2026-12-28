# Run the tests; the Quint tests run because QUINT is set (to the Bun command), and the
# plain-lean test checks its files with Lean when LEAN is set (see lean-bin).
use common.nu *

def main [] {
    repo-root
    heading "cargo test"
    let lean = (lean-bin)
    if $lean == null {
        print $"Lean ($LEAN_VERSION) not found: the plain-lean test skips its Lean checks"
    }
    let env_vars = {QUINT: (quint-cmd | str join " ")} | merge (if $lean != null { {LEAN: $lean} } else { {} })
    with-env $env_vars { ^cargo test --release }
}
