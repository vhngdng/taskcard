#!/bin/sh
# share.sh - context shared across DIFFERENT agents through the taskcard store.
# Agent 1 (qwen3.8-flash) invents a release codename; this script stores it with `taskcard fact`.
# Agent 2 (claude-haiku-5-5, a separate fresh process with no shared conversation) receives only
# the output of `taskcard show` plus the question. PASS if agent 2 answers the codename.
# Models get no tool permissions (plan mode = read-only); the script makes every taskcard call.
set -eu

cd "$(dirname "$0")"
BENCH=$(pwd)
OUT="$BENCH/out"
TASKCARD=${TASKCARD:-"$HOME/.local/bin/taskcard"}
JQ=${JQ:-/usr/bin/jq}
mkdir -p "$OUT"

run="share-$(date +%s)"
cleanup() { rm -rf "$HOME/.agents/context/$run"; }
trap cleanup EXIT

quota_exit() { # $1 = verbatim error line, $2 = agent tag
  {
    printf '# Handoff progress: taskcard bench (share.sh)\n\n'
    printf 'Task: bench/share.sh cross-agent context sharing.\n'
    printf 'Done: fixtures and scripts written; run %s stopped at agent %s.\n' "$run" "$2"
    printf 'Remaining: rerun bench/share.sh when quota resets.\n'
    printf 'Half-edited files: none (only bench/out/share-* written).\n'
    printf 'Error: %s\n' "$1"
  } > "$BENCH/.handoff-progress.md"
  echo "quota/rate-limit error, progress written to bench/.handoff-progress.md" >&2
  exit 2
}

scan_err() { # $1 = stderr file, $2 = tag
  if grep -Eqi '429|RESOURCE_EXHAUSTED|quota|rate limit|insufficient_quota' "$1"; then
    quota_exit "$(grep -Ei '429|RESOURCE_EXHAUSTED|quota|rate limit|insufficient_quota' "$1" | head -1)" "$2"
  fi
}

"$TASKCARD" new "$run" q > /dev/null

# Agent 1: Qwen flash invents the codename.
rc=0
qwen -p "Invent a one-word release codename (lowercase letters). Reply with the word only." \
  -o json -m qwen3.8-flash --approval-mode plan > "$OUT/share-a1.json" 2> "$OUT/share-a1.err" || rc=$?
scan_err "$OUT/share-a1.err" a1
[ "$rc" -eq 0 ] || { cat "$OUT/share-a1.err" >&2; echo "agent 1 call failed (exit $rc)" >&2; exit 1; }
word=$("$JQ" -r '[.[] | select(.type=="result")] | last | .result' "$OUT/share-a1.json" \
  | tr -d '[:space:]' | tr '[:upper:]' '[:lower:]' | tr -d '"`.,!?')
case $word in
  ''|*[!a-z]*) echo "FAIL: agent 1 did not return a single lowercase word: '$word'" >&2; exit 1 ;;
esac
# A random number makes the answer impossible to guess: agent 2 can only know it from facts.md.
word="$word-$(od -An -N2 -tu2 /dev/urandom | tr -d " ")"
"$TASKCARD" fact "$run" "release codename: $word"

# Agent 2: Claude haiku, fresh process, sees only what `taskcard show` prints.
prompt2=$("$TASKCARD" show "$run" q)
prompt2="$prompt2
What is the release codename? Reply with it exactly."
bytes=$(printf '%s' "$prompt2" | wc -c | tr -d ' ')
lines=$(printf '%s\n' "$prompt2" | wc -l | tr -d ' ')

rc=0
claude -p "$prompt2" --output-format json --model claude-haiku-5-5 --max-budget-usd 0.05 \
  --permission-mode plan --setting-sources "" > "$OUT/share-a2.json" 2> "$OUT/share-a2.err" || rc=$?
scan_err "$OUT/share-a2.err" a2
[ "$rc" -eq 0 ] || { cat "$OUT/share-a2.err" >&2; echo "agent 2 call failed (exit $rc)" >&2; exit 1; }
if [ "$("$JQ" -r '.is_error' "$OUT/share-a2.json")" = true ]; then
  msg=$("$JQ" -r '.result // (.errors | join("; "))' "$OUT/share-a2.json")
  case $msg in
    *429*|*RESOURCE_EXHAUSTED*|*quota*|*"rate limit"*|*insufficient_quota*) quota_exit "$msg" a2 ;;
  esac
  echo "agent 2 returned an error: $msg" >&2
  exit 1
fi
ans=$("$JQ" -r '.result' "$OUT/share-a2.json")
cost=$("$JQ" -r '.total_cost_usd' "$OUT/share-a2.json")
a2_in=$("$JQ" -r '.usage | .input_tokens + .cache_creation_input_tokens + .cache_read_input_tokens' "$OUT/share-a2.json")
a2_out=$("$JQ" -r '.usage.output_tokens' "$OUT/share-a2.json")

echo "run: $run"
echo "agent 1 (qwen3.8-flash) codename: $word"
echo "agent 2 (claude-haiku-5-5) received: $bytes bytes / $lines lines (taskcard show output + question)"
echo "agent 2 usage: input $a2_in tok (incl. cache), output $a2_out tok, cost \$$cost"
echo "agent 2 answer: $ans"
if printf '%s\n' "$ans" | grep -qiw -- "$word"; then
  echo "PASS: agent 2 recovered '$word' from the shared facts file alone (no shared conversation)."
else
  echo "FAIL: agent 2 answer does not contain the codename '$word'."
  exit 1
fi
