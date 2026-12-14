# The whole demo: prerequisites, build, static checks, Quint model and properties.
use common.nu *

def main [] {
    repo-root
    nu scripts/setup.nu
    nu scripts/build.nu
    nu scripts/check.nu
    nu scripts/quint.nu
}
