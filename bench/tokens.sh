#!/bin/sh
# tokens.sh - the same question two ways: A_full = whole conversation + spec + source file,
# B_card = one taskcard (facts + card) built by this script. Models get no tool permissions
# (--approval-mode plan is read-only); the script makes every taskcard call itself.
# Prints: variant | input tok | output tok | total | cost | correct. PASS if B total < A total
# and both answers are correct. Cost is n/a: qwen's JSON reports tokens but no price.
set -eu

cd "$(dirname "$0")"
BENCH=$(pwd)
FIX="$BENCH/fixture"
OUT="$BENCH/out"
TASKCARD=${TASKCARD:-"$HOME/.local/bin/taskcard"}
JQ=${JQ:-/usr/bin/jq}
MODEL=${MODEL:-qwen3.8-flash}
mkdir -p "$OUT"

ts=$(date +%s)
run="bench-$ts"
question='Which env var enables the Open-Meteo provider in weather.py (name and value), and what is the default per-request timeout in seconds?'

cleanup() { rm -rf "$HOME/.agents/context/$run"; }
trap cleanup EXIT

for f in conversation.md weather-cli-spec.md weather.py card.md; do
  [ -f "$FIX/$f" ] || { echo "missing fixture: $FIX/$f" >&2; exit 1; }
done

# QUOTA RULE: on 429/quota errors stop, leave a progress file, let the coordinator move on.
quota_exit() { # $1 = verbatim error line, $2 = tag
  {
    printf '# Handoff progress: taskcard bench (tokens.sh)\n\n'
    printf 'Task: bench/tokens.sh token-saving measurement.\n'
    printf 'Done: fixtures in bench/fixture/, scripts written; run %s stopped at model call %s.\n' "$run" "$2"
    printf 'Remaining: rerun bench/tokens.sh when quota resets.\n'
    printf 'Half-edited files: none (only bench/out/%s* written).\n' "$2"
    printf 'Error: %s\n' "$1"
  } > "$BENCH/.handoff-progress.md"
  echo "quota/rate-limit error, progress written to bench/.handoff-progress.md" >&2
  exit 2
}

call_qwen() { # $1 = prompt, $2 = tag
  rc=0
  qwen -p "$1" -o json -m "$MODEL" --approval-mode plan > "$OUT/$2.json" 2> "$OUT/$2.err" || rc=$?
  if grep -Eqi '429|RESOURCE_EXHAUSTED|quota|rate limit|insufficient_quota' "$OUT/$2.err"; then
    quota_exit "$(grep -Ei '429|RESOURCE_EXHAUSTED|quota|rate limit|insufficient_quota' "$OUT/$2.err" | head -1)" "$2"
  fi
  if [ "$rc" -ne 0 ]; then
    cat "$OUT/$2.err" >&2
    echo "model call $2 failed (exit $rc)" >&2
    exit 1
  fi
  if "$JQ" -e '[.[] | select(.type=="result")] | last | .is_error' "$OUT/$2.json" 2>/dev/null | grep -q true; then
    msg=$("$JQ" -r '[.[] | select(.type=="result")] | last | .result' "$OUT/$2.json")
    case $msg in
      *429*|*RESOURCE_EXHAUSTED*|*quota*|*"rate limit"*|*insufficient_quota*) quota_exit "$msg" "$2" ;;
    esac
    echo "model call $2 returned an error: $msg" >&2
    exit 1
  fi
  "$JQ" -e '[.[] | select(.type=="result")] | last | .result' "$OUT/$2.json" > /dev/null || {
    echo "no result event in $OUT/$2.json" >&2; exit 1; }
}

result_of() { "$JQ" -r '[.[] | select(.type=="result")] | last | .result' "$1"; }
usage_of() { "$JQ" -r '[.[] | select(.type=="result")] | last | .usage.'"$2" "$1"; }

is_correct() { # needs WEATHER_PROVIDER, the value openmeteo, and the number 30
  printf '%s\n' "$1" | grep -qi 'weather_provider' || return 1
  printf '%s\n' "$1" | grep -qi 'openmeteo' || return 1
  printf '%s\n' "$1" | grep -Eq '(^|[^0-9])30([^0-9]|$)' || return 1
}

# A: the whole context dump
A="$(cat "$FIX/conversation.md" "$FIX/weather-cli-spec.md" "$FIX/weather.py")

$question
Answer in one line."

# B: one card, created and linted by this script
"$TASKCARD" new "$run" q --from "$FIX/card.md" > /dev/null
"$TASKCARD" lint "$run" q
B=$("$TASKCARD" show "$run" q)
B="$B
Answer in one line."

call_qwen "$A" a
call_qwen "$B" b

a_in=$(usage_of "$OUT/a.json" input_tokens);  a_out=$(usage_of "$OUT/a.json" output_tokens)
a_tot=$(usage_of "$OUT/a.json" total_tokens)
b_in=$(usage_of "$OUT/b.json" input_tokens);  b_out=$(usage_of "$OUT/b.json" output_tokens)
b_tot=$(usage_of "$OUT/b.json" total_tokens)
a_ans=$(result_of "$OUT/a.json"); b_ans=$(result_of "$OUT/b.json")
a_ok=no; b_ok=no
is_correct "$a_ans" && a_ok=yes
is_correct "$b_ans" && b_ok=yes

echo "run: $run  model: $MODEL"
printf 'A_full prompt: %s bytes / %s lines; B_card prompt: %s bytes / %s lines\n' \
  "$(printf '%s' "$A" | wc -c | tr -d ' ')" "$(printf '%s\n' "$A" | wc -l | tr -d ' ')" \
  "$(printf '%s' "$B" | wc -c | tr -d ' ')" "$(printf '%s\n' "$B" | wc -l | tr -d ' ')"
echo "variant | input tok | output tok | total | cost | correct"
printf 'A_full | %s | %s | %s | n/a | %s\n' "$a_in" "$a_out" "$a_tot" "$a_ok"
printf 'B_card | %s | %s | %s | n/a | %s\n' "$b_in" "$b_out" "$b_tot" "$b_ok"
echo "A answer: $a_ans"
echo "B answer: $b_ans"
if [ "$b_tot" -lt "$a_tot" ] && [ "$a_ok" = yes ] && [ "$b_ok" = yes ]; then
  echo "PASS: B_card used $((a_tot - b_tot)) fewer tokens ($((100 - b_tot * 100 / a_tot))% less) and both answers are correct."
else
  echo "FAIL: need B total < A total and both correct (A=$a_tot ok=$a_ok, B=$b_tot ok=$b_ok)."
  exit 1
fi
