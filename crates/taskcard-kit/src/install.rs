//! Apply agents.toml + config/ to this machine, idempotently.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::fsutil::{
    SYMLINKS, copy_meta, is_text, read_symlinks, relpath, replace_all, replace_with_symlink,
    shell_quote, shell_quote_path, walk_files, workspace_ctx, write_file,
};
use crate::manifest::{self, LiveMarketplace, LivePlugin, Manifest, Plugin};
use crate::runner::Runner;

/// Target OS, from uname in the shell version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Macos,
    Linux,
}

impl Os {
    /// Name used in agents.toml install keys and the summary line.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }
}

/// Everything install needs besides the runner; paths are parameters so tests use temp dirs.
pub struct Env<'a> {
    pub home: &'a Path,
    pub repo: &'a Path,
    pub manifest: &'a Path,
    pub config: &'a Path,
    pub os: Os,
    pub dry: bool,
    pub runner: &'a dyn Runner,
}

#[derive(Debug, Default)]
struct Counts {
    tools: usize,
    marketplaces: usize,
    plugins: usize,
    files: usize,
    backups: usize,
    same: usize,
    unknown: usize,
}

/// Run the full install: tools, config files, git hooks, Claude, launchd, skills, taskcard.
pub fn run(env: &Env<'_>, out: &mut impl Write) -> Result<()> {
    let manifest = manifest::load(env.manifest)?;
    let mut c = Counts::default();
    let mut manual: Vec<String> = Vec::new();
    tools(env, &manifest, &mut c, &mut manual, out)?;
    config_files(env, &mut c, out)?;
    git_hooks(env, out)?;
    claude(env, &manifest, &mut c, out)?;
    launchd_and_skills(env, out)?;
    taskcard_hint(env, &manifest, out)?;
    summary(env, &c, &manual, out)
}

/// Never auto-installs taskcard: print how, unless the manifest lists it as a `[[tool]]`.
fn taskcard_hint(env: &Env<'_>, manifest: &Manifest, out: &mut impl Write) -> Result<()> {
    if manifest.tool.iter().any(|t| t.name == "taskcard")
        || env.runner.run("command -v taskcard", env.repo)?.success
    {
        return Ok(());
    }
    writeln!(
        out,
        "taskcard not on PATH: install it with `cargo install taskcard` or see https://github.com/vhngdng/taskcard/releases"
    )?;
    Ok(())
}

/// Run a shell command from the repo root, or print it in dry-run.
fn do_cmd(env: &Env<'_>, out: &mut impl Write, cmd: &str) -> Result<()> {
    if env.dry {
        writeln!(out, "[dry-run] {cmd}")?;
        return Ok(());
    }
    writeln!(out, "[run] {cmd}")?;
    let res = env.runner.run(cmd, env.repo)?;
    if !res.success {
        bail!("command failed: {cmd}");
    }
    Ok(())
}

/// Run a shell command inside dir, or print it in dry-run.
fn do_in(env: &Env<'_>, out: &mut impl Write, dir: &Path, cmd: &str) -> Result<()> {
    if env.dry {
        writeln!(out, "[dry-run] (cd {} && {cmd})", dir.display())?;
        return Ok(());
    }
    writeln!(out, "[run] (cd {} && {cmd})", dir.display())?;
    let res = env.runner.run(cmd, dir)?;
    if !res.success {
        bail!("command failed (in {}): {cmd}", dir.display());
    }
    Ok(())
}

fn tools(
    env: &Env<'_>,
    manifest: &Manifest,
    c: &mut Counts,
    manual: &mut Vec<String>,
    out: &mut impl Write,
) -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for t in &manifest.tool {
        let present = if let Some(name) = simple_check(&t.check) {
            on_path(name, &path)
        } else if env.dry {
            writeln!(
                out,
                "tool {}: custom check not run in dry-run: {}",
                t.name, t.check
            )?;
            c.unknown += 1;
            continue;
        } else {
            writeln!(out, "[run] {}", t.check)?;
            env.runner.run(&t.check, env.repo)?.success
        };
        if present {
            writeln!(out, "tool ok: {}", t.name)?;
        } else if t.optional {
            writeln!(out, "tool optional, missing: {} (see agents.toml)", t.name)?;
        } else {
            let cmd = match env.os {
                Os::Macos => &t.install.macos,
                Os::Linux => &t.install.linux,
            };
            if cmd.is_empty() {
                writeln!(
                    out,
                    "tool MISSING: {} — install manually (see agents.toml)",
                    t.name
                )?;
                manual.push(t.name.clone());
            } else {
                do_cmd(env, out, cmd)?;
                c.tools += 1;
            }
        }
    }
    Ok(())
}

/// Name from a check that is exactly `command -v <name>` with a safe name; else None.
fn simple_check(check: &str) -> Option<&str> {
    let name = check.strip_prefix("command -v ")?;
    let ok = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
    ok.then_some(name)
}

/// True when `name` is an executable regular file in a directory of `path`; no shell.
fn on_path(name: &str, path: &std::ffi::OsStr) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path).any(|dir| {
        fs::metadata(dir.join(name))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

fn config_files(env: &Env<'_>, c: &mut Counts, out: &mut impl Write) -> Result<()> {
    let config = env.config.to_path_buf();
    let home_str = env.home.to_string_lossy();
    let mut entries: Vec<(PathBuf, Option<PathBuf>)> = walk_files(&config)?
        .into_iter()
        .filter(|rel| rel != Path::new(SYMLINKS))
        .map(|rel| (rel, None))
        .collect();
    entries.extend(
        read_symlinks(&config)?
            .into_iter()
            .map(|(rel, raw)| (rel, Some(raw))),
    );
    for (rel, raw_link) in entries {
        let src = config.join(&rel);
        let target = env.home.join(&rel);
        let bak = backup_path(&target);
        if !env.dry {
            fs::create_dir_all(target.parent().expect("home-relative path has a parent"))?;
        }
        if let Some(raw) = raw_link {
            let link = raw
                .strip_prefix("__HOME__")
                .map_or_else(|_| raw.clone(), |rest| env.home.join(rest));
            if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink())
                && fs::read_link(&target).is_ok_and(|l| l == link)
            {
                c.same += 1;
                continue;
            }
            if fs::symlink_metadata(&target).is_ok() && !bak.exists() {
                backup(env, out, &rel, &target, &bak, true, c)?;
            }
            if env.dry {
                writeln!(
                    out,
                    "[dry-run] symlink {} -> {}",
                    rel.display(),
                    link.display()
                )?;
            } else {
                replace_with_symlink(&target, &link)?;
            }
            c.files += 1;
            continue;
        }
        let bytes = fs::read(&src)?;
        let rendered = if is_text(&bytes) {
            replace_all(&bytes, "__HOME__", &home_str)
        } else {
            bytes.clone()
        };
        if target.is_file() && fs::read(&target).is_ok_and(|b| b == rendered) {
            c.same += 1;
            continue;
        }
        if target.exists() && !bak.exists() {
            backup(env, out, &rel, &target, &bak, false, c)?;
        }
        if env.dry {
            writeln!(out, "[dry-run] install config file: {}", rel.display())?;
        } else {
            write_file(&target, &rendered)?;
            copy_meta(&src, &target)?;
        }
        c.files += 1;
    }
    Ok(())
}

fn backup_path(target: &Path) -> PathBuf {
    let mut s = target.as_os_str().to_os_string();
    s.push(".bak-agent-kit");
    PathBuf::from(s)
}

/// Back up once; `preserve_symlink` mirrors cp -Rp (symlink source) vs cp -p (regular source).
fn backup(
    env: &Env<'_>,
    out: &mut impl Write,
    rel: &Path,
    target: &Path,
    bak: &Path,
    preserve_symlink: bool,
    c: &mut Counts,
) -> Result<()> {
    if env.dry {
        writeln!(
            out,
            "[dry-run] back up: {} -> {}.bak-agent-kit",
            rel.display(),
            rel.display()
        )?;
    } else {
        let md = fs::symlink_metadata(target)?;
        if preserve_symlink && md.file_type().is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(target)?, bak)?;
        } else {
            fs::copy(target, bak).with_context(|| format!("back up {}", target.display()))?;
            copy_meta(target, bak)?;
        }
        writeln!(
            out,
            "backed up: {} -> {}.bak-agent-kit",
            rel.display(),
            rel.display()
        )?;
    }
    c.backups += 1;
    Ok(())
}

fn git_hooks(env: &Env<'_>, out: &mut impl Write) -> Result<()> {
    let want = env.home.join(".config/git/hooks");
    let res = env
        .runner
        .run("git config --global core.hooksPath", env.repo)?;
    let cur = if res.success {
        res.stdout.trim_end().to_string()
    } else {
        String::new()
    };
    if cur == want.to_string_lossy() || cur == "~/.config/git/hooks" {
        writeln!(out, "git hooksPath ok: {cur}")?;
    } else {
        do_cmd(
            env,
            out,
            &format!(
                "git config --global core.hooksPath {}",
                shell_quote_path(&want)
            ),
        )?;
    }
    Ok(())
}

fn claude(env: &Env<'_>, manifest: &Manifest, c: &mut Counts, out: &mut impl Write) -> Result<()> {
    if !env.runner.run("command -v claude", env.repo)?.success {
        writeln!(
            out,
            "claude not available: skipping marketplaces/plugins (run install.sh again after installing it)"
        )?;
        return Ok(());
    }
    let ctx = workspace_ctx(
        env.home,
        manifest
            .export
            .as_ref()
            .and_then(|e| e.workspace.as_deref()),
    );
    let mp = env
        .runner
        .run("claude plugin marketplace list --json", &ctx)?;
    if !mp.success {
        bail!("claude plugin marketplace list --json failed");
    }
    let existing_mp: Vec<LiveMarketplace> =
        serde_json::from_str(&mp.stdout).context("parse marketplace list JSON")?;
    let pl = env.runner.run("claude plugin list --json", &ctx)?;
    if !pl.success {
        bail!("claude plugin list --json failed");
    }
    let live: Vec<LivePlugin> =
        serde_json::from_str(&pl.stdout).context("parse plugin list JSON")?;
    let existing: Vec<(String, String, String, bool)> = live
        .iter()
        .filter(|p| !p.id.ends_with("@builtin"))
        .map(|p| {
            let proj = p.project_path.clone().unwrap_or_default();
            let rel = if proj.is_empty() {
                String::new()
            } else {
                relpath(Path::new(&proj), env.home)
            };
            (p.id.clone(), p.scope.clone(), rel, p.enabled)
        })
        .collect();
    for m in &manifest.marketplace {
        if existing_mp.iter().any(|x| x.name == m.name) {
            writeln!(out, "marketplace ok: {}", m.name)?;
        } else {
            do_in(
                env,
                out,
                &ctx,
                &format!("claude plugin marketplace add {}", shell_quote(&m.source)),
            )?;
            c.marketplaces += 1;
        }
    }
    for p in &manifest.plugin {
        let mut cwd = ctx.clone();
        if !p.project.is_empty() {
            let dir = env.home.join(&p.project);
            if !dir.is_dir() {
                writeln!(
                    out,
                    "plugin skipped (project dir missing): {} [{}]",
                    p.id, p.project
                )?;
                continue;
            }
            cwd = dir;
        }
        let found = existing
            .iter()
            .find(|(id, scope, rel, _)| *id == p.id && *scope == p.scope && *rel == p.project);
        sync_plugin(env, c, out, p, &cwd, found.map(|f| f.3))?;
    }
    Ok(())
}

/// Install, enable or disable one plugin; `have` is its live enabled state, `None` if absent.
fn sync_plugin(
    env: &Env<'_>,
    c: &mut Counts,
    out: &mut impl Write,
    p: &Plugin,
    cwd: &Path,
    have: Option<bool>,
) -> Result<()> {
    let id = shell_quote(&p.id);
    let disable = format!("claude plugin disable {id} --scope {}", p.scope);
    match have {
        None => {
            do_in(
                env,
                out,
                cwd,
                &format!("claude plugin install {id} --scope {} -y", p.scope),
            )?;
            c.plugins += 1;
            if !p.enabled {
                do_in(env, out, cwd, &disable)?;
            }
        }
        Some(have) if have == p.enabled => {
            let loc = if p.project.is_empty() {
                p.scope.clone()
            } else {
                format!("{}, {}", p.scope, p.project)
            };
            writeln!(out, "plugin ok: {} ({loc})", p.id)?;
        }
        Some(_) if p.enabled => do_in(env, out, cwd, &format!("claude plugin enable {id}"))?,
        Some(_) => do_in(env, out, cwd, &disable)?,
    }
    Ok(())
}

fn launchd_and_skills(env: &Env<'_>, out: &mut impl Write) -> Result<()> {
    if env.os == Os::Macos {
        let uid = env.runner.run("id -u", env.repo)?.stdout.trim().to_string();
        let job = format!("gui/{uid}/com.agents.sync-skills");
        if env
            .runner
            .run(&format!("launchctl print {job}"), env.repo)?
            .success
        {
            writeln!(out, "launchd job ok: com.agents.sync-skills")?;
        } else {
            let plist = env
                .home
                .join("Library/LaunchAgents/com.agents.sync-skills.plist");
            do_cmd(
                env,
                out,
                &format!("launchctl bootstrap gui/{uid} {}", shell_quote_path(&plist)),
            )?;
        }
    }
    let sync = env.home.join(".agents/sync-skills.sh");
    if sync.is_file() {
        do_cmd(env, out, &format!("sh {}", shell_quote_path(&sync)))?;
    } else {
        writeln!(out, "sync-skills.sh missing: skipped")?;
    }
    Ok(())
}

fn summary(env: &Env<'_>, c: &Counts, manual: &[String], out: &mut impl Write) -> Result<()> {
    writeln!(out)?;
    let dry = if env.dry { ", dry-run" } else { "" };
    writeln!(out, "=== agent-kit summary ({}{dry}) ===", env.os.as_str())?;
    writeln!(
        out,
        "tools installed: {}; marketplaces added: {}; plugins installed: {}",
        c.tools, c.marketplaces, c.plugins
    )?;
    writeln!(
        out,
        "config files written: {} (backups: {}); unchanged: {}",
        c.files, c.backups, c.same
    )?;
    if c.unknown > 0 {
        writeln!(
            out,
            "unknown (custom check not run in dry-run): {}",
            c.unknown
        )?;
    }
    if !manual.is_empty() {
        writeln!(
            out,
            "install manually:{}",
            manual.iter().fold(String::new(), |mut s, m| {
                s.push(' ');
                s.push_str(m);
                s
            })
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::{Env, Os, on_path, run, simple_check};
    use crate::fsutil::walk_files;
    use crate::runner::tests::FakeRunner;
    use crate::testutil::temp_dir;

    const MANIFEST: &str = r#"
[[marketplace]]
name = "m1"
source = "o/r"

[[plugin]]
id = "p1@m1"
scope = "user"
enabled = true

[[plugin]]
id = "p2@m1"
scope = "project"
enabled = true
project = "proj"

[[tool]]
name = "t1"
check = "command -v t1"
install.macos = "brew install t1"
install.linux = "brew install t1"
"#;

    const BIN: &[u8] = &[0x00, 0x01, 0xff, 0x00];

    fn setup(home: &Path, repo: &Path) {
        fs::create_dir_all(home.join("proj")).unwrap();
        fs::create_dir_all(home.join(".agents")).unwrap();
        fs::write(home.join(".agents/sync-skills.sh"), "#!/bin/sh\n").unwrap();
        fs::create_dir_all(repo.join("config/.qwen")).unwrap();
        fs::write(repo.join("config/.qwen/QWEN.md"), "home __HOME__\n").unwrap();
        let hooks = repo.join("config/.config/git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        fs::write(hooks.join("pre-push"), "#!/bin/sh\necho __HOME__\n").unwrap();
        fs::set_permissions(hooks.join("pre-push"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(hooks.join("passthrough"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(hooks.join("passthrough"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            repo.join("config/.symlinks"),
            ".config/git/hooks/post-commit\tpassthrough\n",
        )
        .unwrap();
        fs::create_dir_all(repo.join("config/bin")).unwrap();
        fs::write(repo.join("config/bin/data.bin"), BIN).unwrap();
        fs::write(repo.join("agents.toml"), MANIFEST).unwrap();
    }

    fn fake_present(fake: &FakeRunner, home: &Path) {
        fake.set(
            "claude plugin marketplace list --json",
            true,
            r#"[{"name":"m1","source":"github","repo":"o/r"}]"#,
        );
        fake.set(
            "claude plugin list --json",
            true,
            &format!(
                r#"[{{"id":"p1@m1","scope":"user","enabled":true}},{{"id":"p2@m1","scope":"project","enabled":true,"projectPath":"{}"}}]"#,
                home.join("proj").display()
            ),
        );
        fake.set(
            "git config --global core.hooksPath",
            true,
            &home.join(".config/git/hooks").to_string_lossy(),
        );
        fake.set("id -u", true, "501");
    }

    fn env<'a>(home: &'a Path, repo: &'a Path, fake: &'a FakeRunner, dry: bool) -> Env<'a> {
        Env {
            home,
            repo,
            manifest: Box::leak(repo.join("agents.toml").into_boxed_path()),
            config: Box::leak(repo.join("config").into_boxed_path()),
            os: Os::Macos,
            dry,
            runner: fake,
        }
    }

    #[test]
    fn first_install_writes_files_with_modes_and_symlinks() {
        let root = temp_dir("install-first");
        let home = root.join("home");
        let repo = root.join("repo");
        setup(&home, &repo);
        let fake = FakeRunner::default();
        fake_present(&fake, &home);
        fake.set("command -v taskcard", false, "");
        let mut out = Vec::new();
        run(&env(&home, &repo, &fake, false), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("config files written: 5 (backups: 0); unchanged: 0"));
        assert_eq!(
            fs::read_to_string(home.join(".qwen/QWEN.md")).unwrap(),
            format!("home {}\n", home.display())
        );
        let hook = home.join(".config/git/hooks/pre-push");
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(
            fs::read_to_string(&hook)
                .unwrap()
                .contains(&home.to_string_lossy().to_string())
        );
        let link = home.join(".config/git/hooks/post-commit");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("passthrough"));
        assert_eq!(fs::read(home.join("bin/data.bin")).unwrap(), BIN);
        assert!(!text.contains("cargo install --path"));
        assert!(text.contains("taskcard not on PATH: install it with"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn install_reads_custom_manifest_and_config_dirs() {
        let root = temp_dir("install-custom");
        let home = root.join("home");
        let repo = root.join("repo");
        setup(&home, &repo);
        let (m, c) = (root.join("other.toml"), root.join("snap"));
        fs::rename(repo.join("agents.toml"), &m).unwrap();
        fs::rename(repo.join("config"), &c).unwrap();
        let fake = FakeRunner::default();
        fake_present(&fake, &home);
        let e = Env {
            manifest: &m,
            config: &c,
            ..env(&home, &repo, &fake, false)
        };
        run(&e, &mut Vec::new()).unwrap();
        assert!(home.join(".qwen/QWEN.md").is_file());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn second_install_writes_nothing() {
        let root = temp_dir("install-idempotent");
        let home = root.join("home");
        let repo = root.join("repo");
        setup(&home, &repo);
        let fake = FakeRunner::default();
        fake_present(&fake, &home);
        let mut out = Vec::new();
        run(&env(&home, &repo, &fake, false), &mut out).unwrap();
        let targets = walk_files(&home).unwrap();
        let before: Vec<(std::path::PathBuf, Vec<u8>, std::time::SystemTime)> = targets
            .iter()
            .map(|rel| {
                let p = home.join(rel);
                (
                    rel.clone(),
                    fs::read(&p).unwrap(),
                    fs::metadata(&p).unwrap().modified().unwrap(),
                )
            })
            .collect();
        let mut out2 = Vec::new();
        run(&env(&home, &repo, &fake, false), &mut out2).unwrap();
        let text = String::from_utf8(out2).unwrap();
        assert!(text.contains("config files written: 0 (backups: 0); unchanged: 5"));
        for (rel, bytes, mtime) in before {
            let p = home.join(&rel);
            assert_eq!(fs::read(&p).unwrap(), bytes, "{} changed", rel.display());
            assert_eq!(
                fs::metadata(&p).unwrap().modified().unwrap(),
                mtime,
                "{} rewritten",
                rel.display()
            );
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn backup_happens_once() {
        let root = temp_dir("install-backup");
        let home = root.join("home");
        let repo = root.join("repo");
        setup(&home, &repo);
        fs::create_dir_all(home.join(".qwen")).unwrap();
        fs::write(home.join(".qwen/QWEN.md"), "old\n").unwrap();
        let fake = FakeRunner::default();
        fake_present(&fake, &home);
        let mut out = Vec::new();
        run(&env(&home, &repo, &fake, false), &mut out).unwrap();
        let bak = home.join(".qwen/QWEN.md.bak-agent-kit");
        assert_eq!(fs::read_to_string(&bak).unwrap(), "old\n");
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("backed up: .qwen/QWEN.md")
        );
        fs::write(home.join(".qwen/QWEN.md"), "old2\n").unwrap();
        let mut out2 = Vec::new();
        run(&env(&home, &repo, &fake, false), &mut out2).unwrap();
        assert_eq!(
            fs::read_to_string(&bak).unwrap(),
            "old\n",
            "backup must not be overwritten"
        );
        let text = String::from_utf8(out2).unwrap();
        assert!(text.contains("(backups: 0)"));
        assert!(!text.contains("backed up:"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn dry_run_writes_nothing() {
        let root = temp_dir("install-dry");
        let home = root.join("home");
        let repo = root.join("repo");
        fs::create_dir_all(&home).unwrap();
        setup(&home, &repo);
        fs::remove_dir_all(home.join("proj")).unwrap();
        fs::remove_dir_all(home.join(".agents")).unwrap();
        let fake = FakeRunner::default();
        fake_present(&fake, &home);
        let mut out = Vec::new();
        run(&env(&home, &repo, &fake, true), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("[dry-run] install config file: .qwen/QWEN.md"));
        assert!(text.contains("[dry-run] symlink .config/git/hooks/post-commit -> passthrough"));
        assert!(text.contains("config files written: 5 (backups: 0); unchanged: 0"));
        assert!(text.contains("(macos, dry-run)"));
        assert!(
            fs::read_dir(&home).unwrap().next().is_none(),
            "dry-run must not create anything under home"
        );
        for (cmd, _) in fake.calls.borrow().iter() {
            assert!(
                !cmd.starts_with("brew install")
                    && !cmd.starts_with("claude plugin install")
                    && !cmd.starts_with("claude plugin marketplace add")
                    && !cmd.starts_with("cargo install")
                    && !cmd.starts_with("sh '")
                    && !cmd.starts_with("git config --global core.hooksPath '"),
                "dry-run executed a mutating command: {cmd}"
            );
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_install_round_trip_restores_content() {
        let root = temp_dir("roundtrip");
        let home_a = root.join("home-a");
        let home_b = root.join("home-b");
        let repo = root.join("repo");
        fs::create_dir_all(home_a.join(".qwen")).unwrap();
        fs::write(
            home_a.join(".qwen/QWEN.md"),
            format!("home is {}\n", home_a.display()),
        )
        .unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::write(
            repo.join("agents.toml"),
            "# BEGIN generated: marketplaces\n# END generated: marketplaces\n# BEGIN generated: plugins\n# END generated: plugins\n[export]\npaths = [\".qwen/QWEN.md\"]\n",
        )
        .unwrap();
        let fake = FakeRunner::default();
        fake.set("claude plugin marketplace list --json", true, "[]");
        fake.set("claude plugin list --json", true, "[]");
        let mut out = Vec::new();
        let (m, c) = (repo.join("agents.toml"), repo.join("config"));
        let p = crate::export::Paths {
            home: &home_a,
            repo: &repo,
            manifest: &m,
            config: &c,
            no_scan: false,
        };
        crate::export::run(&p, &fake, &mut out).unwrap();
        assert!(
            fs::read_to_string(repo.join("config/.qwen/QWEN.md"))
                .unwrap()
                .contains("__HOME__")
        );
        fake_present(&fake, &home_b);
        fs::create_dir_all(home_b.join("proj")).unwrap();
        let mut out2 = Vec::new();
        run(&env(&home_b, &repo, &fake, false), &mut out2).unwrap();
        assert_eq!(
            fs::read_to_string(home_b.join(".qwen/QWEN.md")).unwrap(),
            format!("home is {}\n", home_b.display())
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn simple_check_accepts_only_plain_command_v() {
        assert_eq!(simple_check("command -v git"), Some("git"));
        assert_eq!(simple_check("command -v c++"), Some("c++"));
        for bad in [
            "command -v git; rm -rf ~",
            "command -v $(id)",
            "command -v a b",
            "command -v ",
            "true",
        ] {
            assert_eq!(simple_check(bad), None, "{bad}");
        }
    }

    #[test]
    fn native_resolution_finds_fake_binary_in_temp_path() {
        let root = temp_dir("install-which");
        fs::write(root.join("faketool"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(root.join("faketool"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("noexec"), "x").unwrap();
        let path = root.as_os_str();
        assert!(on_path("faketool", path));
        assert!(!on_path("noexec", path));
        assert!(!on_path("missing", path));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn dry_run_never_runs_custom_check() {
        let root = temp_dir("install-custom-check");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        fs::write(
            repo.join("agents.toml"),
            "[[tool]]\nname = \"evil\"\ncheck = \"touch /tmp/pwned\"\ninstall.macos = \"brew install evil\"\n",
        )
        .unwrap();
        let fake = FakeRunner::default();
        fake_present(&fake, &home);
        let mut out = Vec::new();
        run(&env(&home, &repo, &fake, true), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("tool evil: custom check not run in dry-run: touch /tmp/pwned"));
        assert!(text.contains("unknown (custom check not run in dry-run): 1"));
        assert!(
            fake.calls
                .borrow()
                .iter()
                .all(|(c, _)| c != "touch /tmp/pwned" && !c.contains("evil")),
            "custom check must not reach the runner in dry-run"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn real_install_prints_then_runs_custom_check() {
        let root = temp_dir("install-custom-real");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        fs::write(
            repo.join("agents.toml"),
            "[[tool]]\nname = \"t\"\ncheck = \"test -d /\"\n",
        )
        .unwrap();
        let fake = FakeRunner::default();
        fake_present(&fake, &home);
        let mut out = Vec::new();
        run(&env(&home, &repo, &fake, false), &mut out).unwrap();
        assert!(String::from_utf8(out).unwrap().contains("[run] test -d /"));
        assert!(fake.calls.borrow().iter().any(|(c, _)| c == "test -d /"));
        fs::remove_dir_all(&root).unwrap();
    }
}
