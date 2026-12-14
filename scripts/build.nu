# Build lfaudit.
use common.nu *

def main [] {
    repo-root
    heading "Building lfaudit"
    ^cargo build --release
}
