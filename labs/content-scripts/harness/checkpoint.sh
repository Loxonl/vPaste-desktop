#!/usr/bin/env bash
# Export, verify or restore a recoverable checkpoint of the experimental tree (P3 portable version).
#   export  <repo-root> <out-dir> <label>      -> <out-dir>/<label>.tar.gz + <label>.manifest
#   verify  <repo-root> <manifest>             -> base SHA, clean trunk, every manifest file present with its digest
#   restore <tarball> <manifest> <repo-root>   -> checks tarball digest, base, clean target, then unpacks into a
#                                                 staging directory, verifies there, and only then moves it in
#   ledger  <ledger-dir> <out-dir> <label>     -> <out-dir>/<label>-ledger.tar.gz + .manifest (top-level *.md,
#                                                 inventory/, evidence/; never checkpoints/)
#   unpack-ledger <tarball> <manifest> <new-dir> -> checks tarball digest, unpacks into a new empty directory, verifies
#   sums    <dir> <SHA256SUMS>                 -> checks a "digest  name" list relative to <dir>
#   tools                                      -> prints which digest and tar tools this machine will use
#
# Portability (P3-01): needs bash, git, tar (GNU tar or bsdtar), gzip, awk, sed, find, sort, mktemp and ONE of
# sha256sum (Linux, Git Bash) / shasum -a 256 (macOS) / openssl dgst -sha256. No GNU-only flags are required:
# exports add GNU tar's normalisation flags only when GNU tar is present; per-file digests in the manifest are what
# restores are checked against, so tarballs made by bsdtar verify the same way.
#
# Safe stops (exit codes): 2 export refused, 3 verify failed (base, trunk, digests), 4 restore refused before any
# change to the target, 5 missing tool, 1 usage. A restore never writes into the repository unless every check passed.
set -euo pipefail
LAB=labs/content-scripts
export LC_ALL=C
SELF=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")

die() { local code=$1; shift; echo "$*" >&2; exit "$code"; }

# --- digest helper: prints the lowercase hex SHA-256 of one file -----------------------------------------------
if command -v sha256sum >/dev/null 2>&1; then SHA_TOOL=sha256sum; sha() { sha256sum -- "$1" | awk '{print $1}' | tr -d '\\'; }
elif command -v shasum >/dev/null 2>&1; then SHA_TOOL="shasum -a 256"; sha() { shasum -a 256 -- "$1" | awk '{print $1}' | tr -d '\\'; }
elif command -v openssl >/dev/null 2>&1; then SHA_TOOL="openssl dgst -sha256"; sha() { openssl dgst -sha256 -r "$1" | awk '{print $1}' | tr -d '*\\'; }
else SHA_TOOL=""; sha() { die 5 "no SHA-256 tool: install coreutils (sha256sum), perl (shasum) or openssl"; }
fi
if tar --version 2>/dev/null | grep -q 'GNU tar'; then TAR_KIND=gnu; else TAR_KIND=other; fi

need() { for t in "$@"; do command -v "$t" >/dev/null 2>&1 || die 5 "missing tool: $t"; done; [ -n "$SHA_TOOL" ] || sha; }

# Names that must never enter a package: keys and credentials, env files, real-content dumps, caches, build products.
refuse() {
  if grep -E -i '(^|/)(\.env[^/]*|id_(rsa|ed25519|ecdsa)[^/]*|[^/]*\.(pem|key|p12|pfx|keychain|sqlite|db)|(secrets?|credentials?|tokens?)[^/]*\.(json|txt|toml)|\.DS_Store)$|(^|/)(target|node_modules|\.cache|__pycache__)/' "$1"; then
    die 2 "refusing: the files above look like credentials, real content, caches or build products"; fi
}

# Writes "digest  path" for every path in list file $1 (paths relative to the current directory).
digest_list() { while IFS= read -r f; do [ -n "$f" ] || continue; printf '%s  %s\n' "$(sha "$f")" "$f"; done < "$1"; }

# Checks "digest  path" lines on stdin relative to the current directory; prints failures, returns non-zero on any.
check_lines() {
  local bad=0 n=0 line want f got
  while IFS= read -r line; do
    line=${line%$'\r'}; [ -n "$line" ] || continue
    want=${line%%  *}; f=${line#*  }; f=${f#\*}; n=$((n+1))
    if [ ! -f "$f" ]; then echo "MISSING $f" >&2; bad=$((bad+1)); continue; fi
    got=$(sha "$f")
    [ "$got" = "$want" ] || { echo "DIGEST MISMATCH $f" >&2; bad=$((bad+1)); }
  done
  CHECKED=$n
  [ "$bad" -eq 0 ]
}

field() { awk -v k="$1" '$1==k{print $2; exit}' "$2"; }
body() { sed -n '/^--$/,$p' "$1" | sed '1d'; }

# Tar members must stay under the expected prefix: no absolute paths, no "..", no links leaving it.
safe_members() {
  local tarball=$1 prefix=$2 m
  while IFS= read -r m; do
    m=${m#./}
    case "$m" in /*|..|../*|*/../*|*/..) die 4 "unsafe member in tarball: $m";; esac
    [ -z "$prefix" ] || case "$m" in "$prefix"|"$prefix"/*|labs|labs/) ;; *) die 4 "member outside $prefix: $m";; esac
  done < <(tar -tzf "$tarball")
  if tar -tvzf "$tarball" | grep -q '^[lh]'; then die 4 "tarball contains links; refusing"; fi
}

cmd=${1:-}
case "$cmd" in
tools)
  need git tar gzip awk sed find sort mktemp
  echo "sha256: $SHA_TOOL"; echo "tar: $TAR_KIND ($(tar --version 2>/dev/null | head -1))"; echo "bash: $BASH_VERSION"
  ;;
export)
  [ $# -eq 4 ] || die 1 "usage: export <repo-root> <out-dir> <label>"
  need git tar gzip
  root=$(cd "$2" && pwd); mkdir -p "$3"; out=$(cd "$3" && pwd); label=$4
  cd "$root"
  [ -z "$(git status --porcelain --untracked-files=no)" ] || die 2 "tracked changes present; refusing"
  if git status --porcelain --untracked-files=all | grep -v "^?? $LAB/" | grep -q .; then die 2 "untracked files outside $LAB; refusing"; fi
  [ ! -e "$out/$label.tar.gz" ] && [ ! -e "$out/$label.manifest" ] || die 2 "$label already exists in $out; refusing to overwrite"
  list=$(mktemp)
  find "$LAB" -type f -not -path "*/target/*" -not -path "*/node_modules/*" -not -path "*/.cache/*" | sort > "$list"
  refuse "$list"
  if [ "$TAR_KIND" = gnu ]; then tar --owner=0 --group=0 --numeric-owner --mtime='2026-01-01 00:00Z' -czf "$out/$label.tar.gz" -T "$list"
  else tar -czf "$out/$label.tar.gz" -T "$list"; fi
  {
    echo "label $label"; echo "base $(git rev-parse HEAD)"; echo "created $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "files $(wc -l < "$list" | tr -d ' ')"; echo "tarball $(sha "$out/$label.tar.gz")"; echo "--"
    digest_list "$list"
  } > "$out/$label.manifest"
  rm -f "$list"
  echo "exported $out/$label.tar.gz"
  ;;
verify)
  [ $# -eq 3 ] || die 1 "usage: verify <repo-root> <manifest>"
  need git
  root=$(cd "$2" && pwd); man=$(cd "$(dirname "$3")" && pwd)/$(basename "$3")
  base=$(field base "$man"); files=$(field files "$man")
  cd "$root"
  head=$(git rev-parse HEAD 2>/dev/null) || die 3 "$root is not a git repository"
  [ "$head" = "$base" ] || die 3 "base mismatch: HEAD $head != manifest base $base"
  [ -z "$(git status --porcelain --untracked-files=no)" ] || die 3 "trunk modified (tracked changes present)"
  check_lines < <(body "$man") || die 3 "digest check failed"
  [ "$CHECKED" = "$files" ] || die 3 "manifest lists $CHECKED files but header says $files"
  extra=$(find "$LAB" -type f -not -path "*/target/*" -not -path "*/node_modules/*" -not -path "*/.cache/*" | wc -l | tr -d ' ')
  [ "$extra" = "$files" ] || echo "note: $LAB holds $extra files (manifest $files); newer work present, nothing overwritten" >&2
  echo "verified $files files at $base"
  ;;
restore)
  [ $# -eq 4 ] || die 1 "usage: restore <tarball> <manifest> <repo-root>"
  need git tar gzip
  tarball=$2; man=$(cd "$(dirname "$3")" && pwd)/$(basename "$3"); root=$(cd "$4" && pwd)
  want=$(field tarball "$man"); base=$(field base "$man")
  [ "$(sha "$tarball")" = "$want" ] || die 4 "tarball digest mismatch: $(sha "$tarball") != manifest $want"
  head=$(git -C "$root" rev-parse HEAD 2>/dev/null) || die 4 "$root is not a git repository"
  [ "$head" = "$base" ] || die 4 "wrong base: HEAD $head != manifest base $base (check out the base commit first)"
  [ ! -e "$root/$LAB" ] || die 4 "$LAB already exists in $root; refusing to overwrite (save it elsewhere first)"
  dirty=$(git -C "$root" status --porcelain --untracked-files=all)
  [ -z "$dirty" ] || { printf '%s\n' "$dirty" | head -20 >&2; die 4 "target has unsaved changes or untracked files (above); refusing"; }
  safe_members "$tarball" "$LAB"
  stage=$(mktemp -d "$root/.cs-restore.XXXXXX")
  trap 'rm -rf "$stage"' EXIT
  tar -xzf "$tarball" -C "$stage"
  ( cd "$stage" && check_lines < <(body "$man") ) || die 4 "staged files do not match the manifest; target left unchanged"
  n=$(cd "$stage" && find "$LAB" -type f | wc -l | tr -d ' ')
  [ "$n" = "$(field files "$man")" ] || die 4 "tarball holds $n files, manifest says $(field files "$man"); target left unchanged"
  mkdir -p "$root/labs"; mv "$stage/$LAB" "$root/$LAB"
  rm -rf "$stage"; trap - EXIT
  # X-P51-1: "$0" is a bare name when run as `bash checkpoint.sh` from its own folder; call the file by its path.
  bash "$SELF" verify "$root" "$man"
  ;;
ledger)
  [ $# -eq 4 ] || die 1 "usage: ledger <ledger-dir> <out-dir> <label>"
  need tar gzip
  src=$(cd "$2" && pwd); mkdir -p "$3"; out=$(cd "$3" && pwd); label=$4
  [ ! -e "$out/$label-ledger.tar.gz" ] || die 2 "$label-ledger already exists; refusing to overwrite"
  list=$(mktemp)
  ( cd "$src" && { find . -maxdepth 1 -type f -name '*.md'; find inventory evidence -type f 2>/dev/null; } | sed 's|^\./||' | sort ) > "$list"
  refuse "$list"
  if [ "$TAR_KIND" = gnu ]; then tar --owner=0 --group=0 --numeric-owner --mtime='2026-01-01 00:00Z' -czf "$out/$label-ledger.tar.gz" -C "$src" -T "$list"
  else tar -czf "$out/$label-ledger.tar.gz" -C "$src" -T "$list"; fi
  { echo "label $label-ledger"; echo "created $(date -u +%Y-%m-%dT%H:%M:%SZ)"; echo "files $(wc -l < "$list" | tr -d ' ')"
    echo "tarball $(sha "$out/$label-ledger.tar.gz")"; echo "--"
    ( cd "$src" && digest_list "$list" ); } > "$out/$label-ledger.manifest"
  rm -f "$list"
  echo "exported $out/$label-ledger.tar.gz"
  ;;
unpack-ledger)
  [ $# -eq 4 ] || die 1 "usage: unpack-ledger <tarball> <manifest> <new-dir>"
  need tar gzip
  tarball=$2; man=$(cd "$(dirname "$3")" && pwd)/$(basename "$3"); dest=$4
  want=$(field tarball "$man")
  [ "$(sha "$tarball")" = "$want" ] || die 4 "tarball digest mismatch"
  if [ -e "$dest" ] && [ -n "$(ls -A "$dest" 2>/dev/null)" ]; then die 4 "$dest is not empty; refusing to overwrite"; fi
  safe_members "$tarball" ""
  mkdir -p "$dest"; tar -xzf "$tarball" -C "$dest"
  ( cd "$dest" && check_lines < <(body "$man") ) || die 3 "ledger digest check failed"
  echo "verified $(field files "$man") ledger files in $dest"
  ;;
sums)
  [ $# -eq 3 ] || die 1 "usage: sums <dir> <SHA256SUMS>"
  list=$(cd "$(dirname "$3")" && pwd)/$(basename "$3")
  ( cd "$2" && check_lines < "$list" && echo "OK $CHECKED files" ) || die 3 "SHA256SUMS check failed"
  ;;
*) die 1 "usage: checkpoint.sh tools|export|verify|restore|ledger|unpack-ledger|sums ...";;
esac
