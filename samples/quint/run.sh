#!/usr/bin/env bash
# Regenerate the Quint model from the sample DAR and check the properties.
# Needs Quint (npm i @informalsystems/quint). Uses the TypeScript simulator
# backend so no extra download is needed.
set -euo pipefail
cd "$(dirname "$0")"
QUINT=${QUINT:-quint}
cargo run --release -q --bin lfaudit -- quint ../sdk-3.7.1/dar-audit-sample-1.0.0.dar -o dar_audit_sample.qnt
mkdir -p out
for inv in noMintSloppyIou noMintSloppyIouBesidesDuplicate noTheftSloppyIou; do
  echo "== $inv"
  $QUINT run props.qnt --main=props --invariant=$inv --max-steps=3 --max-samples=5000 \
    --backend=typescript --seed=7 --out-itf=out/$inv.itf.json >out/$inv.txt 2>&1 || true
  tail -3 out/$inv.txt
done
echo "== safeIou (expected: no violation)"
$QUINT run props.qnt --main=props --invariant=safeIou --max-steps=8 --max-samples=10000 \
  --backend=typescript --seed=7 >out/safeIou.txt 2>&1
grep -E "^\[(ok|violation)\]" out/safeIou.txt
