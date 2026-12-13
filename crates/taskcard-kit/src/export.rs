//! Snapshot this machine's agent config into config/ and refresh agents.toml.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::fsutil::{
    SYMLINKS, copy_tree, is_text, prune, relpath, replace_all, shell_quote_path, walk_files,
    workspace_ctx, write_file,
};
use crate::manifest::{self, LiveMarketplace, LivePlugin};
use crate::runner::Runner;

const BEGIN_MP: &str = "# BEGIN generated: marketplaces";
const END_MP: &str = "# END generated: marketplaces";
const BEGIN_PL: &str = "# BEGIN generated: plugins";
const END_PL: &str = "# END generated: plugins";

/// Where export reads and writes: `repo` is the cwd for commands and the gitleaks report.
#[derive(Debug)]
pub struct Paths<'a> {
    pub home: &'a Path,
    pub repo: &'a Path,
    pub manifest: &'a Path,
    pub config: &'a Path,
    /// Skip the gitleaks scan (explicit opt-out; the default fails closed).
    pub no_scan: bool,
}

/// Run the full export: copy, prune, placeholder, regenerate, secret-scan.
pub fn run(p: &Paths<'_>, runner: &dyn Runner, out: &mut impl Write) -> Result<()> {
    let Paths {
        home,
        repo,
        manifest,
        config,
        no_scan,
    } = *p;
    let cfg = manifest::load(manifest)?.export.with_context(|| {
        format!(
            "{}: missing [export] table (add `paths = [...]`, home-relative)",
            manifest.display()
        )
    })?;
    if cfg.paths.is_empty() {
        bail!("{}: [export].paths is empty", manifest.display());
    }
    // Fail closed before touching config/.
    if !no_scan && !runner.run("command -v gitleaks", repo)?.success {
        bail!(
            "gitleaks not found: install it (https://github.com/gitleaks/gitleaks) or rerun with --no-scan to export without a secret scan"
        );
    }
    if fs::symlink_metadata(config).is_ok() {
        fs::remove_dir_all(config)?;
    }
    fs::create_dir_all(config)?;
    for p in &cfg.paths {
        let rel = Path::new(p);
        if rel.is_absolute() || rel.components().any(|c| matches!(c, Component::ParentDir)) {
            bail!("[export].paths: must be home-relative without `..`: {p}");
        }
        let src = home.join(p);
        if !src.exists() {
            writeln!(out, "skip (missing on this machine): {p}")?;
            continue;
        }
        let dst = config.join(p);
        fs::create_dir_all(dst.parent().expect("joined path has a parent"))?;
        copy_tree(&src, &dst)?;
    }
    prune(config, &cfg.never)?;
    substitute_home(config, home)?;
    record_symlinks(config, home)?;
    regenerate(home, manifest, cfg.workspace.as_deref(), runner, out)?;
    scan(repo, config, no_scan, runner, out)?;
    let n = walk_files(config)?
        .iter()
        .filter(|rel| rel.as_path() != Path::new(SYMLINKS))
        .filter(|rel| fs::symlink_metadata(config.join(rel)).is_ok_and(|md| md.is_file()))
        .count();
    writeln!(out, "export done: {n} files in {}", config.display())?;
    Ok(())
}

/// Replace the literal home path with __HOME__ in text files; skip binaries and symlinks.
fn substitute_home(config: &Path, home: &Path) -> Result<()> {
    let home_str = home.to_string_lossy();
    for rel in walk_files(config)? {
        let path = config.join(&rel);
        let md = fs::symlink_metadata(&path)?;
        if !md.is_file() {
            continue;
        }
        let bytes = fs::read(&path)?;
        if !is_text(&bytes) {
            continue;
        }
        let replaced = replace_all(&bytes, &home_str, "__HOME__");
        if replaced != bytes {
            write_file(&path, &replaced)?;
        }
    }
    Ok(())
}

/// Move every symlink into config/.symlinks (targets under $HOME stored as __HOME__/...) and delete the link:
/// the repo then holds no symlinks (scanners choke on them) and no absolute home path.
fn record_symlinks(config: &Path, home: &Path) -> Result<()> {
    let mut lines = Vec::new();
    for rel in walk_files(config)? {
        let path = config.join(&rel);
        if !fs::symlink_metadata(&path)?.file_type().is_symlink() {
            continue;
        }
        let link = fs::read_link(&path)?;
        let target = link
            .strip_prefix(home)
            .map_or_else(|_| link.clone(), |rest| Path::new("__HOME__").join(rest));
        lines.push(format!("{}\t{}", rel.display(), target.display()));
        fs::remove_file(&path)?;
    }
    if !lines.is_empty() {
        lines.sort();
        write_file(
            &config.join(SYMLINKS),
            format!("{}\n", lines.join("\n")).as_bytes(),
        )?;
    }
    Ok(())
}

/// Regenerate the marketplace/plugin blocks of agents.toml from the live Claude state.
fn regenerate(
    home: &Path,
    manifest: &Path,
    workspace: Option<&str>,
    runner: &dyn Runner,
    out: &mut impl Write,
) -> Result<()> {
    let ctx = workspace_ctx(home, workspace);
    let mp = runner.run("claude plugin marketplace list --json", &ctx)?;
    if !mp.success {
        bail!("claude plugin marketplace list --json failed");
    }
    let marketplaces: Vec<LiveMarketplace> =
        serde_json::from_str(&mp.stdout).context("parse marketplace list JSON")?;
    let mut mlines = vec![BEGIN_MP.to_string()];
    for m in &marketplaces {
        let mut src = if m.source == "github" {
            m.repo.clone().unwrap_or_default()
        } else {
            m.url.clone().unwrap_or_default()
        };
        if let Some(r) = m.reference.as_ref().filter(|r| !r.is_empty()) {
            src.push('@');
            src.push_str(r);
        }
        mlines.push("[[marketplace]]".to_string());
        mlines.push(format!("name = {}", toml_str(&m.name)));
        mlines.push(format!("source = {}", toml_str(&src)));
        mlines.push(String::new());
    }
    mlines.push(END_MP.to_string());

    let pl = runner.run("claude plugin list --json", &ctx)?;
    if !pl.success {
        bail!("claude plugin list --json failed");
    }
    let plugins: Vec<LivePlugin> =
        serde_json::from_str(&pl.stdout).context("parse plugin list JSON")?;
    let mut plines = vec![BEGIN_PL.to_string()];
    let mut seen = BTreeSet::new();
    let mut n_plugins = 0;
    for p in &plugins {
        if p.id.ends_with("@builtin") {
            continue;
        }
        let proj = p.project_path.clone().unwrap_or_default();
        if !seen.insert((p.id.clone(), p.scope.clone(), proj.clone())) {
            continue;
        }
        n_plugins += 1;
        plines.push("[[plugin]]".to_string());
        plines.push(format!("id = {}", toml_str(&p.id)));
        plines.push(format!("scope = {}", toml_str(&p.scope)));
        plines.push(format!("enabled = {}", p.enabled));
        if (p.scope == "project" || p.scope == "local") && !proj.is_empty() {
            plines.push(format!(
                "project = {}",
                toml_str(&relpath(Path::new(&proj), home))
            ));
        }
        plines.push(String::new());
    }
    plines.push(END_PL.to_string());

    let mut text = fs::read_to_string(manifest).context("read manifest")?;
    for (begin, end, block) in [(BEGIN_MP, END_MP, &mlines), (BEGIN_PL, END_PL, &plines)] {
        text = replace_block(&text, begin, end, block)?;
    }
    fs::write(manifest, text)?;
    writeln!(
        out,
        "agents.toml: regenerated {} marketplaces, {n_plugins} plugins",
        marketplaces.len()
    )?;
    Ok(())
}

/// A TOML basic string with every special character escaped.
fn toml_str(v: &str) -> String {
    toml::Value::String(v.to_string()).to_string()
}

/// Replace the first begin..=end marker span with the generated block.
fn replace_block(text: &str, begin: &str, end: &str, block: &[String]) -> Result<String> {
    let start = text
        .find(begin)
        .with_context(|| format!("agents.toml: missing marker {begin}"))?;
    let stop = text[start..]
        .find(end)
        .map(|i| start + i + end.len())
        .with_context(|| format!("agents.toml: missing marker {begin}"))?;
    Ok(format!(
        "{}{}{}",
        &text[..start],
        block.join("\n"),
        &text[stop..]
    ))
}

/// Secret scan; on findings remove the offending files from config/ and rescan.
fn scan(
    repo: &Path,
    config: &Path,
    no_scan: bool,
    runner: &dyn Runner,
    out: &mut impl Write,
) -> Result<()> {
    if no_scan {
        writeln!(out, "warning: secret scan disabled (--no-scan)")?;
        return Ok(());
    }

    let report = repo.join(".gitleaks-report.json");
    let cmd = format!(
        "gitleaks dir {} --no-banner --report-format json --report-path {}",
        shell_quote_path(config),
        shell_quote_path(&report)
    );
    let first = runner.run(&cmd, repo)?;
    let result = scan_outcome(repo, config, &report, first.success, runner, out);
    let _ = fs::remove_file(&report);
    result
}

fn scan_outcome(
    repo: &Path,
    config: &Path,
    report: &Path,
    clean: bool,
    runner: &dyn Runner,
    out: &mut impl Write,
) -> Result<()> {
    if clean {
        writeln!(out, "gitleaks: config is clean")?;
        return Ok(());
    }
    writeln!(
        out,
        "gitleaks: findings detected — removing offending files from config"
    )?;
    let text = fs::read_to_string(report).context("read gitleaks report")?;
    let findings: Vec<Finding> = serde_json::from_str(&text).context("parse gitleaks report")?;
    let config_canon = config.canonicalize()?;
    let mut removed = BTreeSet::new();
    for f in findings {
        let mut cand = if Path::new(&f.file).is_absolute() {
            PathBuf::from(&f.file)
        } else {
            repo.join(&f.file)
        };
        if !cand.is_file() {
            cand = config.join(&f.file);
        }
        if !cand.is_file() {
            continue;
        }
        let Ok(canon) = cand.canonicalize() else {
            continue;
        };
        if !canon.starts_with(&config_canon) {
            continue;
        }
        fs::remove_file(&cand)?;
        if let Ok(rel) = canon.strip_prefix(&config_canon) {
            removed.insert(rel.to_string_lossy().into_owned());
        }
    }
    if removed.is_empty() {
        bail!("gitleaks reported findings but no removable file was identified; inspect manually");
    }
    for r in &removed {
        writeln!(
            out,
            "removed (secret found by gitleaks): {}",
            config.join(r).display()
        )?;
    }
    let rescan = runner.run(
        &format!("gitleaks dir {} --no-banner", shell_quote_path(config)),
        repo,
    )?;
    if !rescan.success {
        bail!("gitleaks still reports findings after removal");
    }
    writeln!(out, "gitleaks: config is clean after removal")?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct Finding {
    #[serde(rename = "File", default)]
    file: String,
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::{Paths, run};
    use crate::fsutil::shell_quote_path;
    use crate::runner::tests::FakeRunner;
    use crate::testutil::temp_dir;

    const MANIFEST: &str = "# kit\n# BEGIN generated: marketplaces\n# END generated: marketplaces\n\n# BEGIN generated: plugins\n# END generated: plugins\n\n[export]\npaths = [\".qwen/QWEN.md\", \".qwen/api_token.md\", \".config/git/hooks\", \".claude/skills/plan-with-team\", \"gone/missing\"]\nworkspace = \"proj\"\n";

    fn paths<'a>(
        home: &'a Path,
        repo: &'a Path,
        manifest: &'a Path,
        config: &'a Path,
    ) -> Paths<'a> {
        Paths {
            home,
            repo,
            manifest,
            config,
            no_scan: false,
        }
    }

    fn go(home: &Path, repo: &Path, fake: &FakeRunner, out: &mut Vec<u8>) -> anyhow::Result<()> {
        let (m, c) = (repo.join("agents.toml"), repo.join("config"));
        run(&paths(home, repo, &m, &c), fake, out)
    }

    fn setup(home: &Path, repo: &Path) {
        fs::create_dir_all(home.join(".qwen")).unwrap();
        fs::write(
            home.join(".qwen/QWEN.md"),
            format!("home is {}\n", home.display()),
        )
        .unwrap();
        fs::write(home.join(".qwen/api_token.md"), "secret-ish").unwrap();
        fs::create_dir_all(home.join(".config/git/hooks")).unwrap();
        let hook = home.join(".config/git/hooks/pre-push");
        fs::write(&hook, format!("#!/bin/sh\n# {}\n", home.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(home.join(".claude/skills")).unwrap();
        let target = home.join("skill-target");
        fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, home.join(".claude/skills/plan-with-team")).unwrap();
        fs::create_dir_all(repo).unwrap();
        fs::write(repo.join("agents.toml"), MANIFEST).unwrap();
    }

    fn fake_claude(fake: &FakeRunner, home: &Path) {
        fake.set(
            "claude plugin marketplace list --json",
            true,
            r#"[{"name":"m1","source":"github","repo":"o/r","ref":"v1"},{"name":"m2","source":"url","url":"https://x/y.git"}]"#,
        );
        let proj = home.join("proj");
        fake.set(
            "claude plugin list --json",
            true,
            &format!(
                r#"[{{"id":"x@builtin","scope":"user","enabled":true}},{{"id":"p1@m1","scope":"project","enabled":false,"projectPath":"{}"}},{{"id":"p1@m1","scope":"project","enabled":false,"projectPath":"{}"}}]"#,
                proj.display(),
                proj.display()
            ),
        );
    }

    #[test]
    fn export_snapshots_prunes_and_regenerates() {
        let root = temp_dir("export");
        let home = root.join("home");
        let repo = root.join("repo");
        setup(&home, &repo);
        let fake = FakeRunner::default();
        fake_claude(&fake, &home);
        let mut out = Vec::new();
        go(&home, &repo, &fake, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();

        let qwen = fs::read_to_string(repo.join("config/.qwen/QWEN.md")).unwrap();
        assert_eq!(qwen, "home is __HOME__\n");
        assert!(!repo.join("config/.qwen/api_token.md").exists());
        let hook = repo.join("config/.config/git/hooks/pre-push");
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(fs::read_to_string(&hook).unwrap().contains("__HOME__"));
        let link = repo.join("config/.claude/skills/plan-with-team");
        assert!(
            fs::symlink_metadata(&link).is_err(),
            "symlinks are listed, not committed"
        );
        let list = fs::read_to_string(repo.join("config/.symlinks")).unwrap();
        assert!(list.contains(".claude/skills/plan-with-team\t__HOME__/skill-target\n"));

        let manifest = fs::read_to_string(repo.join("agents.toml")).unwrap();
        assert!(manifest.contains("source = \"o/r@v1\""));
        assert!(manifest.contains("source = \"https://x/y.git\""));
        assert!(manifest.contains("id = \"p1@m1\""));
        assert!(manifest.contains("enabled = false"));
        assert!(manifest.contains("project = \"proj\""));
        assert!(!manifest.contains("@builtin"));
        assert_eq!(
            manifest.matches("id = \"p1@m1\"").count(),
            1,
            "dedup by id/scope/project"
        );
        assert!(text.contains("agents.toml: regenerated 2 marketplaces, 1 plugins"));
        assert!(text.contains("gitleaks: config is clean"));
        assert!(text.contains("export done: 2 files in "));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_removes_gitleaks_offenders_and_rescans() {
        let root = temp_dir("gitleaks");
        let home = root.join("home");
        let repo = root.join("repo");
        setup(&home, &repo);
        let fake = FakeRunner::default();
        fake_claude(&fake, &home);
        let config = repo.join("config");
        let report = repo.join(".gitleaks-report.json");
        let scan_cmd = format!(
            "gitleaks dir {} --no-banner --report-format json --report-path {}",
            shell_quote_path(&config),
            shell_quote_path(&report)
        );
        fake.set(&scan_cmd, false, "");
        fake.set(
            &format!("gitleaks dir {} --no-banner", shell_quote_path(&config)),
            true,
            "",
        );
        fs::write(&report, r#"[{"File":"config/.qwen/QWEN.md"}]"#).unwrap();
        let mut out = Vec::new();
        go(&home, &repo, &fake, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!repo.join("config/.qwen/QWEN.md").exists());
        assert!(text.contains("removed (secret found by gitleaks): "));
        assert!(text.contains("gitleaks: config is clean after removal"));
        assert!(!report.exists(), "report is cleaned up");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_fails_when_findings_have_no_removable_file() {
        let root = temp_dir("gitleaks-none");
        let home = root.join("home");
        let repo = root.join("repo");
        setup(&home, &repo);
        let fake = FakeRunner::default();
        fake_claude(&fake, &home);
        let config = repo.join("config");
        let report = repo.join(".gitleaks-report.json");
        let scan_cmd = format!(
            "gitleaks dir {} --no-banner --report-format json --report-path {}",
            shell_quote_path(&config),
            shell_quote_path(&report)
        );
        fake.set(&scan_cmd, false, "");
        fs::write(&report, r#"[{"File":"/elsewhere/secret.txt"}]"#).unwrap();
        let mut out = Vec::new();
        let err = go(&home, &repo, &fake, &mut out).unwrap_err();
        assert!(err.to_string().contains("no removable file was identified"));
        assert!(!report.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_without_export_table_errors_clearly() {
        let root = temp_dir("no-export");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        fs::write(
            repo.join("agents.toml"),
            "[[tool]]\nname = \"t\"\ncheck = \"true\"\n",
        )
        .unwrap();
        let fake = FakeRunner::default();
        let err = go(&home, &repo, &fake, &mut Vec::new()).unwrap_err();
        assert!(err.to_string().contains("missing [export] table"), "{err}");
        assert!(!repo.join("config").exists(), "nothing is touched on error");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_honours_manifest_config_flags_and_extra_never() {
        let root = temp_dir("custom-paths");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        fs::write(home.join(".qwen/QWEN.md.pem"), "x").unwrap();
        let alt = root.join("alt.toml");
        fs::write(
            &alt,
            MANIFEST
                .replace("[export]", "[export]\nnever = [\"*.pem\"]")
                .replace("\"gone/missing\"", "\".qwen\""),
        )
        .unwrap();
        let cfg = root.join("out-config");
        let fake = FakeRunner::default();
        fake_claude(&fake, &home);
        let mut out = Vec::new();
        run(&paths(&home, &repo, &alt, &cfg), &fake, &mut out).unwrap();
        assert!(cfg.join(".qwen/QWEN.md").is_file());
        assert!(
            !cfg.join(".qwen/QWEN.md.pem").exists(),
            "extra never pattern applies"
        );
        assert!(
            !repo.join("config").exists(),
            "default config dir is not used"
        );
        assert!(fs::read_to_string(&alt).unwrap().contains("id = \"p1@m1\""));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_fails_closed_without_gitleaks() {
        let root = temp_dir("no-gitleaks");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        fs::create_dir_all(repo.join("config")).unwrap();
        fs::write(repo.join("config/keep"), "x").unwrap();
        let fake = FakeRunner::default();
        fake_claude(&fake, &home);
        fake.set("command -v gitleaks", false, "");
        let err = go(&home, &repo, &fake, &mut Vec::new()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "gitleaks not found: install it (https://github.com/gitleaks/gitleaks) or rerun with --no-scan to export without a secret scan"
        );
        assert!(repo.join("config/keep").exists(), "nothing removed");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_no_scan_warns_and_continues() {
        let root = temp_dir("no-scan");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        let fake = FakeRunner::default();
        fake_claude(&fake, &home);
        fake.set("command -v gitleaks", false, "");
        let (m, c) = (repo.join("agents.toml"), repo.join("config"));
        let mut p = paths(&home, &repo, &m, &c);
        p.no_scan = true;
        let mut out = Vec::new();
        run(&p, &fake, &mut out).unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("warning: secret scan disabled (--no-scan)")
        );
        assert!(
            fake.calls
                .borrow()
                .iter()
                .all(|(c, _)| !c.starts_with("gitleaks dir"))
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_rejects_unsafe_paths() {
        let root = temp_dir("unsafe-path");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        fs::write(
            repo.join("agents.toml"),
            format!("{MANIFEST}\n").replace("\"gone/missing\"", "\"../etc\""),
        )
        .unwrap();
        let fake = FakeRunner::default();
        let err = go(&home, &repo, &fake, &mut Vec::new()).unwrap_err();
        assert!(err.to_string().contains("home-relative"), "{err}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn symlinks_move_to_list_with_home_placeholder() {
        let home = crate::testutil::temp_dir("home-link");
        let config = home.join("repo/config");
        fs::create_dir_all(config.join("a")).unwrap();
        std::os::unix::fs::symlink(home.join("proj/x"), config.join("a/abs")).unwrap();
        std::os::unix::fs::symlink("passthrough", config.join("a/rel")).unwrap();
        super::record_symlinks(&config, &home).unwrap();
        assert!(fs::symlink_metadata(config.join("a/abs")).is_err());
        assert!(fs::symlink_metadata(config.join("a/rel")).is_err());
        let list = fs::read_to_string(config.join(".symlinks")).unwrap();
        assert_eq!(list, "a/abs\t__HOME__/proj/x\na/rel\tpassthrough\n");
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn hostile_values_are_escaped_and_round_trip() {
        let root = temp_dir("toml-escape");
        let (home, repo) = (root.join("home"), root.join("repo"));
        setup(&home, &repo);
        let evil = "a\"b\\c\nd = \"x\"";
        let fake = FakeRunner::default();
        fake.set(
            "claude plugin marketplace list --json",
            true,
            &serde_json::json!([{"name": evil, "source": "url", "url": evil}]).to_string(),
        );
        fake.set(
            "claude plugin list --json",
            true,
            &serde_json::json!([{"id": evil, "scope": "user", "enabled": true}]).to_string(),
        );
        go(&home, &repo, &fake, &mut Vec::new()).unwrap();
        let m = crate::manifest::load(&repo.join("agents.toml")).unwrap();
        assert_eq!(m.marketplace.len(), 1);
        assert_eq!(m.marketplace[0].name, evil);
        assert_eq!(m.marketplace[0].source, evil);
        assert_eq!(m.plugin.len(), 1);
        assert_eq!(m.plugin[0].id, evil);
        fs::remove_dir_all(&root).unwrap();
    }
}
