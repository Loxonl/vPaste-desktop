#!/usr/bin/env bash
# Safe-stop self-test for harness/checkpoint.sh (P3-01).
#   bash checkpoint-selftest.sh <git-url-or-path of vPaste-desktop> <delivery-dir> [lab-label]
# <delivery-dir> holds <label>.tar.gz/.manifest, <label>-ledger.tar.gz/.manifest and SHA256SUMS
# (for the P2 package: the inner vPaste-CS-P2-delivery/ directory, label P2-FINAL).
# Runs every case once per available digest tool (sha256sum, shasum, openssl) by hiding the others from PATH.
# Works only in a fresh temporary directory; never touches the given repository or delivery directory.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
CK=$here/checkpoint.sh
repo=${1:?repo}; del=$(cd "${2:?delivery dir}" && pwd); label=${3:-P2-FINAL}
man=$del/$label.manifest; tgz=$del/$label.tar.gz
base=$(awk '$1=="base"{print $2}' "$man")
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
pass=0; fail=0
ok()   { pass=$((pass+1)); echo "PASS [$mode] $*"; }
bad()  { fail=$((fail+1)); echo "FAIL [$mode] $*"; }
expect() { # expect <exit-code> <name> <cmd...>
  local want=$1 name=$2; shift 2
  local out; out=$("$@" 2>&1); local got=$?
  if [ "$got" = "$want" ]; then ok "$name -> exit $got: $(printf '%s' "$out" | tail -1)"; else bad "$name: want exit $want, got $got: $out"; fi
}
git clone -q "$repo" "$work/src" || { echo "clone failed"; exit 1; }
git -C "$work/src" cat-file -e "$base^{commit}" || { echo "base $base not in $repo"; exit 1; }
fresh() { rm -rf "$1"; git clone -q --shared "$work/src" "$1" && git -C "$1" checkout -q --detach "$base"; }
# PATH without the given digest tools (each other tool linked in).
shim() {
  local d=$work/shim-$1; shift; mkdir -p "$d"
  local f n
  # Standard system directories only, so wrappers installed by the test machine do not leak in.
  for dir in /usr/local/bin /usr/bin /bin /usr/sbin /sbin; do [ -d "$dir" ] || continue
    for f in "$dir"/*; do n=$(basename "$f"); [ -e "$d/$n" ] && continue
      case " $* " in *" $n "*) continue;; esac; ln -s "$f" "$d/$n"; done; done
  echo "$d"
}
modes="sha256sum"; command -v shasum >/dev/null && modes="$modes shasum"; command -v openssl >/dev/null && modes="$modes openssl"
for mode in $modes; do
  case $mode in sha256sum) P=$PATH;; shasum) P=$(shim shasum sha256sum);; openssl) P=$(shim openssl sha256sum shasum);; esac
  run() { PATH=$P bash "$CK" "$@"; }
  t=$work/$mode; mkdir -p "$t"
  tool=$(run tools | awk -F': ' '/^sha256/{print $2}')
  case "$tool" in "$mode"*) ok "digest tool is $tool";; *) bad "digest tool is $tool, expected $mode";; esac
  expect 0 "outer SHA256SUMS" run sums "$del" "$del/SHA256SUMS"
  # Tamper with a file the list actually names (P2 ships README.txt, P3 README.md; a new stray file would not be caught).
  cp -R "$del" "$t/del-bad"; printf 'x' >> "$t/del-bad/$(awk 'NR==1{f=$2; sub(/^\*/,"",f); print f}' "$del/SHA256SUMS")"
  expect 3 "tampered file vs SHA256SUMS" run sums "$t/del-bad" "$t/del-bad/SHA256SUMS"
  fresh "$t/ok";        expect 0 "restore into clean clone at base" run restore "$tgz" "$man" "$t/ok"
  expect 0 "verify restored tree" run verify "$t/ok" "$man"
  # X-P51-1: the README runs it as `bash checkpoint.sh restore ...` from the delivery folder.
  mkdir -p "$t/rel"; cp "$CK" "$t/rel/checkpoint.sh"; fresh "$t/okrel"
  expect 0 "restore run by bare name from its own folder" bash -c "cd '$t/rel' && PATH='$P' bash checkpoint.sh restore '$tgz' '$man' '$t/okrel'"
  echo tamper >> "$t/ok/$(awk '/^--$/{f=1;next} f{print $2; exit}' "$man")"
  expect 3 "verify after editing a lab file" run verify "$t/ok" "$man"
  fresh "$t/wrong";     git -C "$t/wrong" checkout -q --detach "$base~1"
  expect 4 "restore at wrong base" run restore "$tgz" "$man" "$t/wrong"
  [ ! -e "$t/wrong/labs" ] && ok "wrong base left target unchanged" || bad "wrong base wrote labs/"
  cp "$tgz" "$t/corrupt.tar.gz"; printf 'x' >> "$t/corrupt.tar.gz"; fresh "$t/c"
  expect 4 "restore with corrupted tarball" run restore "$t/corrupt.tar.gz" "$man" "$t/c"
  fresh "$t/exists"; mkdir -p "$t/exists/labs/content-scripts"; echo newer > "$t/exists/labs/content-scripts/NEWER.md"
  expect 4 "restore over existing labs/content-scripts" run restore "$tgz" "$man" "$t/exists"
  [ "$(cat "$t/exists/labs/content-scripts/NEWER.md")" = newer ] && ok "existing newer work kept" || bad "newer work changed"
  fresh "$t/untracked"; echo draft > "$t/untracked/notes.txt"
  expect 4 "restore into target with untracked file" run restore "$tgz" "$man" "$t/untracked"
  fresh "$t/modified"; echo x >> "$t/modified/README.md"
  expect 4 "restore into target with tracked change" run restore "$tgz" "$man" "$t/modified"
  awk 'BEGIN{d=0} /^--$/{print;d=1;next} d==1{sub(/^[0-9a-f]/, ($0 ~ /^0/ ? "1" : "0")); d=2} {print}' "$man" > "$t/m.manifest"
  fresh "$t/stage";  expect 4 "restore when one file differs from manifest" run restore "$tgz" "$t/m.manifest" "$t/stage"
  [ ! -e "$t/stage/labs" ] && [ -z "$(ls -A "$t/stage" | grep '^\.cs-restore')" ] && ok "staging cleaned, target unchanged" || bad "staging left behind"
  expect 1 "missing arguments" run restore "$tgz"
  if [ -e "$del/$label-ledger.tar.gz" ]; then
    expect 0 "unpack ledger into new dir" run unpack-ledger "$del/$label-ledger.tar.gz" "$del/$label-ledger.manifest" "$t/ledger"
    expect 4 "unpack ledger into non-empty dir" run unpack-ledger "$del/$label-ledger.tar.gz" "$del/$label-ledger.manifest" "$t/ledger"
  fi
done
echo "checkpoint selftest: $pass passed, $fail failed (modes: $modes)"
[ "$fail" -eq 0 ]
