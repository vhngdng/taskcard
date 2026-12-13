# taskcard

This extension provides the **taskcard** skill for lean multi-agent context: one short task card
per worker instead of the whole conversation, plus an append-only shared facts file per run.

When coordinating workers, or when working as a worker yourself, follow the taskcard skill in
`skills/taskcard/SKILL.md`:

- Coordinator: `taskcard new <run> <task>`, fill the six sections (Goal, Files, Context,
  Decisions, Constraints, Done when), `taskcard lint` must pass, then dispatch with only this
  line in the worker prompt: `Read your card: taskcard show <run> <task>`.
- Worker: read only your card and the run's facts (`taskcard show <run> <task>`); record
  discoveries others need with `taskcard fact <run> "<one line>"`.
- Never paste the whole conversation, the plan, or other cards into worker prompts. Never put
  secrets in cards or facts.

Install the CLI with `cargo install taskcard` or the prebuilt installers from
https://github.com/vhngdng/taskcard/releases.