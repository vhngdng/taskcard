//! Cheatsheet text and hand-written shell completion scripts.

use anyhow::{Result, bail};

use crate::init::AGENTS;

/// Compact reference printed by `taskcard cheatsheet`, `help` and `-h`.
pub const CHEATSHEET: &str = "\
taskcard cheatsheet
  taskcard new demo t1 --from body.md   create a card (prints its path)
  taskcard show demo t1                 facts.md then the card
  taskcard lint demo t1                 check length, sections, secrets
  taskcard fact demo \"chose X over Y\"   append a dated line to facts.md
  taskcard path demo t1                 print the card path
  taskcard list demo                    runs, or the cards in a run
  taskcard where                        print the card root directory
  taskcard migrate --to-vault           copy old cards into the Obsidian vault (--dry-run)
  taskcard skill list                   skill index; `skill show <name>`, `skill import <dir>...`
  taskcard init                         add the usage block to agent rule files
  taskcard completions zsh              print a completion script (zsh|bash|fish)
Card sections (max 120 lines):
  ## Goal  ## Files  ## Context  ## Decisions  ## Constraints  ## Done when
Worker prompt line:
  Read your card: taskcard show <run> <task>
init variants:
  --global          user-level files (~/.claude/CLAUDE.md, ~/.codex/AGENTS.md, ...)
  --agents a,b|all  only these agents (see taskcard help)
  --dry-run         print what would be written, change nothing
Cards: $TASKCARD_HOME, else <vault>/taskcard, else ~/.agents/context/<run>/<task>.md.
";

const COMMANDS: &str =
    "new show lint fact path list where migrate skill init cheatsheet completions help";

/// Script for `shell` (`zsh`, `bash` or `fish`).
pub fn script(shell: &str) -> Result<String> {
    let agents = AGENTS.join(" ");
    Ok(match shell {
        "zsh" => ZSH.replace("@CMDS@", COMMANDS).replace("@AGENTS@", &agents),
        "bash" => BASH
            .replace("@CMDS@", COMMANDS)
            .replace("@AGENTS@", &agents),
        "fish" => FISH
            .replace("@CMDS@", COMMANDS)
            .replace("@AGENTS@", &agents),
        _ => bail!("usage: taskcard completions <zsh|bash|fish>"),
    })
}

// Names come from `taskcard list`, which only emits [a-z0-9-] names, so word splitting is safe.
const ZSH: &str = r#"#compdef taskcard
_taskcard() {
  local -a items
  if (( CURRENT == 2 )); then
    items=(@CMDS@)
    compadd -a items
    return
  fi
  case $words[2] in
    show|lint|path|fact|list)
      if (( CURRENT == 3 )); then
        items=(${(f)"$(taskcard list 2>/dev/null)"})
        compadd -a items
      elif (( CURRENT == 4 )) && [[ $words[2] == (show|lint|path) ]]; then
        items=(${(f)"$(taskcard list ${words[3]} 2>/dev/null)"})
        compadd -a items
      fi ;;
    new)
      if [[ $words[CURRENT-1] == --from ]]; then
        _files
      elif (( CURRENT == 3 )); then
        items=(${(f)"$(taskcard list 2>/dev/null)"})
        compadd -a items
      elif (( CURRENT >= 5 )); then
        compadd -- --from
      fi ;;
    init)
      if [[ $words[CURRENT-1] == --agents ]]; then
        items=(@AGENTS@ all)
        compadd -a items
      else
        compadd -- --global --dry-run --agents
      fi ;;
    completions) items=(zsh bash fish); compadd -a items ;;
  esac
}
if [[ ${funcstack[1]} == _taskcard ]]; then
  _taskcard "$@"
else
  compdef _taskcard taskcard
fi
"#;

const BASH: &str = r#"# Names from `taskcard list`, prefix-matched literally: never passed through compgen -W, which re-expands $(...).
_taskcard_names() {
  local cur="$1" name
  COMPREPLY=()
  while IFS= read -r name; do
    case "$name" in "$cur"*) COMPREPLY+=("$name") ;; esac
  done < <(if [ -n "$2" ]; then taskcard list "$2" 2>/dev/null; else taskcard list 2>/dev/null; fi)
}
_taskcard() {
  local cur prev cmd
  cur=${COMP_WORDS[COMP_CWORD]}
  prev=${COMP_WORDS[COMP_CWORD-1]}
  cmd=${COMP_WORDS[1]}
  if [ "$COMP_CWORD" -eq 1 ]; then
    COMPREPLY=($(compgen -W "@CMDS@" -- "$cur"))
    return
  fi
  case "$prev" in
    --from) COMPREPLY=($(compgen -f -- "$cur")); return ;;
    --agents) COMPREPLY=($(compgen -W "@AGENTS@ all" -- "$cur")); return ;;
  esac
  case "$cmd" in
    show|lint|path|fact|list)
      if [ "$COMP_CWORD" -eq 2 ]; then
        _taskcard_names "$cur"
      elif [ "$COMP_CWORD" -eq 3 ] && [ "$cmd" != fact ] && [ "$cmd" != list ]; then
        _taskcard_names "$cur" "${COMP_WORDS[2]}"
      fi ;;
    new)
      if [ "$COMP_CWORD" -eq 2 ]; then
        _taskcard_names "$cur"
      elif [ "$COMP_CWORD" -ge 4 ]; then
        COMPREPLY=($(compgen -W "--from" -- "$cur"))
      fi ;;
    init) COMPREPLY=($(compgen -W "--global --dry-run --agents" -- "$cur")) ;;
    completions) COMPREPLY=($(compgen -W "zsh bash fish" -- "$cur")) ;;
  esac
}
complete -F _taskcard taskcard
"#;

const FISH: &str = r#"complete -c taskcard -f
complete -c taskcard -n __fish_use_subcommand -a "@CMDS@"
complete -c taskcard -n '__fish_seen_subcommand_from show lint path fact list new; and test (count (commandline -opc)) -eq 2' -a '(taskcard list 2>/dev/null)'
complete -c taskcard -n '__fish_seen_subcommand_from show lint path; and test (count (commandline -opc)) -eq 3' -a '(taskcard list (commandline -opc)[3] 2>/dev/null)'
complete -c taskcard -n '__fish_seen_subcommand_from new' -l from -r -F
complete -c taskcard -n '__fish_seen_subcommand_from init' -l global
complete -c taskcard -n '__fish_seen_subcommand_from init' -l dry-run
complete -c taskcard -n '__fish_seen_subcommand_from init' -l agents -x -a "@AGENTS@ all"
complete -c taskcard -n '__fish_seen_subcommand_from completions' -a "zsh bash fish"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cheatsheet_is_compact_and_complete() {
        assert!(CHEATSHEET.lines().count() <= 25);
        for word in [
            "new",
            "show",
            "lint",
            "fact",
            "path",
            "list",
            "init",
            "completions",
            "global",
            "--agents",
            "dry-run",
            "## Done when",
            "taskcard show <run> <task>",
        ] {
            assert!(CHEATSHEET.contains(word), "missing {word}");
        }
    }

    #[test]
    fn scripts_cover_commands_and_flags() {
        for shell in ["zsh", "bash", "fish"] {
            let s = script(shell).unwrap();
            for word in [
                "cheatsheet",
                "completions",
                "dry-run",
                "global",
                "cursor",
                "taskcard list",
            ] {
                assert!(s.contains(word), "{shell} lacks {word}");
            }
            assert!(
                !s.contains("@CMDS@") && !s.contains("@AGENTS@"),
                "{shell} has unreplaced placeholder"
            );
        }
        assert!(script("zsh").unwrap().starts_with("#compdef taskcard"));
        assert!(script("tcsh").is_err());
    }
}
