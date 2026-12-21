#!/usr/bin/env bash
# P15-07: one replay entry for the three P14 risks (R1 same library, R2 intent before handover,
# R3 final status lost). Usage: bash harness/risks.sh [r1|r2|r3|all] [seed]
# Prints the RISK lines (one JSON object per case). Exit 0 when every case ran.
set -uo pipefail
cd "$(dirname "$0")/.."
case "${1:-all}" in r1) F=r1_;; r2) F=r2_;; r3) F=r3;; all) F="";; *) echo "usage: $0 [r1|r2|r3|all] [seed]" >&2; exit 2;; esac
CS_RISK_SEED="${2:-1}" cargo test ${CARGO_NET_OFFLINE:+--offline} -q -p cs-harness --test risks -- --nocapture --test-threads=1 $F 2>&1 | grep -oE "RISK.*|test result.*|panicked.*|FAILED.*"
exit "${PIPESTATUS[0]}"
