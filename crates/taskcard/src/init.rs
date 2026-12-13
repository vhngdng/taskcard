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

/// Agent names accepted by `--agents` (`all` selects every one).
pub const AGENTS: &[&str] = &[
    "claude", "codex", "gemini", "qwen", "opencode", "cursor", "windsurf", "copilot", "kiro",
];

const CURSOR_FRONT: &str = "---\ndescription: Use taskcard task cards when handing work to other agents\nalwaysApply: true\n---\n";
const WINDSURF_FRONT: &str = "---\ntrigger: always_on\n---\n";
const KIRO_FRONT: &str = "---\ninclusion: always\n---\n";

/// One file init writes. `front` is `Some` for files that are wholly ours (frontmatter + block);
/// `None` means the block is merged into the user's own file between the markers.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    /// File to write.
    pub path: PathBuf,
    /// Frontmatter of a wholly owned file.
    pub front: Option<&'static str>,
}

fn target(path: PathBuf, front: Option<&'static str>) -> Target {
    Target { path, front }
}

/// Validate a `--agents` list: names from [`AGENTS`], or `all`.
pub fn parse_agents(list: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if name == "all" {
            return Ok(AGENTS.iter().map(|a| (*a).to_owned()).collect());
        }
        anyhow::ensure!(
            AGENTS.contains(&name),
            "unknown agent `{name}`; use one of: {}, all",
            AGENTS.join(", ")
        );
        out.push(name.to_owned());
    }
    anyhow::ensure!(!out.is_empty(), "--agents needs at least one name");
    Ok(out)
}

/// Per-project file for an agent (always `Some`).
fn project_target(cwd: &Path, agent: &str) -> Option<Target> {
    Some(match agent {
        "claude" => target(cwd.join("CLAUDE.md"), None),
        "codex" | "opencode" => target(cwd.join("AGENTS.md"), None),
        "gemini" => target(cwd.join("GEMINI.md"), None),
        "qwen" => target(cwd.join("QWEN.md"), None),
        "cursor" => target(cwd.join(".cursor/rules/taskcard.mdc"), Some(CURSOR_FRONT)),
        "windsurf" => target(
            cwd.join(".windsurf/rules/taskcard.md"),
            Some(WINDSURF_FRONT),
        ),
        "copilot" => target(cwd.join(".github/copilot-instructions.md"), None),
        "kiro" => target(cwd.join(".kiro/steering/taskcard.md"), Some(KIRO_FRONT)),
        _ => return None,
    })
}

/// Global file for an agent; Cursor, Windsurf and Copilot have no global rules file.
fn global_target(home: &Path, agent: &str) -> Option<Target> {
    Some(match agent {
        "claude" => target(home.join(".claude/CLAUDE.md"), None),
        "codex" => target(home.join(".codex/AGENTS.md"), None),
        "gemini" => target(home.join(".gemini/GEMINI.md"), None),
        "qwen" => target(home.join(".qwen/QWEN.md"), None),
        "opencode" => target(home.join(".config/opencode/AGENTS.md"), None),
        "kiro" => target(home.join(".kiro/steering/taskcard.md"), Some(KIRO_FRONT)),
        _ => return None,
    })
}

/// Does this agent's folder exist in the project (so init may touch it without `--agents`)?
fn project_detected(cwd: &Path, agent: &str) -> bool {
    match agent {
        "cursor" => cwd.join(".cursor").is_dir(),
        "windsurf" => cwd.join(".windsurf").is_dir(),
        "kiro" => cwd.join(".kiro").is_dir(),
        // `.github/` alone is too common to count as Copilot.
        "copilot" => {
            cwd.join(".github/copilot-instructions.md").is_file()
                || cwd.join(".github/instructions").is_dir()
        }
        _ => false,
    }
}

/// Add `t` unless a target with the same path is already listed.
fn push(found: &mut Vec<Target>, t: Target) {
    if !found.iter().any(|f| f.path == t.path) {
        found.push(t);
    }
}

/// Files init touches. With `agents` non-empty: exactly those agents' files (created if missing).
/// Otherwise per-project: existing CLAUDE.md/GEMINI.md/QWEN.md/AGENTS.md (AGENTS.md is created when
/// none exist) plus Cursor/Windsurf/Kiro/Copilot files whose folder exists. Global: files of CLIs
/// whose home directory exists.
pub fn targets(cwd: &Path, home: &Path, global: bool, agents: &[String]) -> Vec<Target> {
    let mut found: Vec<Target> = Vec::new();
    if !agents.is_empty() {
        for a in agents {
            let t = if global {
                global_target(home, a)
            } else {
                project_target(cwd, a)
            };
            if let Some(t) = t {
                push(&mut found, t);
            }
        }
        return found;
    }
    if global {
        for a in AGENTS {
            if let Some(t) = global_target(home, a)
                && t.path.parent().is_some_and(|p| {
                    // Kiro's file sits two levels deep: test the tool's own home directory.
                    let own = if t.front.is_some() {
                        p.parent()
                    } else {
                        Some(p)
                    };
                    own.is_some_and(Path::is_dir)
                })
            {
                push(&mut found, t);
            }
        }
        return found;
    }
    for a in ["claude", "codex", "gemini", "qwen"] {
        if let Some(t) = project_target(cwd, a)
            && t.path.is_file()
        {
            push(&mut found, t);
        }
    }
    if found.is_empty() {
        push(&mut found, target(cwd.join("AGENTS.md"), None));
    }
    for a in ["cursor", "windsurf", "kiro", "copilot"] {
        if project_detected(cwd, a)
            && let Some(t) = project_target(cwd, a)
        {
            push(&mut found, t);
        }
    }
    found
}

/// Full text of a wholly owned file.
fn whole(front: &str) -> String {
    format!("{front}{BLOCK}\n")
}

/// Apply the block to every target; with `dry`, print instead of writing.
pub fn run(
    cwd: &Path,
    home: &Path,
    global: bool,
    dry: bool,
    agents: &[String],
    out: &mut impl Write,
) -> Result<()> {
    let files = targets(cwd, home, global, agents);
    if files.is_empty() {
        writeln!(out, "no agent files to write; nothing to do")?;
    }
    for Target { path, front } in files {
        let old = if path.is_file() {
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?
        } else {
            String::new()
        };
        let new = front.map_or_else(|| apply(&old), whole);
        if dry {
            writeln!(out, "[dry-run] would update {}:\n{new}", path.display())?;
        } else if new == old {
            writeln!(out, "unchanged: {}", path.display())?;
        } else {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            }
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
        run(&d, &d, false, false, &[], &mut Vec::new()).unwrap();
        let first = fs::read_to_string(d.join("AGENTS.md")).unwrap();
        assert_eq!(first.matches(BEGIN).count(), 1);
        assert!(!d.join("CLAUDE.md").exists());
        let mut out = Vec::new();
        run(&d, &d, false, false, &[], &mut out).unwrap();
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
        run(&d, &d, false, false, &[], &mut Vec::new()).unwrap();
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
        run(&h, &h, true, false, &[], &mut Vec::new()).unwrap();
        assert!(h.join(".claude/CLAUDE.md").is_file());
        assert!(h.join(".qwen/QWEN.md").is_file());
        assert!(!h.join(".codex").exists() && !h.join(".gemini").exists());
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn dry_run_writes_nothing() {
        let d = tmp("dry");
        let mut out = Vec::new();
        run(&d, &d, false, true, &[], &mut out).unwrap();
        assert!(!d.join("AGENTS.md").exists());
        assert!(String::from_utf8(out).unwrap().contains(BEGIN));
        fs::remove_dir_all(&d).unwrap();
    }

    fn names(list: &str) -> Vec<String> {
        parse_agents(list).unwrap()
    }

    #[test]
    fn parse_agents_validates() {
        assert_eq!(names("cursor, kiro"), ["cursor", "kiro"]);
        assert_eq!(names("all").len(), AGENTS.len());
        assert!(parse_agents("vim").is_err());
        assert!(parse_agents(" , ").is_err());
    }

    #[test]
    fn explicit_agents_create_each_format() {
        let d = tmp("explicit");
        run(&d, &d, false, false, &names("all"), &mut Vec::new()).unwrap();
        let cursor = fs::read_to_string(d.join(".cursor/rules/taskcard.mdc")).unwrap();
        assert!(cursor.starts_with("---\n") && cursor.contains("alwaysApply: true\n---\n"));
        assert!(cursor.contains(BLOCK));
        let wind = fs::read_to_string(d.join(".windsurf/rules/taskcard.md")).unwrap();
        assert!(wind.starts_with("---\ntrigger: always_on\n---\n") && wind.contains(BLOCK));
        let kiro = fs::read_to_string(d.join(".kiro/steering/taskcard.md")).unwrap();
        assert!(kiro.starts_with("---\ninclusion: always\n---\n") && kiro.contains(BLOCK));
        let cop = fs::read_to_string(d.join(".github/copilot-instructions.md")).unwrap();
        assert_eq!(cop, format!("{BLOCK}\n"));
        for f in ["AGENTS.md", "CLAUDE.md", "GEMINI.md", "QWEN.md"] {
            assert!(d.join(f).is_file(), "{f}");
        }
        // second run changes nothing
        let mut out = Vec::new();
        run(&d, &d, false, false, &names("all"), &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(!out.contains("updated"), "{out}");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn copilot_keeps_user_text() {
        let d = tmp("copilot");
        fs::create_dir_all(d.join(".github")).unwrap();
        fs::write(d.join(".github/copilot-instructions.md"), "be nice\n").unwrap();
        run(&d, &d, false, false, &[], &mut Vec::new()).unwrap();
        let t = fs::read_to_string(d.join(".github/copilot-instructions.md")).unwrap();
        assert_eq!(t, format!("be nice\n\n{BLOCK}\n"));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn detects_tool_folders_only_when_present() {
        let d = tmp("detect");
        fs::create_dir_all(d.join(".cursor")).unwrap();
        fs::create_dir_all(d.join(".github")).unwrap(); // bare .github is not Copilot
        run(&d, &d, false, false, &[], &mut Vec::new()).unwrap();
        assert!(d.join(".cursor/rules/taskcard.mdc").is_file());
        assert!(!d.join(".windsurf").exists() && !d.join(".kiro").exists());
        assert!(!d.join(".github/copilot-instructions.md").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn whole_file_is_rewritten_over_stale_content() {
        let d = tmp("stale");
        fs::create_dir_all(d.join(".kiro/steering")).unwrap();
        fs::write(d.join(".kiro/steering/taskcard.md"), "old\n").unwrap();
        run(&d, &d, false, false, &[], &mut Vec::new()).unwrap();
        let t = fs::read_to_string(d.join(".kiro/steering/taskcard.md")).unwrap();
        assert_eq!(t, whole(KIRO_FRONT));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn global_covers_kiro_and_opencode_when_present() {
        let h = tmp("global2");
        fs::create_dir_all(h.join(".kiro")).unwrap();
        fs::create_dir_all(h.join(".config/opencode")).unwrap();
        fs::create_dir_all(h.join(".codex")).unwrap();
        run(&h, &h, true, false, &[], &mut Vec::new()).unwrap();
        let kiro = fs::read_to_string(h.join(".kiro/steering/taskcard.md")).unwrap();
        assert!(kiro.starts_with("---\ninclusion: always\n---\n"));
        assert!(h.join(".config/opencode/AGENTS.md").is_file());
        assert!(h.join(".codex/AGENTS.md").is_file());
        assert!(!h.join(".qwen").exists());
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn global_agents_skips_tools_without_a_global_file() {
        let h = tmp("global3");
        run(&h, &h, true, false, &names("cursor,qwen"), &mut Vec::new()).unwrap();
        assert!(h.join(".qwen/QWEN.md").is_file());
        assert!(!h.join(".cursor").exists());
        fs::remove_dir_all(&h).unwrap();
    }
}
