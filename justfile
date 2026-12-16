# Recipes for the daml-lf-audit demo. Each recipe runs a Nushell script in scripts/.
# Needs: just, nu (Nushell), cargo, and Bun (or npm) to install and run Quint.  `just` lists the recipes.

set shell := ["nu", "-c"]

# List the recipes
default:
    @just --list

# Check the tools and install Quint (Bun, else npm) if it's missing
setup:
    nu scripts/setup.nu

# Build lfaudit (release)
build:
    nu scripts/build.nu

# Static security checks on the sample DAR (expect 7 findings, none on Iou)
check: build
    nu scripts/check.nu

# Generate the Quint model from the sample DAR and run the properties on it
quint: build
    nu scripts/quint.nu

# Vault benchmark: model the vault DAR and check its three variants (#10)
vault: build
    nu scripts/vault.nu

# Mermaid diagrams: each sample's contract lifecycle, and the Quint traces that violate a property (#41)
diagrams: build
    nu scripts/diagrams.nu

# Run the test suite, including the Quint test
test:
    nu scripts/test.nu

# Everything: setup, build, check, quint, with a summary at the end
demo:
    nu scripts/demo.nu
