//! `taskcard init`: add or refresh one marked usage block in agent instruction files.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

const BEGIN: &str = "<!-- taskcard:begin -->";
const END: &str = "<!-- taskcard:end -->";

/// The block written between the markers.
pub const BLOCK: &str = "<!-- taskcard:begin -->
When you hand a task to another agent or subagent, write a task card first:
`taskcard new <run> <task>`, fill Goal/Files/Context/Decisions/Constraints/Done when,
run `taskcard lint`, and put only `Read your card: taskcard show <run> <task>` in the worker prompt.
Record shared decisions with `taskcard fact <run> \"...\"`.
As a worker, read only your card and facts; do not ask for the whole conversation.
<!-- taskcard:end -->";

/// Return `text` with the block replaced in place, or appended when no marker pair exists.
pub fn apply(text: &str) -> String {
    if let Some(b) = text.find(BEGIN)
        && let Some(e) = text[b..].find(END)
    {
        let stop = b + e + END.len();
        return format!("{}{BLOCK}{}", &text[..b], &text[stop..]);
    }
    let sep = if text.is_empty() || text.ends_with("\n\n") {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{text}{sep}{BLOCK}\n")
}

/// Files init touches. Per-project: existing CLAUDE.md/GEMINI.md/QWEN.md, plus AGENTS.md (created
/// when none exist). Global: instruction files of CLIs whose home directory exists.
pub fn targets(cwd: &Path, home: &Path, global: bool) -> Vec<PathBuf> {
    if global {
        return [
            ".claude/CLAUDE.md",
            ".codex/AGENTS.md",
            ".gemini/GEMINI.md",
            ".qwen/QWEN.md",
        ]
        .iter()
        .map(|rel| home.join(rel))
        .filter(|p| p.parent().is_some_and(Path::is_dir))
        .collect();
    }
    let mut found: Vec<PathBuf> = ["AGENTS.md", "CLAUDE.md", "GEMINI.md", "QWEN.md"]
        .iter()
        .map(|n| cwd.join(n))
        .filter(|p| p.is_file())
        .collect();
    if found.is_empty() {
        found.push(cwd.join("AGENTS.md"));
    }
    found
}

/// Apply the block to every target; with `dry`, print instead of writing.
pub fn run(cwd: &Path, home: &Path, global: bool, dry: bool, out: &mut impl Write) -> Result<()> {
    let files = targets(cwd, home, global);
    if files.is_empty() {
        writeln!(out, "no agent CLI directories found; nothing to do")?;
    }
    for path in files {
        let old = if path.is_file() {
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?
        } else {
            String::new()
        };
        let new = apply(&old);
        if dry {
            writeln!(out, "[dry-run] would update {}:\n{BLOCK}", path.display())?;
        } else if new == old {
            writeln!(out, "unchanged: {}", path.display())?;
        } else {
            fs::write(&path, new).with_context(|| format!("write {}", path.display()))?;
            writeln!(out, "updated: {}", path.display())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn tmp(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let d =
            std::env::temp_dir().join(format!("taskcard-init-{}-{tag}-{n}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn block_is_short() {
        assert!(BLOCK.lines().count() <= 8);
    }

    #[test]
    fn creates_agents_md_then_is_idempotent() {
        let d = tmp("create");
        run(&d, &d, false, false, &mut Vec::new()).unwrap();
        let first = fs::read_to_string(d.join("AGENTS.md")).unwrap();
        assert_eq!(first.matches(BEGIN).count(), 1);
        assert!(!d.join("CLAUDE.md").exists());
        let mut out = Vec::new();
        run(&d, &d, false, false, &mut out).unwrap();
        assert_eq!(fs::read_to_string(d.join("AGENTS.md")).unwrap(), first);
        assert!(String::from_utf8(out).unwrap().contains("unchanged"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn replaces_outdated_block_in_place_and_keeps_other_text() {
        let d = tmp("replace");
        fs::write(
            d.join("CLAUDE.md"),
            format!("top\n{BEGIN}\nold text\n{END}\nbottom\n"),
        )
        .unwrap();
        run(&d, &d, false, false, &mut Vec::new()).unwrap();
        let t = fs::read_to_string(d.join("CLAUDE.md")).unwrap();
        assert_eq!(t, format!("top\n{BLOCK}\nbottom\n"));
        assert!(
            !d.join("AGENTS.md").exists(),
            "existing file means no new AGENTS.md"
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn appends_after_existing_content() {
        assert_eq!(apply("x"), format!("x\n\n{BLOCK}\n"));
        assert_eq!(apply("x\n"), format!("x\n\n{BLOCK}\n"));
    }

    #[test]
    fn global_only_touches_existing_cli_dirs() {
        let h = tmp("global");
        fs::create_dir_all(h.join(".claude")).unwrap();
        fs::create_dir_all(h.join(".qwen")).unwrap();
        run(&h, &h, true, false, &mut Vec::new()).unwrap();
        assert!(h.join(".claude/CLAUDE.md").is_file());
        assert!(h.join(".qwen/QWEN.md").is_file());
        assert!(!h.join(".codex").exists() && !h.join(".gemini").exists());
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn dry_run_writes_nothing() {
        let d = tmp("dry");
        let mut out = Vec::new();
        run(&d, &d, false, true, &mut out).unwrap();
        assert!(!d.join("AGENTS.md").exists());
        assert!(String::from_utf8(out).unwrap().contains(BEGIN));
        fs::remove_dir_all(&d).unwrap();
    }
}
