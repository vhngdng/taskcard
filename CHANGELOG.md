# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - Unreleased

Initial release.

- `taskcard skill import|list|show`: skill cards as plain CLI output for every agent; `init` block gains the skill lines.
- `migrate` writes the native marker even when `~/.agents/context` is missing; `write_atomic` removes its temp file when the write fails.

### Added

- Native Obsidian vault store (`<vault>/taskcard`), `taskcard where`, and `taskcard migrate --to-vault [--dry-run]`.
- `taskcard cheatsheet` (also shown by `help` and `-h`), `taskcard completions <zsh|bash|fish>`,
  and a `/taskcard` Claude Code slash command (`commands/taskcard.md`).
- `taskcard init` refuses targets whose symlinks resolve outside the project (or `$HOME` with
  `--global`), skips them, exits non-zero, and writes via temp file + rename.
- Agent support: `plugin.json` is now an Agent Plugins 1.0 manifest (Codex and Kiro Powers), plus
  `qwen-extension.json` and `QWEN.md` for Qwen Code. README lists install and auto-use for every agent.
- `taskcard init` writes `.cursor/rules/taskcard.mdc`, `.windsurf/rules/taskcard.md`,
  `.kiro/steering/taskcard.md` and `.github/copilot-instructions.md`; `--global` adds
  `~/.kiro/steering/taskcard.md` and `~/.config/opencode/AGENTS.md`; new `--agents a,b|all` flag.
- `taskcard` CLI: `new`, `show`, `lint`, `fact`, `path`, `list`. Cards have six required sections
  (Goal, Files, Context, Decisions, Constraints, Done when), a 120-line cap, and a secret-pattern
  lint. Each run has an append-only shared `facts.md`. Store: `$TASKCARD_HOME` or
  `~/.agents/context/<run>/<task>.md`; names match `[a-z0-9-]{1,64}`.
- `agent-kit` CLI (crate `taskcard-kit`): `install` and `export` driven by an `agents.toml`
  manifest (tools with per-OS install commands, Claude marketplaces/plugins, and an `[export]`
  table with `paths`, `never`, `workspace`). `--dry-run` previews; differing files are backed up
  to `<file>.bak-agent-kit`.
- Skills: `skills/taskcard` and `skills/agent-kit-install`, installable with
  `npx skills add vhngdng/taskcard`.
- Claude Code plugin and marketplace manifests (`.claude-plugin/`).
- Gemini CLI extension (`gemini-extension.json` + `GEMINI.md`).
- Antigravity (agy) plugin manifest (`plugin.json`).
- Example manifest: `examples/agents.toml`.
- Benchmarks: `bench/tokens.sh` (card vs full-context token usage) and `bench/share.sh`
  (cross-agent fact recovery), with neutral sample fixtures in `bench/fixture/`.
- Release installers via cargo-dist (shell + PowerShell) and an npm installer package (`taskcard`).
- Dual license: MIT OR Apache-2.0.