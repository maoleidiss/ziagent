#!/usr/bin/env bash
# Assert that a binary requires no glibc symbols newer than the baseline.
#
# Why this gate exists: glibc is backward compatible — a binary built against
# glibc 2.35 (Ubuntu 22.04) runs on every newer glibc (2.36 Debian 12,
# 2.39 Ubuntu 24.04, 2.4x Ubuntu 26.04, ...). But a binary that references
# even one GLIBC_2.39 symbol (e.g. pidfd_spawnp, pulled in by a newer link)
# fails to start on 22.04 with "version `GLIBC_2.39' not found" — weak
# references do not save you, the version need itself is fatal at load time.
# So the rule is strict: max(required GLIBC) <= baseline, no exceptions.
#
# Usage: check-glibc-baseline.sh <binary> [baseline-glibc-version]
# Exit:  0 = within baseline, 1 = exceeds baseline, 2 = tooling problem.
set -euo pipefail

BIN="${1:?usage: check-glibc-baseline.sh <binary> [baseline]}"
BASE="${2:-2.35}"

if ! command -v objdump >/dev/null 2>&1; then
  echo "check-glibc-baseline: objdump not found (install binutils)" >&2
  exit 2
fi
if [ ! -f "$BIN" ]; then
  echo "check-glibc-baseline: no such file: $BIN" >&2
  exit 2
fi

MAXVER=$(objdump -T "$BIN" | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' | sed 's/^GLIBC_//' | sort -Vu | tail -n 1)
if [ -z "$MAXVER" ]; then
  echo "check-glibc-baseline: no GLIBC version references found in $BIN (static binary?)" >&2
  exit 2
fi

# Version-compare with sort -V: the greater of (MAXVER, BASE) decides.
TOP=$(printf '%s\n%s\n' "$MAXVER" "$BASE" | sort -V | tail -n 1)
if [ "$TOP" = "$MAXVER" ] && [ "$MAXVER" != "$BASE" ]; then
  echo "FAIL: $BIN requires GLIBC_$MAXVER > baseline GLIBC_$BASE" >&2
  echo "Newer-than-baseline references:" >&2
  objdump -T "$BIN" | grep -E "GLIBC_2\.(3[6-9]|[4-9][0-9])" | sort -u >&2 || true
  exit 1
fi

echo "OK: $BIN needs at most GLIBC_$MAXVER (baseline GLIBC_$BASE)"
