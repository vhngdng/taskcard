//! Filesystem helpers shared by export and install.

use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

/// grep -I heuristic: files containing a NUL byte are treated as binary.
pub fn is_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0)
}

/// Literal byte-level replacement, like sed s|from|to|g without regex semantics.
pub fn replace_all(data: &[u8], from: &str, to: &str) -> Vec<u8> {
    let from = from.as_bytes();
    let to = to.as_bytes();
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if !from.is_empty() && data[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(data[i]);
            i += 1;
        }
    }
    out
}

/// Write bytes, creating or truncating in place so an existing file keeps its mode.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("open {} for writing", path.display()))?;
    f.write_all(bytes)
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// Copy mode and timestamps from src onto dst (cp -p).
pub fn copy_meta(src: &Path, dst: &Path) -> Result<()> {
    let md = fs::metadata(src).with_context(|| format!("stat {}", src.display()))?;
    fs::set_permissions(dst, md.permissions())
        .with_context(|| format!("chmod {}", dst.display()))?;
    set_times(dst, &md);
    Ok(())
}

fn set_times(path: &Path, md: &fs::Metadata) {
    let Ok(f) = File::open(path) else { return };
    let mut times = FileTimes::new();
    if let Ok(a) = md.accessed() {
        times = times.set_accessed(a);
    }
    if let Ok(m) = md.modified() {
        times = times.set_modified(m);
    }
    let _ = f.set_times(times);
}

/// Recursive copy preserving symlinks, modes and timestamps (cp -Rp).
pub fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    let md = fs::symlink_metadata(src).with_context(|| format!("stat {}", src.display()))?;
    if md.file_type().is_symlink() {
        let link = fs::read_link(src)?;
        if fs::symlink_metadata(dst).is_ok() {
            fs::remove_file(dst)?;
        }
        std::os::unix::fs::symlink(&link, dst)
            .with_context(|| format!("symlink {}", dst.display()))?;
    } else if md.is_dir() {
        fs::create_dir_all(dst)?;
        let mut entries = fs::read_dir(src)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            copy_tree(&entry.path(), &dst.join(entry.file_name()))?;
        }
        fs::set_permissions(dst, md.permissions())?;
        set_times(dst, &md);
    } else {
        fs::copy(src, dst)
            .with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
        set_times(dst, &md);
    }
    Ok(())
}

/// Remove never-export entries bottom-up, like find -depth ... -exec rm -rf.
pub fn prune(config: &Path, never: &[String]) -> Result<()> {
    for entry in fs::read_dir(config).with_context(|| format!("read dir {}", config.display()))? {
        let entry = entry?;
        let path = entry.path();
        let md = fs::symlink_metadata(&path)?;
        if md.is_dir() {
            prune(&path, never)?;
        }
        if forbidden(&entry.file_name().to_string_lossy(), never) {
            if md.is_dir() {
                fs::remove_dir_all(&path)?;
            } else {
                fs::remove_file(&path)?;
            }
        }
    }
    Ok(())
}

/// Built-in never-export patterns; `[export].never` only adds to them.
pub const NEVER: [&str; 25] = [
    "*token*",
    "*secret*",
    "*.env",
    ".credentials*",
    "google_accounts*",
    "settings.local.json",
    ".DS_Store",
    "backups",
    "specs",
    "accounts",
    "*oauth*",
    "auth.json",
    "*creds*",
    "*credential*",
    "*password*",
    "*.pem",
    "*.key",
    "*.p12",
    "id_rsa*",
    "id_ed25519*",
    ".netrc",
    ".npmrc",
    ".pypirc",
    "*.kubeconfig",
    "kubeconfig",
];

/// True when `name` matches a built-in or extra pattern.
/// Patterns with `*` (`*x*`, `x*`, `*x`) match case-insensitively; others match exactly.
fn forbidden(name: &str, extra: &[String]) -> bool {
    let lower = name.to_lowercase();
    NEVER
        .iter()
        .copied()
        .chain(extra.iter().map(String::as_str))
        .any(|pat| {
            let body = pat.trim_matches('*').to_lowercase();
            match (pat.starts_with('*'), pat.ends_with('*') && pat.len() > 1) {
                (true, true) => lower.contains(&body),
                (true, false) => lower.ends_with(&body),
                (false, true) => lower.starts_with(&body),
                (false, false) => name == pat,
            }
        })
}

/// Regular files and symlinks under root, as sorted relative paths.
pub fn walk_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    collect(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("read dir {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let md = fs::symlink_metadata(&path)?;
        if md.is_dir() {
            collect(root, &path, out)?;
        } else if md.is_file() || md.file_type().is_symlink() {
            out.push(path.strip_prefix(root)?.to_path_buf());
        }
    }
    Ok(())
}

/// Lexical relative path from base to target, like python os.path.relpath.
pub fn relpath(target: &Path, base: &Path) -> String {
    let t = normalize(target);
    let b = normalize(base);
    let common = t.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..b.len() {
        parts.push("..".to_string());
    }
    for c in &t[common..] {
        parts.push(c.clone());
    }
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

fn normalize(p: &Path) -> Vec<String> {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out: Vec<String> = Vec::new();
    for c in abs.components() {
        match c {
            Component::RootDir => out.push("/".to_string()),
            Component::ParentDir => {
                if out.last().map(String::as_str) != Some("/") {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s.to_string_lossy().into_owned()),
            Component::CurDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// Single-quote a string for POSIX sh.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Single-quote a path for POSIX sh.
pub fn shell_quote_path(p: &Path) -> String {
    shell_quote(&p.to_string_lossy())
}

/// Claude inventory cwd: the `[export].workspace` dir when it exists, else home.
pub fn workspace_ctx(home: &Path, workspace: Option<&str>) -> PathBuf {
    let ctx = home.join(workspace.unwrap_or_default());
    if workspace.is_some() && ctx.is_dir() {
        ctx
    } else {
        home.to_path_buf()
    }
}

/// Replace a file or symlink with a symlink (ln -sfn); a real directory is an error.
pub fn replace_with_symlink(target: &Path, link: &Path) -> Result<()> {
    if let Ok(md) = fs::symlink_metadata(target) {
        if md.is_dir() {
            bail!(
                "cannot replace directory with symlink: {}",
                target.display()
            );
        }
        fs::remove_file(target)?;
    }
    std::os::unix::fs::symlink(link, target)
        .with_context(|| format!("symlink {}", target.display()))?;
    Ok(())
}

/// File in config/ that lists symlinks as `path<TAB>target`, so the repo itself holds no symlinks.
pub const SYMLINKS: &str = ".symlinks";

/// Read the symlink list; paths must stay inside config (relative, no `..`).
pub fn read_symlinks(config: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let list = config.join(SYMLINKS);
    if !list.is_file() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for (n, line) in fs::read_to_string(&list)?.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (rel, target) = line
            .split_once('\t')
            .with_context(|| format!("{SYMLINKS}:{}: expected path<TAB>target", n + 1))?;
        let rel = PathBuf::from(rel);
        if rel.is_absolute() || rel.components().any(|c| matches!(c, Component::ParentDir)) {
            bail!("{SYMLINKS}:{}: unsafe path {}", n + 1, rel.display());
        }
        out.push((rel, PathBuf::from(target)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::{copy_tree, forbidden, prune, relpath, replace_all, shell_quote, walk_files};
    use crate::testutil::temp_dir;

    #[test]
    fn forbidden_matches_the_never_export_list() {
        for name in [
            "api_token.txt",
            "MySecrets.md",
            ".env",
            "prod.env",
            ".credentials.json",
            "google_accounts.json",
            "settings.local.json",
            ".DS_Store",
            "backups",
            "specs",
            "accounts",
            "oauth",
        ] {
            assert!(forbidden(name, &[]), "{name} must never be exported");
        }
        for name in [
            "auth.json",
            "MyCreds.txt",
            "aws-credentials",
            "passwords.md",
            "a.PEM",
            "tls.key",
            "c.p12",
            "id_rsa",
            "id_rsa.pub",
            "id_ed25519",
            ".netrc",
            ".npmrc",
            ".pypirc",
            "dev.kubeconfig",
            "kubeconfig",
            "my-oauth-cache",
        ] {
            assert!(forbidden(name, &[]), "{name} must never be exported");
        }
        for name in [
            "QWEN.md",
            "pre-push",
            "passthrough",
            "Backups",
            "settings.json",
            "AGENTS.md",
            "GEMINI.md",
            "SKILL.md",
            "plan-with-team.md",
        ] {
            assert!(!forbidden(name, &[]), "{name} is exportable");
        }
        let extra = ["*.pem".to_string(), "private*".to_string()];
        assert!(forbidden("KEY.PEM", &extra) && forbidden("private-notes", &extra));
        assert!(!forbidden("public.md", &extra));
    }

    #[test]
    fn prune_removes_forbidden_entries_bottom_up() {
        let root = temp_dir("prune");
        fs::create_dir_all(root.join("specs/nested")).unwrap();
        fs::write(root.join("specs/nested/plan.md"), "x").unwrap();
        fs::write(root.join("MyToken.md"), "x").unwrap();
        fs::write(root.join("keep.md"), "x").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/.credentials"), "x").unwrap();
        prune(&root, &[]).unwrap();
        assert!(!root.join("specs").exists());
        assert!(!root.join("MyToken.md").exists());
        assert!(!root.join("sub/.credentials").exists());
        assert!(root.join("keep.md").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn replace_all_is_literal_and_global() {
        let out = replace_all(b"/home/u/a /home/u/b", "/home/u", "__HOME__");
        assert_eq!(out, b"__HOME__/a __HOME__/b");
        let out = replace_all(b"a.b", ".", "x");
        assert_eq!(out, b"axb");
    }

    #[test]
    fn relpath_matches_python_semantics() {
        let home = Path::new("/home/u");
        assert_eq!(relpath(Path::new("/home/u/proj/sub"), home), "proj/sub");
        assert_eq!(relpath(home, home), ".");
        assert_eq!(
            relpath(Path::new("/home/u"), Path::new("/home/u/proj")),
            ".."
        );
        assert_eq!(relpath(Path::new("/opt/x"), home), "../../opt/x");
    }

    #[test]
    fn copy_tree_preserves_symlinks_and_exec_bits() {
        let root = temp_dir("copy");
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("hook"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(src.join("hook"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("hook", src.join("link")).unwrap();
        copy_tree(&src, &dst).unwrap();
        assert!(
            fs::symlink_metadata(dst.join("link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(dst.join("link")).unwrap(), Path::new("hook"));
        let mode = fs::metadata(dst.join("hook")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn walk_files_lists_files_and_symlinks_sorted() {
        let root = temp_dir("walk");
        fs::create_dir_all(root.join("d")).unwrap();
        fs::write(root.join("d/b"), "x").unwrap();
        fs::write(root.join("a"), "x").unwrap();
        std::os::unix::fs::symlink("a", root.join("l")).unwrap();
        let files = walk_files(&root).unwrap();
        let names: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a", "d/b", "l"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn shell_quote_escapes_single_quotes() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote("plain"), "'plain'");
    }
    #[test]
    fn read_symlinks_rejects_paths_outside_config() {
        let dir = crate::testutil::temp_dir("symlist");
        fs::write(dir.join(".symlinks"), "ok/link\tpassthrough\n").unwrap();
        assert_eq!(super::read_symlinks(&dir).unwrap().len(), 1);
        for bad in ["../evil\tx\n", "/etc/x\tx\n", "no-tab-here\n"] {
            fs::write(dir.join(".symlinks"), bad).unwrap();
            assert!(
                super::read_symlinks(&dir).is_err(),
                "{bad:?} must be rejected"
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
