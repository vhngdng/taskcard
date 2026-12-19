//! `taskcard skill`: import SKILL.md files as plain-text cards any agent can read via the CLI.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::{init, secret_kind, valid_name, vault_dir};

const MAX_BODY_LINES: usize = 400;
const MAX_FILE_BYTES: u64 = 1_048_576;
const MAX_LINE_CHARS: usize = 100;

/// `<vault>/skills`, else `~/.agents/skills-cards`.
pub fn skills_dir(vault_env: Option<&str>, home: Option<&str>) -> Result<PathBuf> {
    if let Some(v) = vault_dir(vault_env, home) {
        return Ok(v.join("skills"));
    }
    let home = home.context("HOME is not set")?;
    Ok(Path::new(home).join(".agents").join("skills-cards"))
}

struct Parsed {
    name: String,
    description: String,
    body: String,
}

/// Split `---` frontmatter; read `name` and `description` (plain, quoted, or folded `>`/`|`).
fn parse_skill(text: &str) -> Option<Parsed> {
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let (mut name, mut desc) = (String::new(), String::new());
    let mut cur: Option<&str> = None;
    let mut closed = false;
    for l in lines.by_ref() {
        if l.trim_end() == "---" {
            closed = true;
            break;
        }
        if l.starts_with([' ', '\t']) {
            if cur == Some("description") {
                desc.push(' ');
                desc.push_str(l.trim());
            }
            continue;
        }
        cur = None;
        if let Some((k, v)) = l.split_once(':') {
            let v = v.trim();
            let v = if matches!(v, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
                ""
            } else {
                v.trim_matches(['"', '\''])
            };
            match k.trim() {
                "name" => v.clone_into(&mut name),
                "description" => {
                    v.clone_into(&mut desc);
                    cur = Some("description");
                }
                _ => {}
            }
        }
    }
    if !closed {
        return None;
    }
    let body: Vec<&str> = lines.collect();
    Some(Parsed {
        name,
        description: desc
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        body: body.join("\n"),
    })
}

fn index_line(name: &str, desc: &str) -> String {
    format!("{name} - {desc}")
        .chars()
        .take(MAX_LINE_CHARS)
        .collect()
}

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

/// Import every `<dir>/<name>/SKILL.md` into `out`; returns the number of skipped skills.
pub fn import(dirs: &[String], out_dir: &Path, w: &mut impl io::Write) -> Result<usize> {
    if fs::symlink_metadata(out_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("{} is a symlink; refusing to import", out_dir.display());
    }
    let (mut bad, mut done) = (0, 0);
    let mut seen = std::collections::HashSet::new();
    for d in dirs {
        let Ok(rd) = fs::read_dir(d) else {
            writeln!(w, "skip unreadable dir {d}")?;
            bad += 1;
            continue;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let dname = e.file_name().to_string_lossy().into_owned();
            let Ok(md) = fs::symlink_metadata(e.path()) else {
                continue;
            };
            let file = e.path().join("SKILL.md");
            if md.file_type().is_symlink() {
                writeln!(w, "skip symlink {dname}")?;
                bad += 1;
                continue;
            }
            if !md.is_dir() || fs::symlink_metadata(&file).is_err() {
                continue;
            }
            if !regular(&file) {
                writeln!(w, "skip symlink or non-file {dname}/SKILL.md")?;
                bad += 1;
                continue;
            }
            if !valid_name(&dname) {
                writeln!(w, "skip {dname}: bad dir name")?;
                bad += 1;
                continue;
            }
            match import_one(&file, &dname, out_dir, &mut seen) {
                Ok(msg) => {
                    done += 1;
                    writeln!(w, "{msg}")?;
                }
                Err(why) => {
                    bad += 1;
                    writeln!(w, "skip {dname}: {why}")?;
                }
            }
        }
    }
    rebuild_index(out_dir)?;
    writeln!(w, "summary: {done} imported, {bad} skipped")?;
    Ok(bad)
}

fn import_one(
    file: &Path,
    dname: &str,
    out_dir: &Path,
    seen: &mut std::collections::HashSet<String>,
) -> std::result::Result<String, String> {
    if fs::metadata(file).map_err(|e| e.to_string())?.len() > MAX_FILE_BYTES {
        return Err("SKILL.md over 1 MB".into());
    }
    let text = fs::read_to_string(file).map_err(|_unreadable| "unreadable".to_owned())?;
    let p = parse_skill(&text).ok_or("no frontmatter")?;
    let name = if p.name.is_empty() { dname } else { &p.name };
    if !valid_name(name) {
        return Err("bad name".into());
    }
    if !seen.insert(name.to_owned()) {
        return Err(format!("duplicate card name {name}"));
    }
    let mut body: Vec<&str> = p.body.lines().collect();
    let cut = body.len() > MAX_BODY_LINES;
    body.truncate(MAX_BODY_LINES);
    let card = format!(
        "# {name}\n\n> {}\n\nSource: {}\n\n{}\n",
        p.description,
        file.display(),
        body.join("\n")
    );
    if card.lines().any(|l| secret_kind(l).is_some()) {
        return Err("secret-like line".into());
    }
    let target = out_dir.join(format!("{name}.md"));
    if let Ok(m) = fs::symlink_metadata(&target) {
        if !m.is_file() {
            return Err("target is a symlink or non-file".into());
        }
        if fs::read_to_string(&target).is_ok_and(|old| old == card) {
            return Ok(format!("unchanged {name}"));
        }
    }
    init::write_atomic(&target, &card).map_err(|e| format!("{e:#}"))?;
    Ok(if cut {
        format!("imported {name} (truncated to {MAX_BODY_LINES} lines)")
    } else {
        format!("imported {name}")
    })
}

fn card_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| regular(&e.path()))
        .filter_map(|e| {
            let f = e.file_name().to_string_lossy().into_owned();
            f.strip_suffix(".md")
                .filter(|s| valid_name(s))
                .map(str::to_owned)
        })
        .collect();
    v.sort();
    v
}

fn rebuild_index(dir: &Path) -> Result<()> {
    let mut idx = String::new();
    for n in card_names(dir) {
        let text = fs::read_to_string(dir.join(format!("{n}.md"))).unwrap_or_default();
        let desc = text
            .lines()
            .find_map(|l| l.strip_prefix("> "))
            .unwrap_or("");
        idx.push_str(&index_line(&n, desc));
        idx.push('\n');
    }
    let path = dir.join("INDEX.md");
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        bail!("{} is not a regular file", path.display());
    }
    if fs::read_to_string(&path).is_ok_and(|old| old == idx) {
        return Ok(());
    }
    init::write_atomic(&path, &idx)
}

/// Contents of INDEX.md.
pub fn list(dir: &Path) -> Result<String> {
    let p = dir.join("INDEX.md");
    if !regular(&p) {
        bail!("no skills yet: run `taskcard skill import <dir>...`");
    }
    Ok(fs::read_to_string(&p)?)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + usize::from(ca != *cb))
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

/// One card; an unknown name fails with the closest 3 names.
pub fn show(dir: &Path, name: &str) -> Result<String> {
    if !valid_name(name) {
        bail!("bad skill name {name:?}: use [a-z0-9-]{{1,64}}");
    }
    let p = dir.join(format!("{name}.md"));
    if regular(&p) {
        return Ok(fs::read_to_string(&p)?);
    }
    let mut all = card_names(dir);
    all.sort_by_key(|n| (distance(name, n), n.clone()));
    all.truncate(3);
    bail!("unknown skill {name:?}; closest: {}", all.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("tc-skill-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn mk(src: &Path, name: &str, desc: &str, body: &str) {
        let d = src.join(name);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\n---\n{body}\n"),
        )
        .unwrap();
    }

    #[test]
    fn imports_25_skills_with_short_index_lines() {
        let t = tmp("many");
        let (src, out) = (t.join("src"), t.join("out"));
        for i in 0..25 {
            mk(
                &src,
                &format!("skill-{i:02}"),
                &"long description ".repeat(20),
                "body",
            );
        }
        let s = src.to_string_lossy().into_owned();
        assert_eq!(
            import(std::slice::from_ref(&s), &out, &mut Vec::new()).unwrap(),
            0
        );
        let idx = list(&out).unwrap();
        assert_eq!(idx.lines().count(), 25);
        assert!(idx.lines().all(|l| l.chars().count() <= 100));
        let mut sorted: Vec<&str> = idx.lines().collect();
        sorted.sort_unstable();
        assert_eq!(sorted, idx.lines().collect::<Vec<_>>());
        let mut o = Vec::new();
        import(&[s], &out, &mut o).unwrap();
        assert!(String::from_utf8(o).unwrap().contains("unchanged skill-00"));
    }

    #[test]
    fn folded_description_and_quotes() {
        let p = parse_skill("---\nname: \"a-b\"\ndescription: >\n  one\n  two\n---\nx\n").unwrap();
        assert_eq!(
            (p.name.as_str(), p.description.as_str()),
            ("a-b", "one two")
        );
    }

    #[test]
    fn bad_name_symlink_secret_and_long_body_handled() {
        let t = tmp("attack");
        let (src, out) = (t.join("src"), t.join("out"));
        mk(&src, "ok", "fine", "hello");
        let evil = src.join("evil");
        fs::create_dir_all(&evil).unwrap();
        fs::write(
            evil.join("SKILL.md"),
            "---\nname: ../x\ndescription: d\n---\nb\n",
        )
        .unwrap();
        let real = t.join("real.md");
        fs::write(&real, "---\nname: lnk\ndescription: d\n---\nb\n").unwrap();
        let lnk = src.join("lnk");
        fs::create_dir_all(&lnk).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, lnk.join("SKILL.md")).unwrap();
        let key = ["AKIA", "ABCDEFGHIJKLMNOP"].concat();
        mk(&src, "leaky", "d", &format!("aws {key}"));
        let big = vec!["line"; 10_000].join("\n");
        mk(&src, "big", "d", &big);
        let mut o = Vec::new();
        let bad = import(&[src.to_string_lossy().into_owned()], &out, &mut o).unwrap();
        let o = String::from_utf8(o).unwrap();
        assert!(o.contains("skip evil: bad name"), "{o}");
        assert!(o.contains("skip leaky: secret-like line"), "{o}");
        #[cfg(unix)]
        assert!(o.contains("skip symlink or non-file lnk/SKILL.md"), "{o}");
        assert!(bad >= 3);
        assert!(!out.join("leaky.md").exists() && !out.join("lnk.md").exists());
        assert!(
            fs::read_to_string(out.join("big.md"))
                .unwrap()
                .lines()
                .count()
                <= 410
        );
        assert!(show(&out, "ok").unwrap().contains("hello"));
    }

    #[test]
    fn show_rejects_traversal_and_suggests_closest() {
        let t = tmp("show");
        let (src, out) = (t.join("src"), t.join("out"));
        for n in ["deploy", "debug", "design", "other"] {
            mk(&src, n, "d", "b");
        }
        import(&[src.to_string_lossy().into_owned()], &out, &mut Vec::new()).unwrap();
        assert!(show(&out, "../../etc/passwd").is_err());
        let e = show(&out, "deplay").unwrap_err().to_string();
        assert!(e.contains("closest: deploy,"), "{e}");
        assert_eq!(e.matches(',').count(), 2);
    }

    #[test]
    fn control_chars_dir_name_duplicates_and_size() {
        let t = tmp("lows");
        let (src, out) = (t.join("src"), t.join("out"));
        mk(&src, "a", "x\u{1b}[31my", "b");
        mk(&src, "Bad_Dir", "d", "b");
        mk(&src, "dup1", "d", "b");
        fs::write(
            src.join("dup1/SKILL.md"),
            "---\nname: a\ndescription: d\n---\nz\n",
        )
        .unwrap();
        mk(&src, "huge", "d", &"x".repeat(1_100_000));
        let mut o = Vec::new();
        import(&[src.to_string_lossy().into_owned()], &out, &mut o).unwrap();
        let o = String::from_utf8(o).unwrap();
        assert!(o.contains("skip Bad_Dir: bad dir name"), "{o}");
        assert!(o.contains("skip dup1: duplicate card name a"), "{o}");
        assert!(o.contains("skip huge: SKILL.md over 1 MB"), "{o}");
        assert_eq!(list(&out).unwrap().lines().next().unwrap(), "a - x[31my");
    }

    #[test]
    fn refuses_symlinked_out_dir() {
        let t = tmp("symout");
        let real = t.join("real");
        fs::create_dir_all(&real).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real, t.join("out")).unwrap();
            assert!(import(&[], &t.join("out"), &mut Vec::new()).is_err());
        }
    }

    #[test]
    fn dir_falls_back_without_vault() {
        let d = skills_dir(None, Some("/nonexistent-home")).unwrap();
        assert!(d.ends_with(".agents/skills-cards"));
    }
}
