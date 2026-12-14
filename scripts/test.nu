# Run the tests; the Quint test runs because QUINT is set (to the Bun command).
use common.nu *

def main [] {
    repo-root
    heading "cargo test"
    with-env {QUINT: (quint-cmd | str join " ")} { ^cargo test --release }
}
