//! Lean task cards for multi-agent work: one short card per worker, shared facts per run.
//!
//! Cards live in `$TASKCARD_HOME` (or `~/.agents/context`) under `<run>/<task>.md`.
//! Each run has an append-only `facts.md` that every worker reads and extends.

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

mod completions;
mod init;
mod skill;

use anyhow::{Context, Result, bail};

const USAGE: &str = "\
taskcard - lean task cards for multi-agent work

Usage:
  taskcard new <run> <task> [--from <file|->]  Create a card from the template (or a body); print its path
  taskcard show <run> <task>                   Print facts.md then the card (what a worker reads)
  taskcard lint <run> <task> | <file>          Fail (exit 1) on >120 lines, missing sections, secret-like lines
  taskcard fact <run> \"<text>\"                 Append \"- <UTC date> <text>\" to facts.md (one line, max 300 chars)
  taskcard path <run> <task>                   Print the card path
  taskcard list [<run>]                        List runs, or the cards in a run
  taskcard init [--global] [--dry-run] [--agents a,b|all]
                                               Add the usage block to agent rule files (idempotent)
  taskcard where                               Print the card root directory
  taskcard migrate --to-vault [--dry-run]      Copy ~/.agents/context cards into the Obsidian vault (never deletes)
  taskcard skill import <dir>...               Import <dir>/<name>/SKILL.md as plain-text skill cards
  taskcard skill list                          Print the skill index (one line per skill)
  taskcard skill show <name>                   Print one skill card
  taskcard cheatsheet                          Print a compact cheatsheet
  taskcard completions <zsh|bash|fish>         Print a shell completion script

Cards live in $TASKCARD_HOME, else <vault>/taskcard (vault = $TASKCARD_VAULT or
~/Workspace/Obsidian/AgentMemory, a real directory), else ~/.agents/context/<run>/<task>.md.
Run and task names must match [a-z0-9-]{1,64}.
";

const MAX_LINES: usize = 120;
const MAX_FACT_CHARS: usize = 300;
const SECTIONS: [&str; 6] = [
    "## Goal",
    "## Files",
    "## Context",
    "## Decisions",
    "## Constraints",
    "## Done when",
];

#[derive(Debug)]
enum Command {
    New {
        run: String,
        task: String,
        from: Option<String>,
    },
    Show {
        run: String,
        task: String,
    },
    Lint {
        target: LintTarget,
    },
    Fact {
        run: String,
        text: String,
    },
    Path {
        run: String,
        task: String,
    },
    List {
        run: Option<String>,
    },
    Init {
        global: bool,
        dry: bool,
        agents: Vec<String>,
    },
    Where,
    Migrate {
        dry: bool,
    },
    Cheatsheet,
    Completions(String),
    Skill(SkillCmd),
}

#[derive(Debug)]
enum SkillCmd {
    Import(Vec<String>),
    List,
    Show(String),
}

#[derive(Debug)]
enum LintTarget {
    Card(String, String),
    File(String),
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match parse(&args) {
        Ok(None) => {
            print!("{USAGE}\n{}", completions::CHEATSHEET);
            ExitCode::SUCCESS
        }
        Ok(Some(cmd)) => match run(cmd) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("error: {e:#}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("error: {e}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[allow(clippy::too_many_lines, reason = "flat command table")]
fn parse(args: &[String]) -> Result<Option<Command>> {
    let Some(first) = args.first() else {
        return Ok(None);
    };
    let rest = &args[1..];
    match first.as_str() {
        "help" | "--help" | "-h" => Ok(None),
        "cheatsheet" if rest.is_empty() => Ok(Some(Command::Cheatsheet)),
        "where" if rest.is_empty() => Ok(Some(Command::Where)),
        "migrate" => match rest {
            [a] if a == "--to-vault" => Ok(Some(Command::Migrate { dry: false })),
            [a, b]
                if (a == "--to-vault" && b == "--dry-run")
                    || (a == "--dry-run" && b == "--to-vault") =>
            {
                Ok(Some(Command::Migrate { dry: true }))
            }
            _ => bail!("usage: taskcard migrate --to-vault [--dry-run]"),
        },
        "skill" => match rest {
            [c, dirs @ ..] if c == "import" && !dirs.is_empty() => {
                Ok(Some(Command::Skill(SkillCmd::Import(dirs.to_vec()))))
            }
            [c] if c == "list" => Ok(Some(Command::Skill(SkillCmd::List))),
            [c, n] if c == "show" => Ok(Some(Command::Skill(SkillCmd::Show(n.clone())))),
            _ => bail!("usage: taskcard skill import <dir>... | list | show <name>"),
        },
        "completions" => match rest {
            [shell] => Ok(Some(Command::Completions(shell.clone()))),
            _ => bail!("usage: taskcard completions <zsh|bash|fish>"),
        },
        "init" => {
            const USAGE: &str = "usage: taskcard init [--global] [--dry-run] [--agents a,b|all]";
            let (mut global, mut dry, mut agents) = (false, false, Vec::new());
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--global" => global = true,
                    "--dry-run" => dry = true,
                    "--agents" => {
                        let Some(list) = it.next() else { bail!(USAGE) };
                        agents = init::parse_agents(list)?;
                    }
                    other => match other.strip_prefix("--agents=") {
                        Some(list) => agents = init::parse_agents(list)?,
                        None => bail!(USAGE),
                    },
                }
            }
            Ok(Some(Command::Init {
                global,
                dry,
                agents,
            }))
        }
        "new" => {
            let mut from = None;
            let mut pos = Vec::new();
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == "--from" {
                    let Some(value) = rest.get(i + 1) else {
                        bail!("--from needs a file path or -");
                    };
                    from = Some(value.clone());
                    i += 2;
                } else {
                    pos.push(rest[i].clone());
                    i += 1;
                }
            }
            let [run, task] = pos.as_slice() else {
                bail!("usage: taskcard new <run> <task> [--from <file|->]");
            };
            Ok(Some(Command::New {
                run: run.clone(),
                task: task.clone(),
                from,
            }))
        }
        "show" => {
            let (run, task) = pair(rest, "show <run> <task>")?;
            Ok(Some(Command::Show {
                run: run.to_owned(),
                task: task.to_owned(),
            }))
        }
        "lint" => match rest {
            [run, task] => Ok(Some(Command::Lint {
                target: LintTarget::Card(run.clone(), task.clone()),
            })),
            [file] => Ok(Some(Command::Lint {
                target: LintTarget::File(file.clone()),
            })),
            _ => bail!("usage: taskcard lint <run> <task> OR taskcard lint <file>"),
        },
        "fact" => {
            let (run, text) = pair(rest, "fact <run> \"<text>\"")?;
            Ok(Some(Command::Fact {
                run: run.to_owned(),
                text: text.to_owned(),
            }))
        }
        "path" => {
            let (run, task) = pair(rest, "path <run> <task>")?;
            Ok(Some(Command::Path {
                run: run.to_owned(),
                task: task.to_owned(),
            }))
        }
        "list" => match rest {
            [] => Ok(Some(Command::List { run: None })),
            [run] => Ok(Some(Command::List {
                run: Some(run.clone()),
            })),
            _ => bail!("usage: taskcard list [<run>]"),
        },
        other => bail!("unknown command {other:?}"),
    }
}

fn pair<'a>(rest: &'a [String], usage: &str) -> Result<(&'a str, &'a str)> {
    match rest {
        [a, b] => Ok((a, b)),
        _ => bail!("usage: taskcard {usage}"),
    }
}

#[allow(clippy::too_many_lines, reason = "flat command dispatch")]
fn run(cmd: Command) -> Result<ExitCode> {
    match &cmd {
        Command::Cheatsheet => {
            print!("{}", completions::CHEATSHEET);
            return Ok(ExitCode::SUCCESS);
        }
        Command::Completions(shell) => {
            print!("{}", completions::script(shell)?);
            return Ok(ExitCode::SUCCESS);
        }
        Command::Skill(sc) => {
            let home = env::var("HOME").ok().filter(|s| !s.is_empty());
            let vault = env::var("TASKCARD_VAULT").ok().filter(|s| !s.is_empty());
            let dir = skill::skills_dir(vault.as_deref(), home.as_deref())?;
            match sc {
                SkillCmd::Import(dirs) => {
                    let bad = skill::import(dirs, &dir, &mut io::stdout().lock())?;
                    return Ok(if bad == 0 {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    });
                }
                SkillCmd::List => print!("{}", skill::list(&dir)?),
                SkillCmd::Show(n) => print!("{}", skill::show(&dir, n)?),
            }
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }
    if let Command::Init {
        global,
        dry,
        agents,
    } = cmd
    {
        let home = env::var("HOME").unwrap_or_default();
        let cwd = env::current_dir().context("current dir")?;
        let refused = init::run(
            &cwd,
            Path::new(&home),
            global,
            dry,
            &agents,
            &mut io::stdout().lock(),
        )?;
        return Ok(if refused == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let root = root_dir(
        env::var("TASKCARD_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .as_deref(),
        env::var("TASKCARD_VAULT")
            .ok()
            .filter(|s| !s.is_empty())
            .as_deref(),
        env::var("HOME").ok().filter(|s| !s.is_empty()).as_deref(),
    )?;
    match cmd {
        Command::Where => println!("{}", root.display()),
        Command::Migrate { dry } => {
            let home = env::var("HOME").unwrap_or_default();
            if home.is_empty() {
                bail!("HOME is not set");
            }
            let src = Path::new(&home).join(".agents").join("context");
            let vault = vault_dir(
                env::var("TASKCARD_VAULT")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .as_deref(),
                Some(&home),
            )
            .context("no vault: set TASKCARD_VAULT or create ~/Workspace/Obsidian/AgentMemory")?;
            let failed = migrate(&src, &vault.join("taskcard"), dry, &mut io::stdout().lock())?;
            if failed > 0 {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::New { run, task, from } => {
            let path = cmd_new(&root, &run, &task, from.as_deref())?;
            println!("{}", path.display());
        }
        Command::Show { run, task } => {
            print!("{}", show_text(&root, &run, &task)?);
        }
        Command::Lint { target } => {
            let path = match target {
                LintTarget::Card(run, task) => card_path(&root, &run, &task)?,
                LintTarget::File(file) => PathBuf::from(file),
            };
            let text =
                fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
            let issues = lint_issues(&text);
            if issues.is_empty() {
                println!("ok: {} passes lint", path.display());
            } else {
                for issue in &issues {
                    eprintln!("{}: {issue}", path.display());
                }
                return Ok(ExitCode::from(1));
            }
        }
        Command::Fact { run, text } => {
            let line = cmd_fact(&root, &run, &text)?;
            println!("{line}");
        }
        Command::Path { run, task } => {
            println!("{}", card_path(&root, &run, &task)?.display());
        }
        Command::Init { .. }
        | Command::Cheatsheet
        | Command::Completions(_)
        | Command::Skill(_) => {
            unreachable!("handled before the card root is resolved")
        }
        Command::List { run } => {
            for name in list_names(&root, run.as_deref())? {
                println!("{name}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn root_dir(
    taskcard_home: Option<&str>,
    vault_env: Option<&str>,
    home: Option<&str>,
) -> Result<PathBuf> {
    if let Some(dir) = taskcard_home {
        return Ok(PathBuf::from(dir));
    }
    if let Some(vault) = vault_dir(vault_env, home) {
        let tc = vault.join("taskcard");
        // A symlinked taskcard dir could redirect writes elsewhere: fall back.
        if fs::symlink_metadata(&tc).is_ok_and(|m| m.file_type().is_symlink()) {
            eprintln!(
                "warning: {} is a symlink; using ~/.agents/context",
                tc.display()
            );
        } else if fs::symlink_metadata(tc.join(".taskcard-native")).is_ok_and(|m| m.is_file()) {
            // Only after `migrate`: obsidian-sync mirrors ~/.agents/context into the vault
            // with rsync --delete, so an unmigrated vault dir would lose new cards.
            return Ok(tc);
        }
    }
    let home = home.context("neither TASKCARD_HOME nor HOME is set")?;
    Ok(Path::new(home).join(".agents").join("context"))
}

/// The vault, only when it is a real directory (a symlink is refused).
fn vault_dir(vault_env: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    let vault = match vault_env {
        Some(v) => PathBuf::from(v),
        None => Path::new(home?).join("Workspace/Obsidian/AgentMemory"),
    };
    let md = fs::symlink_metadata(&vault).ok()?;
    (md.is_dir() && !md.file_type().is_symlink()).then_some(vault)
}

/// Copy `src/<run>/*.md` into `dst/<run>/`. Never deletes, never overwrites a newer file,
/// skips symlinks, bad names and files with secret-like lines. Returns the skipped-unsafe count.
#[allow(clippy::too_many_lines, reason = "linear copy loop")]
fn migrate(src: &Path, dst: &Path, dry: bool, out: &mut impl io::Write) -> Result<usize> {
    let mut bad = 0;
    let mut newer = 0;
    let mut copied = 0;
    if fs::symlink_metadata(dst).is_ok_and(|m| m.file_type().is_symlink()) {
        bail!("{} is a symlink; refusing to migrate", dst.display());
    }
    let mut runs: Vec<_> = if let Ok(rd) = fs::read_dir(src) {
        rd.flatten().collect()
    } else {
        writeln!(out, "nothing to migrate: {} not found", src.display())?;
        Vec::new()
    };
    runs.sort_by_key(fs::DirEntry::file_name);
    for run in runs {
        let rname = run.file_name().to_string_lossy().into_owned();
        let Ok(rmd) = fs::symlink_metadata(run.path()) else {
            continue;
        };
        if !valid_name(&rname) || !rmd.is_dir() {
            if rmd.file_type().is_symlink() {
                writeln!(out, "skip symlink {rname}")?;
                bad += 1;
            }
            continue;
        }
        let mut files: Vec<_> = fs::read_dir(run.path())?.flatten().collect();
        files.sort_by_key(fs::DirEntry::file_name);
        for f in files {
            let fname = f.file_name().to_string_lossy().into_owned();
            let Some(stem) = fname.strip_suffix(".md") else {
                continue;
            };
            let label = format!("{rname}/{fname}");
            let md = fs::symlink_metadata(f.path())?;
            if md.file_type().is_symlink() {
                writeln!(out, "skip symlink {label}")?;
                bad += 1;
                continue;
            }
            if !md.is_file() {
                continue;
            }
            if !valid_name(stem) {
                writeln!(out, "skip bad name {label}")?;
                bad += 1;
                continue;
            }
            let Ok(text) = fs::read_to_string(f.path()) else {
                writeln!(out, "skip unreadable {label}")?;
                bad += 1;
                continue;
            };
            if text.lines().any(|l| secret_kind(l).is_some()) {
                writeln!(out, "skip secret-like {label}")?;
                bad += 1;
                continue;
            }
            let target = dst.join(&rname).join(&fname);
            if let Ok(tmd) = fs::symlink_metadata(&target) {
                if tmd.file_type().is_symlink() {
                    writeln!(out, "skip symlink target {label}")?;
                    bad += 1;
                    continue;
                }
                if let (Ok(t), Ok(s)) = (tmd.modified(), md.modified())
                    && t >= s
                {
                    writeln!(out, "skip newer target {label}")?;
                    newer += 1;
                    continue;
                }
            }
            if dry {
                writeln!(out, "would copy {label}")?;
                continue;
            }
            let dir = dst.join(&rname);
            if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
                writeln!(out, "skip symlink target dir {rname}")?;
                bad += 1;
                continue;
            }
            fs::create_dir_all(&dir)?;
            if !fs::canonicalize(&dir)?.starts_with(fs::canonicalize(dst)?) {
                writeln!(out, "skip outside target {rname}")?;
                bad += 1;
                continue;
            }
            init::write_atomic(&target, &text)?;
            copied += 1;
            writeln!(out, "copied {label}")?;
        }
    }
    if !dry {
        fs::create_dir_all(dst)?;
        let marker = dst.join(".taskcard-native");
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
        {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).context("write marker"),
        }
    }
    writeln!(
        out,
        "summary: {copied} copied, {newer} skipped (target newer), {bad} skipped (unsafe)"
    )?;
    Ok(bad)
}

/// `[a-z0-9-]{1,64}` only, so names can never escape the root directory.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn run_dir(root: &Path, run: &str) -> Result<PathBuf> {
    if !valid_name(run) {
        bail!("invalid run name {run:?}: must match [a-z0-9-]{{1,64}}");
    }
    Ok(root.join(run))
}

fn card_path(root: &Path, run: &str, task: &str) -> Result<PathBuf> {
    if !valid_name(task) {
        bail!("invalid task name {task:?}: must match [a-z0-9-]{{1,64}}");
    }
    Ok(run_dir(root, run)?.join(format!("{task}.md")))
}

fn template(run: &str, task: &str) -> String {
    format!(
        "# {run}/{task}

## Goal
One outcome, in one or two sentences.

## Files
path:start-end - why (one line per file the worker may touch)

## Context
Paste `graphify query` output here, trimmed to what matters.

## Decisions
Choices already made for this task; do not re-litigate them.

## Constraints
Hard rules: scope limits, no-go files, gates to run.

## Done when
Binary checks with evidence: command output, a file, or a PR.
"
    )
}

fn cmd_new(root: &Path, run: &str, task: &str, from: Option<&str>) -> Result<PathBuf> {
    let path = card_path(root, run, task)?;
    if path.exists() {
        bail!(
            "card exists: {} (edit it, or delete it first)",
            path.display()
        );
    }
    // Read the body first so a bad --from leaves no empty run directory behind.
    let body = match from {
        None => template(run, task),
        Some("-") => {
            let mut body = String::new();
            io::stdin()
                .read_to_string(&mut body)
                .context("read card body from stdin")?;
            body
        }
        Some(file) => fs::read_to_string(file).with_context(|| format!("read {file}"))?,
    };
    let dir = path.parent().context("card path has no parent directory")?;
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let facts = dir.join("facts.md");
    if !facts.exists() {
        fs::write(&facts, "# Facts\n").with_context(|| format!("create {}", facts.display()))?;
    }
    fs::write(&path, body).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

fn show_text(root: &Path, run: &str, task: &str) -> Result<String> {
    let path = card_path(root, run, task)?;
    let card = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let facts = run_dir(root, run)?.join("facts.md");
    let mut out = String::new();
    if facts.is_file() {
        let facts_text =
            fs::read_to_string(&facts).with_context(|| format!("read {}", facts.display()))?;
        if !facts_text.is_empty() {
            out.push_str(&facts_text);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }
    }
    out.push_str(&card);
    Ok(out)
}

fn lint_issues(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut issues = Vec::new();
    if lines.len() > MAX_LINES {
        issues.push(format!("{} lines (max {MAX_LINES})", lines.len()));
    }
    // Headings inside ``` fences are examples, not sections.
    let mut in_fence = false;
    let outside: Vec<&str> = lines
        .iter()
        .filter(|line| {
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                return false;
            }
            !in_fence
        })
        .copied()
        .collect();
    for section in SECTIONS {
        if !outside.iter().any(|line| is_heading(line, section)) {
            issues.push(format!("missing section {section:?}"));
        }
    }
    for (n, line) in lines.iter().enumerate() {
        if let Some(kind) = secret_kind(line) {
            issues.push(format!("line {}: secret-like content ({kind})", n + 1));
        }
    }
    issues
}

/// A heading matches when the trimmed line is the section, or continues it with whitespace or `:`.
fn is_heading(line: &str, section: &str) -> bool {
    let trimmed = line.trim();
    trimmed == section
        || trimmed
            .strip_prefix(section)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_whitespace() || c == ':'))
}

fn secret_kind(line: &str) -> Option<&'static str> {
    for (needle, kind) in [
        ("ghp_", "GitHub token"),
        ("github_pat_", "GitHub PAT"),
        ("xoxb-", "Slack token"),
        ("xoxp-", "Slack token"),
    ] {
        if line.contains(needle) {
            return Some(kind);
        }
    }
    // "sk-" needs boundaries on both sides so words like "task-card" do not match.
    for (i, _) in line.match_indices("sk-") {
        let before = line[..i].chars().next_back();
        let after = line[i + 3..].chars().next();
        if !before.is_some_and(|c| c.is_ascii_alphanumeric())
            && after.is_some_and(|c| c.is_ascii_alphanumeric())
        {
            return Some("OpenAI-style key");
        }
    }
    for (i, _) in line.match_indices("AKIA") {
        let rest = &line[i + 4..];
        if rest.len() >= 16
            && rest
                .bytes()
                .take(16)
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Some("AWS access key id");
        }
    }
    if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
        return Some("private key block");
    }
    let lower = line.to_lowercase();
    for (i, _) in lower.match_indices("password=") {
        if !lower[i + 9..].trim().is_empty() {
            return Some("password assignment");
        }
    }
    None
}

fn cmd_fact(root: &Path, run: &str, text: &str) -> Result<String> {
    if text.contains('\n') {
        bail!("a fact must be a single line");
    }
    if text.trim().is_empty() {
        bail!("a fact must not be empty");
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before 1970")?
        .as_secs();
    let days = i64::try_from(secs / 86_400).context("date out of range")?;
    let line = format!("- {} {text}", utc_date(days));
    let len = line.chars().count();
    if len > MAX_FACT_CHARS {
        bail!("fact is {len} chars (max {MAX_FACT_CHARS})");
    }
    let dir = run_dir(root, run)?;
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let facts = dir.join("facts.md");
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&facts)
        .with_context(|| format!("open {}", facts.display()))?;
    writeln!(file, "{line}").with_context(|| format!("append {}", facts.display()))?;
    Ok(line)
}

/// UTC calendar date for a day count relative to `1970-01-01`.
///
/// Civil from days algorithm (Howard Hinnant): shift the epoch to `0000-03-01`
/// (`719_468` days) so leap days fall at the end of a 400-year era (`146_097` days).
fn utc_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn list_names(root: &Path, run: Option<&str>) -> Result<Vec<String>> {
    match run {
        None => {
            if !root.exists() {
                return Ok(Vec::new());
            }
            Ok(dir_names(root, true)?
                .into_iter()
                .filter(|name| valid_name(name))
                .collect())
        }
        Some(run) => {
            let dir = run_dir(root, run)?;
            if !dir.is_dir() {
                bail!("no such run: {run}");
            }
            Ok(dir_names(&dir, false)?
                .into_iter()
                .filter(|name| {
                    name != "facts.md"
                        && Path::new(name)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                })
                .map(|name| {
                    let stem = Path::new(&name)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned());
                    stem.unwrap_or(name)
                })
                // Hand-made files in the cards dir must never reach shell completion as-is.
                .filter(|stem| valid_name(stem))
                .collect())
        }
    }
}

/// Sorted entry names in a directory: subdirectories when `want_dirs`, plain files otherwise.
fn dir_names(dir: &Path, want_dirs: bool) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry.with_context(|| format!("read entry in {}", dir.display()))?;
        let is_dir = entry
            .file_type()
            .with_context(|| format!("stat {}", entry.path().display()))?
            .is_dir();
        if is_dir == want_dirs
            && let Some(name) = entry.file_name().to_str()
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    /// Temp dir that removes itself, so failed assertions do not leak scratch dirs.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!("taskcard-{}-{tag}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn names_accept_lowercase_digits_dashes() {
        assert!(valid_name("a"));
        assert!(valid_name("run-1"));
        assert!(valid_name(&"x".repeat(64)));
    }

    #[test]
    fn names_reject_traversal_and_other_shapes() {
        for bad in [
            "",
            &"x".repeat(65),
            "Run",
            "a_b",
            "a.b",
            "../x",
            "a/b",
            "a b",
            "a\\b",
        ] {
            assert!(!valid_name(bad), "accepted {bad:?}");
        }
    }

    #[test]
    fn root_prefers_taskcard_home() {
        assert_eq!(
            root_dir(Some("/tmp/cards"), None, Some("/home/u")).unwrap(),
            PathBuf::from("/tmp/cards")
        );
    }

    #[test]
    fn root_defaults_to_agents_context_under_home() {
        assert_eq!(
            root_dir(None, None, Some("/home/u")).unwrap(),
            PathBuf::from("/home/u/.agents/context")
        );
        assert!(root_dir(None, None, None).is_err());
    }

    #[test]
    fn vault_root_rules() {
        let tmp = Tmp::new("vault");
        let v = tmp.0.join("v");
        fs::create_dir(&v).unwrap();
        let vs = v.to_str();
        // no marker: legacy root even though the vault exists
        assert_eq!(
            root_dir(None, vs, Some("/h")).unwrap(),
            PathBuf::from("/h/.agents/context")
        );
        fs::create_dir(v.join("taskcard")).unwrap();
        fs::write(v.join("taskcard/.taskcard-native"), "").unwrap();
        assert_eq!(root_dir(None, vs, Some("/h")).unwrap(), v.join("taskcard"));
        // TASKCARD_HOME still wins
        assert_eq!(
            root_dir(Some("/x"), vs, Some("/h")).unwrap(),
            PathBuf::from("/x")
        );
        // missing vault: fallback
        let gone = tmp.0.join("gone");
        assert_eq!(
            root_dir(None, gone.to_str(), Some("/h")).unwrap(),
            PathBuf::from("/h/.agents/context")
        );
        // symlinked vault refused
        let link = tmp.0.join("link");
        std::os::unix::fs::symlink(&v, &link).unwrap();
        assert_eq!(
            root_dir(None, link.to_str(), Some("/h")).unwrap(),
            PathBuf::from("/h/.agents/context")
        );
    }

    #[test]
    fn migrate_refuses_symlinked_dst_and_planted_tmp() {
        let tmp = Tmp::new("migrate2");
        let (src, real, dst) = (tmp.0.join("src"), tmp.0.join("real"), tmp.0.join("dst"));
        fs::create_dir_all(src.join("r1")).unwrap();
        fs::create_dir_all(&real).unwrap();
        fs::write(src.join("r1/a.md"), "x\n").unwrap();
        std::os::unix::fs::symlink(&real, &dst).unwrap();
        assert!(migrate(&src, &dst, false, &mut Vec::new()).is_err());
        assert!(fs::read_dir(&real).unwrap().next().is_none());
        // planted symlink at the temp name is not followed
        fs::remove_file(&dst).unwrap();
        fs::create_dir_all(dst.join("r1")).unwrap();
        let victim = tmp.0.join("victim");
        std::os::unix::fs::symlink(
            &victim,
            dst.join(format!("r1/.taskcard-tmp-{}", std::process::id())),
        )
        .unwrap();
        assert!(migrate(&src, &dst, false, &mut Vec::new()).is_err());
        assert!(!victim.exists());
    }

    #[test]
    fn migrate_writes_marker_when_src_missing_but_not_on_dry_run() {
        let tmp = Tmp::new("migrate3");
        let dst = tmp.0.join("dst");
        migrate(&tmp.0.join("none"), &dst, true, &mut Vec::new()).unwrap();
        assert!(!dst.join(".taskcard-native").exists());
        migrate(&tmp.0.join("none"), &dst, false, &mut Vec::new()).unwrap();
        assert!(dst.join(".taskcard-native").exists());
    }

    #[test]
    fn migrate_skips_newer_symlink_and_secret() {
        let tmp = Tmp::new("migrate");
        let (src, dst) = (tmp.0.join("src"), tmp.0.join("dst"));
        fs::create_dir_all(src.join("r1")).unwrap();
        fs::create_dir_all(dst.join("r1")).unwrap();
        fs::write(src.join("r1/ok.md"), "## Goal\n").unwrap();
        fs::write(src.join("r1/old.md"), "src\n").unwrap();
        fs::write(dst.join("r1/old.md"), "newer\n").unwrap();
        fs::write(src.join("r1/sec.md"), "token ghp_abcdef\n").unwrap();
        std::os::unix::fs::symlink("/etc/hosts", src.join("r1/ln.md")).unwrap();
        let mut out = Vec::new();
        let bad = migrate(&src, &dst, true, &mut out).unwrap();
        assert!(!dst.join("r1/ok.md").exists() && !dst.join(".taskcard-native").exists());
        assert_eq!(bad, 2);
        let mut out = Vec::new();
        migrate(&src, &dst, false, &mut out).unwrap();
        let o = String::from_utf8(out).unwrap();
        assert!(dst.join("r1/ok.md").exists() && dst.join(".taskcard-native").exists());
        assert_eq!(
            fs::read_to_string(dst.join("r1/old.md")).unwrap(),
            "newer\n"
        );
        assert!(!dst.join("r1/sec.md").exists() && !dst.join("r1/ln.md").exists());
        assert!(o.contains("skip secret-like r1/sec.md") && !o.contains("ghp_"));
        assert!(src.join("r1/sec.md").exists());
    }

    #[test]
    fn new_writes_template_and_facts() {
        let tmp = Tmp::new("new");
        let path = cmd_new(&tmp.0, "demo", "t1", None).unwrap();
        assert_eq!(path, tmp.0.join("demo/t1.md"));
        let card = fs::read_to_string(&path).unwrap();
        for section in SECTIONS {
            assert!(card.contains(section), "template missing {section}");
        }
        assert_eq!(lint_issues(&card), Vec::<String>::new());
        assert_eq!(
            fs::read_to_string(tmp.0.join("demo/facts.md")).unwrap(),
            "# Facts\n"
        );
    }

    #[test]
    fn new_keeps_existing_facts() {
        let tmp = Tmp::new("facts-keep");
        cmd_new(&tmp.0, "demo", "t1", None).unwrap();
        cmd_fact(&tmp.0, "demo", "keep me").unwrap();
        cmd_new(&tmp.0, "demo", "t2", None).unwrap();
        let facts = fs::read_to_string(tmp.0.join("demo/facts.md")).unwrap();
        assert!(facts.contains("keep me"));
        assert_eq!(facts.lines().filter(|l| l.starts_with("- ")).count(), 1);
    }

    #[test]
    fn new_from_file_uses_given_body() {
        let tmp = Tmp::new("from");
        let body = tmp.0.join("body.md");
        fs::write(&body, "custom body\n").unwrap();
        let path = cmd_new(&tmp.0, "demo", "t1", Some(body.to_str().unwrap())).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "custom body\n");
    }

    #[test]
    fn new_rejects_bad_names() {
        let tmp = Tmp::new("bad-names");
        assert!(cmd_new(&tmp.0, "../evil", "t1", None).is_err());
        assert!(cmd_new(&tmp.0, "demo", "../evil", None).is_err());
        assert!(cmd_new(&tmp.0, "demo", "T1", None).is_err());
        assert!(!tmp.0.join("demo").exists());
    }

    #[test]
    fn show_prints_facts_then_card() {
        let tmp = Tmp::new("show");
        cmd_new(&tmp.0, "demo", "t1", None).unwrap();
        cmd_fact(&tmp.0, "demo", "decided X").unwrap();
        let out = show_text(&tmp.0, "demo", "t1").unwrap();
        let facts_pos = out.find("decided X").unwrap();
        let card_pos = out.find("## Goal").unwrap();
        assert!(facts_pos < card_pos);
        assert!(out.starts_with("# Facts\n"));
    }

    #[test]
    fn show_errors_when_card_missing() {
        let tmp = Tmp::new("show-missing");
        assert!(show_text(&tmp.0, "demo", "nope").is_err());
    }

    #[test]
    fn lint_flags_long_cards() {
        let long = format!("{}{}\n", template("demo", "t1"), "filler\n".repeat(130));
        let issues = lint_issues(&long);
        assert!(issues.iter().any(|i| i.contains("lines")));
    }

    #[test]
    fn lint_flags_each_missing_section() {
        for section in SECTIONS {
            let card = template("demo", "t1")
                .lines()
                .filter(|l| l.trim() != section)
                .fold(String::new(), |mut out, l| {
                    out.push_str(l);
                    out.push('\n');
                    out
                });
            let issues = lint_issues(&card);
            assert!(
                issues
                    .iter()
                    .any(|i| i.contains(&format!("missing section {section:?}"))),
                "removing {section} was not flagged"
            );
        }
    }

    #[test]
    fn lint_accepts_headings_with_suffix() {
        let card = template("demo", "t1").replace("## Goal", "## Goal: ship the CLI");
        assert_eq!(lint_issues(&card), Vec::<String>::new());
    }

    /// Join parts at runtime so no secret-shaped literal sits in source (gitleaks).
    fn join(parts: &[&str]) -> String {
        parts.concat()
    }

    #[test]
    fn lint_flags_secret_patterns() {
        let lines = [
            join(&["token gh", "p_", &"a1".repeat(18)]),
            join(&["git", "hub_pat_", &"A1".repeat(11)]),
            join(&["key s", "k-proj-", &"a1".repeat(10)]),
            join(&["aws AK", "IA", &"7".repeat(16)]),
            join(&["slack xo", "xb-", "123-", &"a".repeat(12)]),
            join(&["slack xo", "xp-", "123-", &"a".repeat(12)]),
            join(&["-----BEGIN RSA PRIV", "ATE KEY-----"]),
            "password=hunter2".to_owned(),
            "PASSWORD=hunter2".to_owned(),
        ];
        for line in &lines {
            assert!(secret_kind(line).is_some(), "missed {line:?}");
            let card = format!("{}{line}\n", template("demo", "t1"));
            assert!(lint_issues(&card).iter().any(|i| i.contains("secret-like")));
        }
    }

    #[test]
    fn lint_ignores_secret_lookalikes() {
        let short_akia = join(&["AK", "IA123"]);
        let lower_akia = join(&["ak", "ia", &"7".repeat(16)]);
        let short_akia15 = join(&["AK", "IA", &"7".repeat(15)]);
        for line in [
            "edit the task-card file",
            "ask-me later",
            "password=",
            "password=   ",
            "sk- alone",
            "the sk- prefix",
            &short_akia,
            &lower_akia,
            &short_akia15,
        ] {
            assert!(secret_kind(line).is_none(), "false positive on {line:?}");
        }
    }

    #[test]
    fn lint_line_limit_is_120_inclusive() {
        let base = template("demo", "t1");
        let n = base.lines().count();
        let at = format!("{base}{}", "x\n".repeat(MAX_LINES - n));
        assert_eq!(at.lines().count(), 120);
        assert_eq!(lint_issues(&at), Vec::<String>::new());
        let over = format!("{at}x\n");
        assert!(lint_issues(&over).iter().any(|i| i.contains("121 lines")));
    }

    #[test]
    fn lint_handles_crlf_cards() {
        let crlf = template("demo", "t1").replace('\n', "\r\n");
        assert_eq!(lint_issues(&crlf), Vec::<String>::new());
        let line = join(&["gh", "p_", &"b".repeat(36)]);
        let card = format!("{crlf}{line}\r\n");
        let issues = lint_issues(&card);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].contains(&format!("line {}:", card.lines().count())));
        // 120 CRLF lines pass, 121 fail.
        let n = crlf.lines().count();
        let at = format!("{crlf}{}", "x\r\n".repeat(MAX_LINES - n));
        assert_eq!(lint_issues(&at), Vec::<String>::new());
        assert_eq!(lint_issues(&format!("{at}x\r\n")).len(), 1);
    }

    #[test]
    fn lint_heading_variants() {
        // trailing spaces and tab still count; a longer word or wrong level does not.
        let ok = template("demo", "t1").replace("## Goal", "## Goal   ");
        assert_eq!(lint_issues(&ok), Vec::<String>::new());
        let tab = template("demo", "t1").replace("## Goal", "## Goal\t");
        assert_eq!(lint_issues(&tab), Vec::<String>::new());
        for bad in ["## Goals", "### Goal", "##Goal", "# Goal", "## goal"] {
            let card = template("demo", "t1").replace("## Goal", bad);
            assert!(
                lint_issues(&card)
                    .iter()
                    .any(|i| i.contains("missing section \"## Goal\"")),
                "{bad:?} wrongly accepted"
            );
        }
    }

    #[test]
    fn lint_ignores_heading_inside_code_fence() {
        let card = template("demo", "t1").replace("## Goal\n", "```\n## Goal\n```\n");
        assert!(lint_issues(&card).iter().any(|i| i.contains("## Goal")));
    }

    #[test]
    fn lint_empty_text_reports_all_sections() {
        assert_eq!(lint_issues("").len(), SECTIONS.len());
    }

    #[test]
    fn lint_secret_with_unicode_does_not_panic() {
        assert!(secret_kind("héllo wörld İpassword=x").is_some());
        assert!(secret_kind("日本語 sk-abc").is_some());
        assert!(secret_kind("日本語 task-日本").is_none());
    }

    #[test]
    fn fact_appends_one_dated_line() {
        let tmp = Tmp::new("fact");
        cmd_new(&tmp.0, "demo", "t1", None).unwrap();
        let line = cmd_fact(&tmp.0, "demo", "decided X").unwrap();
        assert!(line.starts_with("- "));
        let date = &line[2..12];
        assert!(date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-');
        assert!(
            date.bytes()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        );
        assert!(line.ends_with(" decided X"));
        let facts = fs::read_to_string(tmp.0.join("demo/facts.md")).unwrap();
        assert!(facts.ends_with(&format!("{line}\n")));
    }

    #[test]
    fn fact_creates_facts_when_missing() {
        let tmp = Tmp::new("fact-create");
        cmd_fact(&tmp.0, "demo", "first").unwrap();
        let facts = fs::read_to_string(tmp.0.join("demo/facts.md")).unwrap();
        assert!(facts.contains(" first\n"));
    }

    #[test]
    fn fact_rejects_multiline_and_overlong() {
        let tmp = Tmp::new("fact-bad");
        assert!(cmd_fact(&tmp.0, "demo", "two\nlines").is_err());
        // "- YYYY-MM-DD " prefix is 13 chars, so 287 chars of text hit the 300 cap exactly.
        assert!(cmd_fact(&tmp.0, "demo", &"x".repeat(287)).is_ok());
        assert!(cmd_fact(&tmp.0, "demo", &"x".repeat(288)).is_err());
    }

    #[test]
    fn fact_rejects_bad_run() {
        let tmp = Tmp::new("fact-bad-run");
        assert!(cmd_fact(&tmp.0, "../evil", "text").is_err());
    }

    #[test]
    fn path_joins_root_run_task() {
        let tmp = Tmp::new("path");
        assert_eq!(
            card_path(&tmp.0, "demo", "t1").unwrap(),
            tmp.0.join("demo/t1.md")
        );
    }

    #[test]
    fn list_runs_and_cards() {
        let tmp = Tmp::new("list");
        cmd_new(&tmp.0, "beta", "t1", None).unwrap();
        cmd_new(&tmp.0, "alpha", "t2", None).unwrap();
        cmd_new(&tmp.0, "alpha", "t1", None).unwrap();
        fs::write(tmp.0.join("alpha/notes.txt"), "ignore me").unwrap();
        assert_eq!(list_names(&tmp.0, None).unwrap(), ["alpha", "beta"]);
        assert_eq!(list_names(&tmp.0, Some("alpha")).unwrap(), ["t1", "t2"]);
    }

    #[test]
    fn list_empty_root_and_missing_run() {
        let tmp = Tmp::new("list-empty");
        assert_eq!(
            list_names(&tmp.0.join("absent"), None).unwrap(),
            Vec::<String>::new()
        );
        assert!(list_names(&tmp.0, Some("absent")).is_err());
    }

    #[test]
    fn fact_limit_counts_chars_not_bytes() {
        let tmp = Tmp::new("fact-unicode");
        assert!(cmd_fact(&tmp.0, "demo", &"é".repeat(287)).is_ok());
        assert!(cmd_fact(&tmp.0, "demo", &"é".repeat(288)).is_err());
        let facts = fs::read_to_string(tmp.0.join("demo/facts.md")).unwrap();
        assert_eq!(facts.lines().count(), 1);
        assert!(facts.contains(&"é".repeat(287)));
    }

    #[test]
    fn fact_rejects_crlf_text() {
        // CRLF input contains '\n' and must be refused.
        let tmp = Tmp::new("fact-crlf");
        assert!(cmd_fact(&tmp.0, "demo", "a\r\nb").is_err());
        assert!(!tmp.0.join("demo/facts.md").exists());
    }

    #[test]
    fn fact_too_long_writes_nothing() {
        let tmp = Tmp::new("fact-long");
        assert!(cmd_fact(&tmp.0, "demo", &"x".repeat(400)).is_err());
        assert!(!tmp.0.join("demo").exists());
    }

    #[test]
    fn empty_and_uppercase_names_rejected_everywhere() {
        let tmp = Tmp::new("names");
        assert!(card_path(&tmp.0, "", "t1").is_err());
        assert!(card_path(&tmp.0, "demo", "").is_err());
        assert!(card_path(&tmp.0, "Demo", "t1").is_err());
        assert!(card_path(&tmp.0, "demo", "T1").is_err());
        assert!(card_path(&tmp.0, "demo", &"a".repeat(65)).is_err());
        assert!(card_path(&tmp.0, &"a".repeat(65), "t1").is_err());
        assert!(card_path(&tmp.0, &"a".repeat(64), &"b".repeat(64)).is_ok());
        assert!(cmd_fact(&tmp.0, "", "x").is_err());
        assert!(list_names(&tmp.0, Some("")).is_err());
        assert!(!valid_name("é") && !valid_name("日本"));
        assert!(!tmp.0.join("demo").exists());
    }

    #[test]
    fn root_taskcard_home_wins_even_without_home() {
        assert_eq!(
            root_dir(Some("rel/dir"), None, None).unwrap(),
            PathBuf::from("rel/dir")
        );
    }

    #[test]
    fn new_under_taskcard_home_override_stays_inside_it() {
        let tmp = Tmp::new("override");
        let root = root_dir(tmp.0.to_str(), None, Some("/nonexistent-home")).unwrap();
        let path = cmd_new(&root, "demo", "t1", None).unwrap();
        assert!(path.starts_with(&tmp.0));
    }

    #[test]
    fn new_does_not_overwrite_existing_card() {
        let tmp = Tmp::new("overwrite");
        let path = cmd_new(&tmp.0, "demo", "t1", None).unwrap();
        fs::write(&path, "hand edited\n").unwrap();
        let _ = cmd_new(&tmp.0, "demo", "t1", None);
        assert_eq!(fs::read_to_string(&path).unwrap(), "hand edited\n");
    }

    #[test]
    fn new_from_missing_file_errors_without_card() {
        let tmp = Tmp::new("from-missing");
        let missing = tmp.0.join("nope.md");
        assert!(cmd_new(&tmp.0, "demo", "t1", missing.to_str()).is_err());
        assert!(!tmp.0.join("demo/t1.md").exists());
    }

    #[test]
    fn show_adds_newline_when_facts_lack_one_and_skips_empty_facts() {
        let tmp = Tmp::new("show-facts");
        fs::create_dir_all(tmp.0.join("demo")).unwrap();
        fs::write(tmp.0.join("demo/t1.md"), "CARD\n").unwrap();
        fs::write(tmp.0.join("demo/facts.md"), "- no newline").unwrap();
        assert_eq!(
            show_text(&tmp.0, "demo", "t1").unwrap(),
            "- no newline\n\nCARD\n"
        );
        fs::write(tmp.0.join("demo/facts.md"), "").unwrap();
        assert_eq!(show_text(&tmp.0, "demo", "t1").unwrap(), "CARD\n");
    }

    #[test]
    fn list_runs_skips_invalid_dirs_and_files() {
        let tmp = Tmp::new("list-invalid");
        cmd_new(&tmp.0, "ok", "t1", None).unwrap();
        fs::create_dir_all(tmp.0.join("Bad_Name")).unwrap();
        fs::create_dir_all(tmp.0.join(".git")).unwrap();
        fs::write(tmp.0.join("stray-file"), "x").unwrap();
        assert_eq!(list_names(&tmp.0, None).unwrap(), ["ok"]);
    }

    #[test]
    fn list_cards_excludes_facts() {
        let tmp = Tmp::new("list-facts");
        cmd_new(&tmp.0, "demo", "t1", None).unwrap();
        assert_eq!(list_names(&tmp.0, Some("demo")).unwrap(), ["t1"]);
    }

    #[test]
    fn list_cards_drops_hand_made_shell_names() {
        // Completion scripts feed these names to a shell; a crafted file name must never come back.
        let tmp = Tmp::new("list-crafted");
        cmd_new(&tmp.0, "demo", "ok", None).unwrap();
        let dir = tmp.0.join("demo");
        for bad in ["$(touch pwned).md", "a;b.md", "UP.md", "x y.md"] {
            fs::write(dir.join(bad), "x").unwrap();
        }
        assert_eq!(list_names(&tmp.0, Some("demo")).unwrap(), ["ok"]);
    }

    #[test]
    fn utc_date_known_vectors() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(-1), "1969-12-31");
        assert_eq!(utc_date(1), "1970-01-02");
        assert_eq!(utc_date(19_675), "2023-11-14"); // 1_700_000_000 unix seconds
        assert_eq!(utc_date(19_782), "2024-02-29"); // leap day
    }

    #[test]
    fn parse_builds_commands() {
        let args: Vec<String> = ["new", "demo", "t1", "--from", "body.md"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let Some(Command::New { run, task, from }) = parse(&args).unwrap() else {
            panic!("expected New");
        };
        assert_eq!((run.as_str(), task.as_str()), ("demo", "t1"));
        assert_eq!(from.as_deref(), Some("body.md"));

        let lint_file: Vec<String> = ["lint", "some/file.md"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert!(matches!(
            parse(&lint_file).unwrap(),
            Some(Command::Lint {
                target: LintTarget::File(_)
            })
        ));
        let lint_card: Vec<String> = ["lint", "demo", "t1"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert!(matches!(
            parse(&lint_card).unwrap(),
            Some(Command::Lint {
                target: LintTarget::Card(_, _)
            })
        ));
        let list: Vec<String> = ["list"].iter().map(|s| (*s).to_owned()).collect();
        assert!(matches!(
            parse(&list).unwrap(),
            Some(Command::List { run: None })
        ));
    }

    #[test]
    fn parse_help_and_errors() {
        assert!(parse(&[]).unwrap().is_none());
        let help: Vec<String> = ["--help"].iter().map(|s| (*s).to_owned()).collect();
        assert!(parse(&help).unwrap().is_none());
        let unknown: Vec<String> = ["bogus"].iter().map(|s| (*s).to_owned()).collect();
        assert!(parse(&unknown).is_err());
        let short: Vec<String> = ["show", "demo"].iter().map(|s| (*s).to_owned()).collect();
        assert!(parse(&short).is_err());
        let dangling: Vec<String> = ["new", "demo", "t1", "--from"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert!(parse(&dangling).is_err());
        let init: Vec<String> = ["init", "--global", "--dry-run"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert!(matches!(
            parse(&init).unwrap(),
            Some(Command::Init {
                global: true,
                dry: true,
                ref agents
            }) if agents.is_empty()
        ));
        for form in [
            &["--agents", "cursor,kiro"][..],
            &["--agents=cursor,kiro"][..],
        ] {
            let mut v: Vec<String> = vec!["init".to_owned()];
            v.extend(form.iter().map(|s| (*s).to_owned()));
            assert!(matches!(
                parse(&v).unwrap(),
                Some(Command::Init { ref agents, .. }) if agents == &["cursor", "kiro"]
            ));
        }
        for bad in [&["--agents"][..], &["--agents", "vim"][..]] {
            let mut v: Vec<String> = vec!["init".to_owned()];
            v.extend(bad.iter().map(|s| (*s).to_owned()));
            assert!(parse(&v).is_err());
        }
        let bad: Vec<String> = ["init", "--x"].iter().map(|s| (*s).to_owned()).collect();
        assert!(parse(&bad).is_err());
    }
}
