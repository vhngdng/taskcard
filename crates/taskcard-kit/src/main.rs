//! agent-kit: export this machine's agent setup, or install it from a manifest and config snapshot.

mod export;
mod fsutil;
mod install;
mod manifest;
mod runner;
#[cfg(test)]
mod testutil;

use std::env;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::install::{Env, Os};
use crate::runner::Shell;

const USAGE: &str = "usage: agent-kit install [--dry-run] [--manifest <file>] [--config <dir>]\n       agent-kit export [--no-scan] [--manifest <file>] [--config <dir>]";

/// Parsed command line.
#[derive(Debug, PartialEq, Eq)]
struct Cli {
    export: bool,
    dry: bool,
    no_scan: bool,
    manifest: PathBuf,
    config: PathBuf,
}

/// Parse args after the program name; `--manifest`/`--config` default to ./agents.toml and ./config.
fn parse(args: &[String]) -> Result<Cli> {
    let export = match args.first().map(String::as_str) {
        Some("export") => true,
        Some("install") => false,
        _ => bail!("{USAGE}"),
    };
    let mut cli = Cli {
        export,
        dry: false,
        no_scan: false,
        manifest: PathBuf::from("agents.toml"),
        config: PathBuf::from("config"),
    };
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" if !export => cli.dry = true,
            "--no-scan" if export => cli.no_scan = true,
            "--manifest" | "--config" => {
                let v = it
                    .next()
                    .with_context(|| format!("{a} needs a value\n{USAGE}"))?;
                if a == "--manifest" {
                    cli.manifest = PathBuf::from(v);
                } else {
                    cli.config = PathBuf::from(v);
                }
            }
            _ => bail!("unknown argument {a}\n{USAGE}"),
        }
    }
    Ok(cli)
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let cli = parse(&args)?;
    let home = PathBuf::from(env::var("HOME").context("HOME is not set")?);
    let repo = env::current_dir().context("current dir")?;
    let manifest = repo.join(&cli.manifest);
    let config = repo.join(&cli.config);
    let mut out = std::io::stdout().lock();
    if cli.export {
        export::run(
            &export::Paths {
                home: &home,
                repo: &repo,
                manifest: &manifest,
                config: &config,
                no_scan: cli.no_scan,
            },
            &Shell,
            &mut out,
        )
    } else {
        let os = if cfg!(target_os = "macos") {
            Os::Macos
        } else {
            Os::Linux
        };
        install::run(
            &Env {
                home: &home,
                repo: &repo,
                manifest: &manifest,
                config: &config,
                os,
                dry: cli.dry,
                runner: &Shell,
            },
            &mut out,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use std::path::PathBuf;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn defaults_and_flags() {
        let c = parse(&args(&["install"])).unwrap();
        assert_eq!(c.manifest, PathBuf::from("agents.toml"));
        assert_eq!(c.config, PathBuf::from("config"));
        assert!(!c.dry && !c.export);
        let c = parse(&args(&[
            "install",
            "--dry-run",
            "--manifest",
            "m.toml",
            "--config",
            "c",
        ]))
        .unwrap();
        assert!(c.dry);
        assert_eq!(c.manifest, PathBuf::from("m.toml"));
        assert_eq!(c.config, PathBuf::from("c"));
        let c = parse(&args(&["export", "--config", "out"])).unwrap();
        assert!(c.export);
        assert_eq!(c.config, PathBuf::from("out"));
        assert!(!c.no_scan);
        assert!(parse(&args(&["export", "--no-scan"])).unwrap().no_scan);
    }

    #[test]
    fn rejects_bad_args() {
        for bad in [
            &["export", "--dry-run"][..],
            &["install", "--no-scan"],
            &["install", "--manifest"],
            &["install", "--nope"],
            &["bogus"],
            &[],
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad:?}");
        }
    }
}
