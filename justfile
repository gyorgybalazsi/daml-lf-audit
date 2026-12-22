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

# Check the sample's properties with Quint's Veil backend: model checks and the Lean proof of safeIou (#124)
veil:
    nu scripts/veil.nu

# Write Lean theorems about Iou.Split and SloppyIou.Merge with `lfaudit lean` and check them with Lean (#125)
lean:
    nu scripts/lean.nu

# Set up Quint's Veil backend (Lean and Veil, ~10 min once); `just veil` runs it when needed
veil-setup:
    nu scripts/veil-setup.nu

# Vault benchmark: model the vault DAR and check its three variants (#10)
vault: build
    nu scripts/vault.nu

# Run the test suite, including the Quint test
test:
    nu scripts/test.nu

# Everything: setup, build, check, quint, with a summary at the end
demo:
    nu scripts/demo.nu

# Build the documentation book into docs/book/book, or `just docs serve` to preview it at http://localhost:3000 (needs `mdbook` 0.4 on PATH)
docs mode="build":
    mdbook {{mode}} docs/book

# Check that every relative Markdown link, and every link to this repository's main branch, names a tracked file
check-links:
    nu --no-config-file scripts/check-doc-links.nu
