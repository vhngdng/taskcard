//! Command execution behind a trait so tests can fake every external call.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

/// Result of one shell command: exit status plus captured stdout.
#[derive(Debug, Clone)]
pub struct CmdOutput {
    pub success: bool,
    pub stdout: String,
}

/// Runs shell commands; the real impl uses `sh -c`, tests use a fake.
pub trait Runner {
    /// Run `cmd` via the shell inside `cwd`.
    fn run(&self, cmd: &str, cwd: &Path) -> Result<CmdOutput>;
}

/// Real runner: `sh -c <cmd>` in `cwd`.
#[derive(Debug)]
pub struct Shell;

impl Runner for Shell {
    fn run(&self, cmd: &str, cwd: &Path) -> Result<CmdOutput> {
        let out = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .current_dir(cwd)
            .output()
            .with_context(|| format!("spawn sh -c {cmd:?}"))?;
        Ok(CmdOutput {
            success: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::{CmdOutput, Runner};

    /// Canned responses keyed by exact command; unknown commands succeed quietly.
    #[derive(Debug, Default)]
    pub(crate) struct FakeRunner {
        responses: RefCell<BTreeMap<String, CmdOutput>>,
        pub calls: RefCell<Vec<(String, PathBuf)>>,
    }

    impl FakeRunner {
        pub(crate) fn set(&self, cmd: &str, success: bool, stdout: &str) {
            self.responses.borrow_mut().insert(
                cmd.to_string(),
                CmdOutput {
                    success,
                    stdout: stdout.to_string(),
                },
            );
        }
    }

    impl Runner for FakeRunner {
        fn run(&self, cmd: &str, cwd: &std::path::Path) -> anyhow::Result<CmdOutput> {
            self.calls
                .borrow_mut()
                .push((cmd.to_string(), cwd.to_path_buf()));
            Ok(self
                .responses
                .borrow()
                .get(cmd)
                .cloned()
                .unwrap_or(CmdOutput {
                    success: true,
                    stdout: String::new(),
                }))
        }
    }
}
