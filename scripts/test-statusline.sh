#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Sandboxed tests for reliquat-statusline. Needs only bash, jq, coreutils.

if ! command -v jq >/dev/null 2>&1; then
  echo "SKIP: jq not found"
  exit 0
fi

SCRIPT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/reliquat-statusline"
ROOT=$(mktemp -d) || exit 1
trap 'rm -rf -- "$ROOT"' EXIT

PASS=0
FAILED=0
CASE_OK=1

# Fresh sandbox for each case.
new_env() {
  rm -rf -- "$ROOT/home"
  export HOME="$ROOT/home"
  export XDG_CACHE_HOME="$HOME/cache"
  export XDG_CONFIG_HOME="$HOME/config"
  export CLAUDE_CONFIG_DIR="$HOME/claude"
  mkdir -p "$HOME" "$CLAUDE_CONFIG_DIR"
  CACHE="$XDG_CACHE_HOME/reliquat/rate_limits.json"
  CHAIN="$XDG_CONFIG_HOME/reliquat/statusline-chain"
  SETTINGS="$CLAUDE_CONFIG_DIR/settings.json"
  CASE_OK=1
  CASE_MSG=""
}

check() { # check <description> <command...>
  local d=$1
  shift
  if ! "$@"; then
    CASE_OK=0
    CASE_MSG+=" [$d]"
  fi
}

end_case() {
  if ((CASE_OK)); then
    echo "ok - $1"
    PASS=$((PASS + 1))
  else
    echo "FAIL - $1:$CASE_MSG"
    FAILED=$((FAILED + 1))
  fi
}

run() { "$SCRIPT" "$@"; } # stdin inherited
now() { date +%s; }
# Build input: inp <five_pct|-> <five_reset> <seven_pct|-> <seven_reset>
inp() {
  local parts=()
  [[ $1 != - ]] && parts+=("\"five_hour\":{\"used_percentage\":$1,\"resets_at\":$2}")
  [[ $3 != - ]] && parts+=("\"seven_day\":{\"used_percentage\":$3,\"resets_at\":$4}")
  local IFS=,
  printf '{"session_id":"s","model":{"display_name":"Opus"},"context_window":{"used_percentage":25.7},"rate_limits":{%s}}' "${parts[*]}"
}
cj() { jq -r "$1" "$CACHE" 2>/dev/null; } # query cache
write_cache() { mkdir -p "$(dirname "$CACHE")" && printf '%s\n' "$1" >"$CACHE"; }
eq() { [[ $1 == "$2" ]]; }

R=$(($(now) + 10000))

new_env
inp 72.5 "$R" 10 "$((R + 5000))" | run >/dev/null
check "file exists" test -f "$CACHE"
check "valid json" jq -e . "$CACHE" >/dev/null
check "version" eq "$(cj .version)" 1
check "five pct" eq "$(cj .five_hour.used_percentage)" 72.5
check "five reset" eq "$(cj .five_hour.resets_at)" "$R"
check "seven pct" eq "$(cj .seven_day.used_percentage)" 10
d=$(($(now) - $(cj .five_hour.captured_at)))
check "captured_at recent" test "$d" -ge 0 -a "$d" -le 5
check "mode 600" eq "$(stat -c %a "$CACHE")" 600
end_case "first capture"

new_env
echo '{"model":{"display_name":"Opus"}}' | run >/dev/null
check "no file" test ! -e "$CACHE"
write_cache '{"version":1,"five_hour":{"used_percentage":5,"resets_at":1000,"captured_at":900}}'
before=$(cksum <"$CACHE")
echo '{"model":{"display_name":"Opus"},"rate_limits":{}}' | run >/dev/null
check "cache unchanged" eq "$(cksum <"$CACHE")" "$before"
end_case "input without rate_limits"

new_env
inp 10 "$R" 20 "$((R + 5000))" | run >/dev/null
inp 30 "$R" - - | run >/dev/null
check "five updated" eq "$(cj .five_hour.used_percentage)" 30
check "seven kept" eq "$(cj .seven_day.used_percentage)" 20
check "seven reset kept" eq "$(cj .seven_day.resets_at)" "$((R + 5000))"
printf '{"rate_limits":{"five_hour":{"used_percentage":"x","resets_at":%s}}}' "$R" | run >/dev/null
check "invalid window keeps stored" eq "$(cj .five_hour.used_percentage)" 30
end_case "single window keeps the other"

new_env
inp - - 58 "$((R + 5000))" | run >/dev/null
inp - - 43 "$((R + 5000))" | run >/dev/null
check "lower weekly replaces" eq "$(cj .seven_day.used_percentage)" 43
end_case "weekly lower in same window"

new_env
inp 10 "$R" - - | run >/dev/null
inp 20 "$R" - - | run >/dev/null
check "higher updates" eq "$(cj .five_hour.used_percentage)" 20
inp 15 "$R" - - | run >/dev/null
check "lower replaces" eq "$(cj .five_hour.used_percentage)" 15
write_cache "{\"version\":1,\"five_hour\":{\"used_percentage\":20,\"resets_at\":$R,\"captured_at\":100}}"
inp 20 "$R" - - | run >/dev/null
check "equal refreshes captured_at" test "$(cj .five_hour.captured_at)" -gt 1000
end_case "same window merge"

new_env
inp 80 "$R" - - | run >/dev/null
inp 5 "$((R + 18000))" - - | run >/dev/null
check "newer window replaces" eq "$(cj .five_hour.used_percentage)" 5
check "newer window reset" eq "$(cj .five_hour.resets_at)" "$((R + 18000))"
inp 90 "$R" - - | run >/dev/null
check "older window replaces" eq "$(cj .five_hour.used_percentage)" 90
check "older window reset" eq "$(cj .five_hour.resets_at)" "$R"
end_case "newer / older window"

new_env
inp 50 "$R" - - | run >/dev/null
inp 40 "$((R + 30))" - - | run >/dev/null
check "+30s same window, lower replaces" eq "$(cj .five_hour.used_percentage)" 40
inp 60 "$((R - 30))" - - | run >/dev/null
check "-30s same window, higher taken" eq "$(cj .five_hour.used_percentage)" 60
end_case "resets_at offset of 30s"

new_env
mkdir -p "$(dirname "$CACHE")"
echo 'not json' >"$CACHE"
inp 12 "$R" - - | run >/dev/null
check "valid json" jq -e . "$CACHE" >/dev/null
check "value" eq "$(cj .five_hour.used_percentage)" 12
end_case "corrupt cache replaced"

new_env
printf '{"rate_limits":{"five_hour":{"used_percentage":"x","resets_at":%s}}}' "$R" | run >/dev/null
check "exit ok" eq "$?" 0
check "no file" test ! -e "$CACHE"
inp - - 33 "$R" | sed 's/"rate_limits":{/"rate_limits":{"five_hour":{"used_percentage":"x","resets_at":1},/' | run >/dev/null
check "bad window ignored" eq "$(cj .five_hour)" null
check "good window kept" eq "$(cj .seven_day.used_percentage)" 33
end_case "non numeric values"

new_env
inp 23.5 "$R" - - | run >/dev/null
check "float" eq "$(cj .five_hour.used_percentage)" 23.5
end_case "floats preserved"

new_env
echo 'this is { not json' | run >/dev/null
check "exit 0" eq "$?" 0
check "no file" test ! -e "$CACHE"
end_case "non JSON input"

new_env
out=$(inp - - - - | run)
check "model" grep -q 'Opus' <<<"$out"
check "percentage" grep -q '25% context' <<<"$out"
out=$(echo '{"model":{"display_name":"Opus"},"context_window":{"used_percentage":null}}' | run)
check "null is 0%" grep -q '0% context' <<<"$out"
end_case "default line"

new_env
mkdir -p "$(dirname "$CHAIN")"
printf '# comment\n\ncat > "%s/stdin.copy"; echo chained-out; exit 3\n' "$ROOT" >"$CHAIN"
input=$(inp 44 "$R" - -)
out=$(printf '%s' "$input" | run)
rc=$?
check "exit code propagated" eq "$rc" 3
check "stdout passed" eq "$out" chained-out
check "same stdin" cmp -s "$ROOT/stdin.copy" <(printf '%s' "$input")
check "capture happened" eq "$(cj .five_hour.used_percentage)" 44
rm -f "$ROOT/stdin.copy"
end_case "chain"

new_env
mkdir -p "$(dirname "$CHAIN")"
echo "/some/path/reliquat-statusline --foo" >"$CHAIN"
out=$(inp - - - - | run)
check "default line" grep -q '25% context' <<<"$out"
end_case "chain loop guard"

new_env
for i in $(seq 1 20); do
  inp "$i" "$R" - - | run >/dev/null &
done
wait
check "valid json" jq -e . "$CACHE" >/dev/null
v=$(cj .five_hour.used_percentage)
check "value in range" test "$v" -ge 1 -a "$v" -le 20
check "no leftovers" eq "$(find "$(dirname "$CACHE")" -type f | wc -l)" 1
end_case "concurrent writes"

new_env
echo '{"statusLine":{"type":"command","command":"my-old-line --x"}}' >"$SETTINGS"
before=$(cksum <"$SETTINGS")
out=$(run --setup)
check "exit 0" eq "$?" 0
check "chain created" eq "$(cat "$CHAIN" 2>/dev/null)" "my-old-line --x"
check "settings unchanged" eq "$(cksum <"$SETTINGS")" "$before"
check "mentions old" grep -q 'my-old-line --x' <<<"$out"
check "mentions new" grep -q 'reliquat-statusline' <<<"$out"
end_case "setup with existing command"

new_env
out=$(run --setup)
check "no chain (no settings)" test ! -e "$CHAIN"
check "block shown" grep -q '"statusLine": {"type": "command"' <<<"$out"
echo '{"theme":"dark"}' >"$SETTINGS"
out=$(run --setup)
check "no chain (no statusLine)" test ! -e "$CHAIN"
check "block shown 2" grep -q '"statusLine": {"type": "command"' <<<"$out"
end_case "setup without statusLine"

new_env
echo '{"statusLine":{"type":"command","command":"my-old-line"}}' >"$SETTINGS"
run --setup >/dev/null
run --setup >/dev/null
check "still same" eq "$(cat "$CHAIN")" "my-old-line"
printf 'other-cmd\n' >"$CHAIN"
out=$(run --setup)
check "not overwritten" eq "$(cat "$CHAIN")" "other-cmd"
check "warned" grep -q 'NOT overwritten' <<<"$out"
end_case "setup idempotent / no overwrite"

new_env
app="$HOME/flatpak/app/io.github.PierreSLV.Reliquat"
mkdir -p "$app/x86_64/master/0123abc/files/bin"
ln -s x86_64/master "$app/current"
ln -s 0123abc "$app/x86_64/master/active"
cp -- "$SCRIPT" "$app/x86_64/master/0123abc/files/bin/"
out=$(bash "$app/current/active/files/bin/reliquat-statusline" --setup)
check "stable path" grep -qF "\"$app/current/active/files/bin/reliquat-statusline\"" <<<"$out"
end_case "setup from a Flatpak"

new_env
run --help >/dev/null
check "help 0" eq "$?" 0
run --bogus >/dev/null 2>&1
check "unknown 2" eq "$?" 2
end_case "help and unknown argument"

echo "total: $((PASS + FAILED)), passed: $PASS, failed: $FAILED"
((FAILED == 0))
