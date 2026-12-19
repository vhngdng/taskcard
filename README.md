# taskcard

Lean shared context for multi-agent coding teams (Claude Code, Codex, Qwen Code, Gemini CLI,
Antigravity/agy, Cursor, and 70+ other agents).

Instead of pasting the whole conversation into every worker prompt, the coordinator writes one
short **task card** per task, and all workers in a run share an append-only **facts** file.
Each worker reads only its card plus the facts — so prompts stay small and context stops drifting.

## Measured results

Two cheap-model benchmarks live in [`bench/`](bench/README.md) (POSIX sh + jq, no tool permissions
for the models):

- **90% fewer tokens, same correct answer.** The same question asked two ways: a full ~2,000-line
  conversation handoff used **130,625 tokens**; one linted task card used **13,817 tokens**
  (116,808 fewer). Both answers were correct.
- **Cross-agent fact recovery.** A fact stored by one agent (Qwen) was recovered by a *different*
  agent (Claude) in a fresh process with no shared conversation — from `taskcard show` output
  alone (541 bytes).

Limits, honestly: savings depend on how bloated the alternative context is (against an already-lean
prompt the advantage shrinks); the card was hand-curated; single run, one question, cheap models,
keyword-checked answers; totals include each CLI's fixed system-prompt overhead. Details, raw
numbers, and how to reproduce: [bench/README.md](bench/README.md).

## How it works

- Cards live in `$TASKCARD_HOME`, else `<vault>/taskcard` (vault = `$TASKCARD_VAULT` or `~/Workspace/Obsidian/AgentMemory`, a real directory, never a symlink), else `~/.agents/context/<run>/<task>.md`. `taskcard where` prints the root; `taskcard migrate --to-vault [--dry-run]` copies old cards into the vault (never deletes, never overwrites newer files, skips symlinks and files with secret-like lines); each run has a shared
  `facts.md` that every worker reads and extends.
- A card has six sections — **Goal, Files, Context, Decisions, Constraints, Done when** — and at
  most 120 lines.
- `taskcard lint` enforces the line cap and required sections, and rejects secret-like lines.
- Run and task names match `[a-z0-9-]{1,64}` (no path traversal).

## Install

### Every agent at a glance

| Agent | Install | Auto-use |
|---|---|---|
| Claude Code | `claude plugin marketplace add vhngdng/taskcard` then `claude plugin install taskcard@taskcard` | Skill loads by description; `taskcard init --global` adds an always-on rule to `~/.claude/CLAUDE.md` |
| Codex | `codex plugin marketplace add vhngdng/taskcard`, then install `taskcard` from the plugin list | Skill by description; `init --global` writes `~/.codex/AGENTS.md`, `init` writes `AGENTS.md` |
| Gemini CLI | `gemini extensions install https://github.com/vhngdng/taskcard` | Extension context (`GEMINI.md`); `init` for an always-on rule |
| Qwen Code | `qwen extensions install https://github.com/vhngdng/taskcard` | Extension context (`QWEN.md`) and skill; `init --global` writes `~/.qwen/QWEN.md` |
| Antigravity (agy) | `agy plugin install https://github.com/vhngdng/taskcard.git` | Skill by description |
| Kiro | IDE: Powers, "Import power from a repository URL", paste the repo URL. Or `npx skills add vhngdng/taskcard -a kiro-cli` | Power activates on keywords; `init --agents kiro` writes `.kiro/steering/taskcard.md` (`inclusion: always`) |
| Cursor | `npx skills add vhngdng/taskcard -a cursor` | `init --agents cursor` writes `.cursor/rules/taskcard.mdc` (`alwaysApply: true`) |
| Windsurf | `npx skills add vhngdng/taskcard -a windsurf` | `init --agents windsurf` writes `.windsurf/rules/taskcard.md` (`trigger: always_on`) |
| GitHub Copilot | `npx skills add vhngdng/taskcard -a github-copilot` | `init --agents copilot` adds the rule to `.github/copilot-instructions.md` |
| OpenCode | `npx skills add vhngdng/taskcard -a opencode` | `init` writes `AGENTS.md`; `init --global --agents opencode` writes `~/.config/opencode/AGENTS.md` |
| 70+ others | `npx skills add vhngdng/taskcard` | Skill by description; `init` for an AGENTS.md rule |

The CLI itself (`taskcard`) must be on `PATH` for every row: see the binary installers below.
Cursor, Windsurf and Copilot have no global rules file, so `init --global` skips them.

### Skills (Codex, Claude Code, Cursor, 70+ agents)

```sh
npx skills add vhngdng/taskcard
```

### Claude Code plugin

```sh
claude plugin marketplace add vhngdng/taskcard
claude plugin install taskcard@taskcard
```

### Gemini CLI extension

```sh
gemini extensions install https://github.com/vhngdng/taskcard
```

### Codex plugin

```sh
codex plugin marketplace add vhngdng/taskcard
```

The repo root `plugin.json` is an [Agent Plugins](https://agent-plugins.org) manifest; Codex reads it
(or `.claude-plugin/marketplace.json`) and loads `skills/`. Kiro Powers read the same manifest.

### Qwen Code extension

```sh
qwen extensions install https://github.com/vhngdng/taskcard
```

### Antigravity (agy) plugin

```sh
agy plugin install https://github.com/vhngdng/taskcard.git
```

### Prebuilt binaries (no Rust toolchain needed)

macOS / Linux:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/vhngdng/taskcard/releases/latest/download/taskcard-installer.sh | sh
```

Windows (PowerShell):

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://github.com/vhngdng/taskcard/releases/latest/download/taskcard-installer.ps1 | iex"
```

### npm

```sh
npx taskcard --help
```

### crates.io

```sh
cargo install taskcard taskcard-kit
```

(`taskcard-kit` ships the `agent-kit` binary; the crates.io name `agent-kit` is taken.)

### From git

```sh
cargo install --git https://github.com/vhngdng/taskcard taskcard
```

### Shell completions

```sh
taskcard completions zsh > "${fpath[1]}/_taskcard"                      # zsh
taskcard completions bash > ~/.local/share/bash-completion/completions/taskcard   # bash
taskcard completions fish > ~/.config/fish/completions/taskcard.fish    # fish
```

## Make your agents use it automatically

After installing, run once:

```sh
taskcard init --global   # adds a short rule to ~/.claude/CLAUDE.md, ~/.codex/AGENTS.md, ~/.gemini/GEMINI.md, ~/.qwen/QWEN.md (only for CLIs you have)
taskcard init            # same rule in this project's AGENTS.md / CLAUDE.md / GEMINI.md / QWEN.md
taskcard init --agents cursor,windsurf,copilot,kiro   # create those tools' rule files (or `all`)
```

Without `--agents`, `init` also writes `.cursor/rules/taskcard.mdc`, `.windsurf/rules/taskcard.md` and
`.kiro/steering/taskcard.md` when `.cursor/`, `.windsurf/` or `.kiro/` already exists, and appends to
`.github/copilot-instructions.md` when it (or `.github/instructions/`) exists. `--global` also covers
`~/.kiro/steering/taskcard.md` and `~/.config/opencode/AGENTS.md` when those tools are present. Files that
are wholly ours (Cursor, Windsurf, Kiro) are rewritten in full; shared files (AGENTS.md, CLAUDE.md,
copilot-instructions.md, ...) only get the marked block.

The rule tells each agent to write a card and to pass only `Read your card: taskcard show <run> <task>`
whenever it hands work to another agent or subagent. The rule sits between `<!-- taskcard:begin -->` and
`<!-- taskcard:end -->` markers. Running `init` again updates it in place and never duplicates it, and
`--dry-run` shows the change first.

## Usage

```sh
taskcard init [--global] [--dry-run] [--agents a,b|all]  # add the "use task cards" rule to agent instruction files
taskcard new <run> <task> [--from <file|->]  # create card + facts.md if missing; prints the path
taskcard show <run> <task>                   # facts.md then the card (what a worker reads)
taskcard lint <run> <task> | <file>          # exit 1 on >120 lines, missing sections, secrets
taskcard fact <run> "<text>"                 # append "- <UTC date> <text>" (one line, <=300 chars)
taskcard path <run> <task>                   # print the card path for worker prompts
taskcard list [<run>]                        # list runs, or the cards in a run
```

Card format (six required sections, max 120 lines):

```markdown
# <run>/<task>

## Goal
One outcome, in one or two sentences.

## Files
path:start-end - why (one line per file the worker may touch)

## Context
Only the facts that matter for this task. No conversation dumps.

## Decisions
Choices already made; the worker must not re-litigate them.

## Constraints
Scope limits, no-go files, gates to run.

## Done when
Binary checks with evidence: command output, a file, or a PR.
```

Coordinator flow: `taskcard new` → fill the six sections → `taskcard lint` must pass → dispatch.
The worker prompt carries only this line (plus the task's own framing if needed):

```text
Read your card: taskcard show <run> <task>
```

Do not paste the plan, the conversation, or other cards into the prompt. Record decisions as they
happen with `taskcard fact <run> "<one line>"`; every worker sees them on their next `show`.

## agent-kit: requirements.txt for your agent setup

`taskcard-kit` ships a second binary, `agent-kit`: describe your agent CLIs, Claude
marketplaces/plugins, and export paths once in an `agents.toml` manifest, then install or refresh
any machine from it. See [`examples/agents.toml`](examples/agents.toml) for a full example.

```sh
agent-kit install --manifest agents.toml --dry-run  # preview every action; changes nothing
agent-kit install --manifest agents.toml            # apply; idempotent, backs up differing files
agent-kit export --manifest agents.toml             # snapshot the [export] paths into config/
agent-kit export --no-scan --manifest agents.toml   # same, without the gitleaks scan (default: fails if gitleaks is missing)
```

`agent-kit install` runs the commands in your agents.toml. Only use a manifest you trust, and read `--dry-run` output first.

Defaults: `--manifest ./agents.toml`, `--config ./config`. Existing files that differ are backed
up once to `<file>.bak-agent-kit` before being replaced.

The `[export]` table controls what `export` copies:

- `paths` — home-relative files/dirs to snapshot, e.g. `.claude/agents`, `.claude/skills`,
  `.codex/AGENTS.md`, `.gemini/GEMINI.md`, `.qwen/QWEN.md`.
- `never` — glob patterns that are **never** exported, e.g. `*token*`, `*secret*`, `*.env`,
  `.credentials*`, `settings.local.json`.
- `workspace` — optional project directory to include (`""` = none).

Only the listed paths are exported, and anything matching a `never` pattern is skipped. Tokens,
keys, and credentials are never exported: keep them in your OS keychain or a secret manager, not
in config files.

## Security notes

- Cards are linted for secrets: `taskcard lint` rejects common token/key patterns (GitHub, Slack,
  OpenAI-style, AWS, private key blocks, password assignments). It is a safety net, not a guarantee.
- **Never put tokens, keys, or passwords in cards or facts.** Reference a keychain entry or an
  environment variable name instead.
- `agent-kit export` never copies files matching the `never` patterns.

## Contributing

Issues and PRs welcome. Before submitting, run the gate:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Keep examples and fixtures neutral: no personal names, paths, or credentials.

## License

Dual-licensed under either of:

- MIT license ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.

## Skill cards

`taskcard skill import <dir>...` turns each `<dir>/<name>/SKILL.md` into a plain-text card in `<vault>/skills` (else `~/.agents/skills-cards`) and rebuilds `INDEX.md` (one line per skill, max 100 chars). `taskcard skill list` prints the index; `taskcard skill show <name>` prints one card (unknown name: exit 1 with the closest 3). Any agent can use them the same way, because it is plain CLI output. Symlinks, bad names and secret-like files are skipped; bodies are cut at 400 lines. `taskcard init` adds the two skill lines to each agent's rule block.
