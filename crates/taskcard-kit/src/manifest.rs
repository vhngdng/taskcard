//! agents.toml manifest types and parsing, plus the live Claude inventory shapes.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

/// The agents.toml manifest: marketplaces, plugins and tools to install.
#[derive(Debug, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub marketplace: Vec<Marketplace>,
    #[serde(default)]
    pub plugin: Vec<Plugin>,
    #[serde(default)]
    pub tool: Vec<Tool>,
    /// What `export` snapshots; required for export, ignored by install.
    pub export: Option<Export>,
}

/// The `[export]` table: home-relative paths to snapshot plus safety and workspace settings.
#[derive(Debug, Default, Deserialize)]
pub struct Export {
    /// Paths relative to $HOME that are copied; nothing else is ever exported.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Extra never-export name patterns, added to the built-in list (`*x*`, `x*`, `*x`, or exact).
    #[serde(default)]
    pub never: Vec<String>,
    /// $HOME-relative dir where project-scoped `claude plugin` commands run.
    pub workspace: Option<String>,
}

/// A Claude plugin marketplace to add.
#[derive(Debug, Deserialize)]
pub struct Marketplace {
    pub name: String,
    pub source: String,
}

/// A Claude plugin to install at a scope, optionally inside a project.
#[derive(Debug, Deserialize)]
pub struct Plugin {
    pub id: String,
    pub scope: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub project: String,
}

fn default_true() -> bool {
    true
}

/// A CLI tool: presence check plus per-OS install command.
#[derive(Debug, Deserialize)]
pub struct Tool {
    pub name: String,
    pub check: String,
    #[serde(default)]
    pub install: Install,
    #[serde(default)]
    pub optional: bool,
}

/// Verified install commands per OS; empty means install manually.
#[derive(Debug, Default, Deserialize)]
pub struct Install {
    #[serde(default)]
    pub macos: String,
    #[serde(default)]
    pub linux: String,
}

/// One marketplace as reported by `claude plugin marketplace list --json`.
#[derive(Debug, Deserialize)]
pub struct LiveMarketplace {
    pub name: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, rename = "ref")]
    pub reference: Option<String>,
}

/// One plugin as reported by `claude plugin list --json`.
#[derive(Debug, Deserialize)]
pub struct LivePlugin {
    pub id: String,
    pub scope: String,
    pub enabled: bool,
    #[serde(default, rename = "projectPath")]
    pub project_path: Option<String>,
}

/// Parse agents.toml.
pub fn load(path: &Path) -> Result<Manifest> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parse {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::load;
    use crate::testutil::temp_dir;
    use std::fs;

    const SAMPLE: &str = r#"
# BEGIN generated: marketplaces
[[marketplace]]
name = "caveman"
source = "JuliusBrussee/caveman"

[[marketplace]]
name = "iamumeransari"
source = "https://github.com/iamumeransari/claude-show-your-work.git@releases"
# END generated: marketplaces

# BEGIN generated: plugins
[[plugin]]
id = "caveman@anthropic-plugin-directory"
scope = "local"
enabled = true
project = "proj"

[[plugin]]
id = "feature-dev@claude-plugins-official"
scope = "user"
enabled = false

[[plugin]]
id = "egm@egm"
scope = "user"
# END generated: plugins

[[tool]]
name = "uv"
check = "command -v uv"
install.macos = "brew install uv"
install.linux = "brew install uv"

[[tool]]
name = "cargo"
check = "command -v cargo"
optional = true

[[tool]]
name = "agy"
check = "command -v agy"

[skills]
shared = ["ponytail"]

[agents]
source = "proj/.claude/agents"

[export]
paths = [".claude/agents", "proj/AGENTS.md"]
never = ["*.pem"]
workspace = "proj"
"#;

    #[test]
    fn parses_manifest_with_defaults() {
        let dir = temp_dir("manifest");
        let path = dir.join("agents.toml");
        fs::write(&path, SAMPLE).unwrap();
        let m = load(&path).unwrap();
        assert_eq!(m.marketplace.len(), 2);
        assert_eq!(
            m.marketplace[1].source,
            "https://github.com/iamumeransari/claude-show-your-work.git@releases"
        );
        assert_eq!(m.plugin.len(), 3);
        assert_eq!(m.plugin[0].project, "proj");
        assert!(!m.plugin[1].enabled);
        assert!(m.plugin[2].enabled, "enabled defaults to true");
        assert_eq!(m.plugin[2].project, "");
        assert_eq!(m.tool.len(), 3);
        assert_eq!(m.tool[0].install.macos, "brew install uv");
        assert!(m.tool[1].optional);
        assert!(
            m.tool[2].install.macos.is_empty(),
            "no install key means manual"
        );
        let e = m.export.unwrap();
        assert_eq!(e.paths, [".claude/agents", "proj/AGENTS.md"]);
        assert_eq!(e.never, ["*.pem"]);
        assert_eq!(e.workspace.as_deref(), Some("proj"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_table_is_optional_and_defaults_empty() {
        let dir = temp_dir("manifest-noexport");
        let path = dir.join("agents.toml");
        fs::write(&path, "[export]\npaths = [\"a\"]\n").unwrap();
        let e = load(&path).unwrap().export.unwrap();
        assert!(e.never.is_empty() && e.workspace.is_none());
        fs::write(&path, "[[tool]]\nname=\"t\"\ncheck=\"true\"\n").unwrap();
        assert!(load(&path).unwrap().export.is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
