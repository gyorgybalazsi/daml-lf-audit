# Run the static checks on the sample DAR.
use common.nu *

def main [] {
    repo-root
    heading $"lfaudit check ($DAR)"
    # exit code 0: --fail-on is not used here
    ^$LFAUDIT check $DAR
}
