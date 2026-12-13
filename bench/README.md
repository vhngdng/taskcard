# bench — taskcard measurements

Two small, honest benchmarks for [taskcard](../skills/taskcard/SKILL.md): does one card really cut
prompt tokens, and does context survive a handoff between **different** agents? POSIX sh + jq,
cheap models only, at most 4 model calls per full run (cap: 6).

Design rule: the models get **no tool permissions**. The scripts make every `taskcard` call
themselves and pass text in the prompt; models only read and answer (`--approval-mode plan` /
`--permission-mode plan` are read-only restrictions, not auto-approve; no `--allowedTools`).

## tokens.sh — same question, two ways

Proves: a curated card carries the answer-relevant context at a fraction of the tokens of a full
conversation dump.

- Fixture (`fixture/`): neutral sample data — `weather-cli-spec.md` (a small made-up "weather-cli"
  spec), `weather.py` (a 120-line Python sample), `conversation.md` (2,003 lines simulating a full
  conversation handoff: the spec repeated with filler), and `card.md` (21 lines, the six taskcard
  sections).
- Question (answerable from `weather.py:18,21`): which env var enables the Open-Meteo provider,
  and the default per-request timeout? Real values: `WEATHER_PROVIDER=openmeteo`,
  `OPENMETEO_TIMEOUT_S=30` seconds.
- **A_full** prompt = conversation.md + spec + weather.py + question (~2,170 lines).
- **B_card**: the script runs `taskcard new bench-<ts> q --from fixture/card.md`, `taskcard lint`,
  then prompt = `taskcard show` output + "Answer in one line." (~25 lines).
- Both go through `qwen -p "$prompt" -o json -m qwen3.8-flash --approval-mode plan`. Tokens come
  from the last `type=="result"` event's `.usage`. Correct = answer mentions `WEATHER_PROVIDER`,
  `openmeteo`, and the number `30`. PASS if B total < A total and both correct.

Result (2026-12-13, run `bench-1797124455`) — **measured on the original fixture** (a different
sample project with the same shape: ~2,000-line conversation dump vs a 24-line card); rerun
`sh bench/tokens.sh` to reproduce on the neutral fixture shipped in this repo:

```
variant | input tok | output tok | total  | cost | correct
A_full  | 130073    | 552        | 130625 | n/a  | yes
B_card  | 13578     | 239        | 13817  | n/a  | yes
PASS: B_card used 116808 fewer tokens (90% less) and both answers are correct.
```

Cost is `n/a`: qwen's JSON reports token usage but no price field (checked on a tiny probe prompt).

## share.sh — context across different agents

Proves: a fact recorded by one agent's run is recoverable by a *different* agent in a *fresh
process* with no shared conversation — only through the taskcard store.

- `taskcard new share-<ts> q`; agent 1 = qwen3.8-flash invents a one-word lowercase codename;
  the script appends a random number (so it cannot be guessed) and stores it:
  `taskcard fact <run> "release codename: <word>-<n>"`.
- Agent 2 = claude-haiku-5-5, separate fresh process, `--setting-sources ""` so it loads none of
  its own CLAUDE.md/settings; prompt = `taskcard show <run> q` output + "What is the release
  codename? Reply with it exactly." PASS if the answer contains it.

Real result (2026-12-13):

```
agent 2 (claude-haiku-5-5) received: 541 bytes / 23 lines (taskcard show output + question)
agent 2 usage: input 20762 tok (incl. cache), output 137 tok, cost $0.00189833
agent 2 answer: driftwood-52496
PASS: agent 2 recovered 'driftwood-52496' from the shared facts file alone (no shared conversation).
```

Note: in claude 2.1.332 the `haiku` alias silently resolved to sonnet and blew the $0.05 budget
on context loading; the script uses the full name `claude-haiku-5-5` (probe cost $0.002).

## Run it

```sh
sh bench/tokens.sh   # 2 model calls
sh bench/share.sh    # 2 model calls
```

Needs: `taskcard` (`~/.local/bin/taskcard` or `$TASKCARD`; e.g. `cargo install taskcard`), `qwen`
and `claude` CLIs logged in, `/usr/bin/jq`. Scripts cd to their own directory, write raw model
JSON to `bench/out/` for audit, and delete their own `~/.agents/context/<run>` on exit (trap).
On 429/quota errors they stop and write `bench/.handoff-progress.md`.

## Honest limits

- Savings depend on how big the alternative context is. A_full here is a deliberately bloated
  ~2,000-line handoff; against an already-lean prompt the card's advantage shrinks. Both totals
  include the CLI's fixed system-prompt overhead (~11–13k tokens for qwen, ~19k for claude),
  which dilutes the percentage at small prompt sizes.
- The card was hand-curated with the relevant lines (that is the coordinator's job); this bench
  does not measure the cost of writing a good card, nor lint failures on bad ones.
- This does **not** test agents calling taskcard themselves via tools — the script makes every
  taskcard call; models only read prompt text.
- Correctness is a keyword/number check (`WEATHER_PROVIDER`, `openmeteo`, `30`), not semantic
  grading.
- Single run, one question, cheap models only; token counts vary a little between runs. The
  published numbers were measured on the original fixture; the neutral fixture has the same
  shape, so results should be similar — rerun to confirm.