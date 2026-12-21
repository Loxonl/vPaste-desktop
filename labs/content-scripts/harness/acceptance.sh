#!/usr/bin/env bash
# P5-06: run every row of harness/acceptance.tsv and record whether its entry actually ran.
# A row whose filter selects no test is NO-TEST (stale name), never a pass.
#   bash harness/acceptance.sh [out.tsv]
set -uo pipefail
cd "$(dirname "$0")/.."
out=${1:-$(mktemp)}; show=${1:-}
OFF=""; [ "${CARGO_NET_OFFLINE:-}" = "true" ] && OFF="--offline"
printf 'id\tacceptance\tentry\texit\tran\tpassed\tfailed\tverdict\topen\n' > "$out.tmp"
grep -v '^#' "${CS_ACCEPTANCE_TSV:-harness/acceptance.tsv}" | while IFS="$(printf '\t')" read -r id acc kind pkg target filter layer open; do
  [ -n "$id" ] || continue
  if [ "$kind" = cargo ]; then
    f=""; [ "$filter" != "-" ] && f="$filter"
    entry="cargo test $OFF -p $pkg --test $target ${f:+-- $f}"
    log=$(cargo test $OFF -q -p "$pkg" --test "$target" -- $f 2>&1); code=$?
    read -r p fl <<EOT
$(printf '%s\n' "$log" | awk '/^test result:/{for(i=1;i<=NF;i++){if($(i)~/passed;?/)p+=$(i-1); if($(i)~/failed;?/)f+=$(i-1)}} END{printf "%d %d",p,f}')
EOT
  else
    entry="node --test ui/test/$target.test.js"
    log=$(cd ui && node --test "test/$target.test.js" 2>&1); code=$?
    p=$(printf '%s\n' "$log" | awk '/^(# |ℹ )pass [0-9]+$/{print $NF}'); fl=$(printf '%s\n' "$log" | awk '/^(# |ℹ )fail [0-9]+$/{print $NF}')
  fi
  ran=$((p + fl))
  if [ "$ran" = 0 ]; then v="NO-TEST"; elif [ "$code" = 0 ] && [ "$fl" = 0 ]; then v="云端通过（$layer）"; else v="失败"; fi
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$id" "$acc" "$entry" "$code" "$ran" "$p" "$fl" "$v" "$open" >> "$out.tmp"
done
mv "$out.tmp" "$out"
awk -F'\t' 'NR>1{n++; if($8 ~ /通过/) ok++; else bad++} END{printf "rows %d, passed %d, other %d\n", n, ok, bad}' "$out" >&2
awk -F'\t' 'NR>1 && $8 !~ /通过/{print; bad++} END{exit (NR < 2 || bad > 0)}' "$out" >&2
status=$?
[ -n "$show" ] || cat "$out"
exit "$status"
