#!/usr/bin/env bash
# P5-06: tell P3, P4 and the current working copy apart, file by file, from manifests only.
#   bash harness/lineage.sh <P3-FINAL.manifest> <P4-FINAL.manifest> [repo-root]
# Prints one line per file: <class>\t<path>, classes: P3 (unchanged since P3), P4 (changed or
# added in P4, unchanged since), NOW (changed or added after P4), GONE-P4 / GONE-NOW (removed).
# Ignores build output (target/, node_modules/). Read-only; bash 3.2 compatible.
set -euo pipefail
p3=$1; p4=$2; root=${3:-$(cd "$(dirname "$0")/../../.." && pwd)}
if command -v sha256sum >/dev/null 2>&1; then S="sha256sum"; elif command -v shasum >/dev/null 2>&1; then S="shasum -a 256"; else S="openssl dgst -sha256 -r"; fi
body() { sed -n '/^--$/,$p' "$1" | sed '1d' | awk '{print $2"\t"$1}' | LC_ALL=C sort; }
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
body "$p3" > "$t/p3"; body "$p4" > "$t/p4"
(cd "$root" && find labs/content-scripts -type f ! -path '*/target/*' ! -path '*/node_modules/*' | LC_ALL=C sort | while IFS= read -r f; do printf '%s\t%s\n' "$f" "$($S < "$f" | awk '{print $1}')"; done) > "$t/now"
LC_ALL=C join -t "$(printf '\t')" -a1 -a2 -e - -o 0,1.2,2.2 "$t/p3" "$t/p4" > "$t/34"
LC_ALL=C join -t "$(printf '\t')" -a1 -a2 -e - -o 0,1.2,1.3,2.2 "$t/34" "$t/now" | awk -F'\t' '{
  f=$1; a=$2; b=$3; c=$4
  if (c=="-") { print (b=="-" ? "GONE-P4" : "GONE-NOW") "\t" f; next }
  if (b!="-" && c!=b) { print "NOW\t" f; next }
  if (b=="-") { print "NOW\t" f; next }
  if (a==b) print "P3\t" f; else print "P4\t" f }'
