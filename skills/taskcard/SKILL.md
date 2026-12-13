---
name: taskcard
description: Lean shared context for multi-agent work. Use when coordinating workers (write and lint one short task card per task, pass only the card in worker prompts) or when working as a worker (read only your card plus facts.md, never the whole conversation). Triggers: taskcard, task card, worker context, shared facts, lean prompt, card lint.
---

# taskcard

One short card per task instead of the whole conversation: shorter prompts, fewer credits, no
context drift. Cards live in `$TASKCARD_HOME` or `~/.agents/context/<run>/<task>.md`; each run has
an append-only `facts.md` shared by all its workers. Same flow for Claude, Qwen, Gemini and agy
(they all read `~/.agents/skills` or get this skill via sync/plugin install).

## When you coordinate

1. One card per task: `taskcard new <run> <task>` (template) or `taskcard new <run> <task> --from <file|->`
   (your own body). Keep it under 120 lines.
2. Fill the six sections:
   - **Goal**: one outcome, one or two sentences.
   - **Files**: `path:start-end - why`, one line per file the worker may touch.
   - **Context**: paste `graphify query` output, trimmed to what matters. No conversation dumps.
   - **Decisions**: choices already made; the worker must not re-litigate them.
   - **Constraints**: scope limits, no-go files, gates to run.
   - **Done when**: binary checks with evidence (command output, a file, a PR).
3. `taskcard lint <run> <task>` must pass before dispatch: line cap, required sections, secret scan.
4. The worker prompt carries only this line (plus the task's own framing if needed):
   `Read your card: taskcard show <run> <task>` — or the file path from `taskcard path <run> <task>`.
   Do not paste the plan, the conversation, or other cards into the prompt.
5. Record decisions as they happen: `taskcard fact <run> "<one line, max 300 chars>"`.
   Every worker in the run sees facts on their next `show`.

## When you work as a worker

1. Read only your card and the run's facts: `taskcard show <run> <task>`. Do not ask for or load
   the whole conversation, the plan, or other cards.
2. **Files** and **Constraints** are your scope; **Decisions** are settled.
3. Discoveries others need (a bug, a moved file, a decision the code forced): record them
   immediately with `taskcard fact <run> "<text>"`, not at the end of the task.
4. **Done when** defines done; collect the evidence it asks for before reporting.

## Commands

```sh
taskcard new <run> <task> [--from <file|->]  # create card + facts.md if missing; prints the path
taskcard show <run> <task>                   # facts.md then the card (what a worker reads)
taskcard lint <run> <task> | <file>          # exit 1 on >120 lines, missing sections, secrets
taskcard fact <run> "<text>"                 # append "- <UTC date> <text>" (one line, <=300 chars)
taskcard path <run> <task>                   # print the card path for worker prompts
taskcard list [<run>]                        # list runs, or the cards in a run
```

Run and task names: `[a-z0-9-]{1,64}` only (no path traversal). Root: `$TASKCARD_HOME`, else
`~/.agents/context`.

## Setup

`taskcard` is a small Rust CLI (std + anyhow). Install with `cargo install taskcard`, the prebuilt
installers from https://github.com/vhngdng/taskcard/releases, or
`cargo install --git https://github.com/vhngdng/taskcard taskcard`. Never put secrets in a card or
a fact — lint rejects the common patterns, but it is a safety net, not a guarantee.
