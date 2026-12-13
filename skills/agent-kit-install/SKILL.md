---
name: agent-kit-install
description: Install or refresh a machine's agent environment from an agents.toml manifest with the agent-kit binary (crate taskcard-kit) - CLIs, Claude plugins/marketplaces, and config export. Use when the user says "install agent-kit", "set up this machine for agents", or asks to restore their agent setup from a manifest.
---

# agent-kit install

`agent-kit` (crate `taskcard-kit`) installs an agent setup from an `agents.toml` manifest: tools
with per-OS install commands, Claude marketplaces/plugins, and an `[export]` table (`paths`,
`never`, `workspace`). A neutral starting point is `examples/agents.toml` in
https://github.com/vhngdng/taskcard.

## Steps

1. Install the binary if missing: `cargo install taskcard-kit` (ships the `agent-kit` binary), or
   the prebuilt shell/PowerShell installers from https://github.com/vhngdng/taskcard/releases.
2. Use the user's own `agents.toml`. If they have none, copy `examples/agents.toml` from the
   taskcard repo and edit it with them. If a tool has no verified install command in the manifest,
   agent-kit prints "install manually" with the tool's homepage — relay that to the user instead
   of inventing an install command.
3. Run `agent-kit install --manifest <your agents.toml> --dry-run` first. Show the user the full
   action list (tools to install, marketplaces/plugins to add, config files to write, backups to
   make). Nothing is changed by the dry run.
4. Run `agent-kit install --manifest <your agents.toml>`. It is idempotent and backs up any
   existing differing file once to `<file>.bak-agent-kit` before replacing it.
5. Verify: run the dry run again; it should report everything already present and no pending
   changes. Report the summary to the user: installed, skipped, unchanged, and anything that needs
   manual action.

## Export (snapshot this machine)

`agent-kit export --manifest <your agents.toml>` copies only the home-relative paths listed in
`[export] paths` into the config directory, skipping anything matching `never` (e.g. `*token*`,
`*secret*`, `*.env`, `.credentials*`, `settings.local.json`). Review the diff before committing
it anywhere; never commit secrets.

## Secrets and logins (never automate these)

- NEVER ask for, print, or paste tokens/keys/passwords. No secret belongs in the manifest or in
  the config snapshot.
- Logins remain for the user on a new machine:
  - `gh auth login` (GitHub)
  - `claude` first run / `/login` (Anthropic account)
  - `qwen` first run / `/auth` (Qwen account)
  - `gemini` first run (Google OAuth)
  - `agy` sign-in (Google account, Antigravity)
- Secrets live in the OS keychain (e.g. macOS Keychain) or a secret manager and must be re-added
  by the user. Tell the user which entries their workflows need; never read the values aloud.