use std::path::{Path, PathBuf};

use crate::error::{CliError, Result};

pub const DEFAULT_DIR_NAME: &str = ".docfoo";
pub const AGENT_DIR_NAME: &str = ".agent";
pub const MODELS_DIR_NAME: &str = "models";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub root: PathBuf,
    /// Shared desktop sessions/chat metadata; unaffected by auth profiles.
    pub agent_base_dir: PathBuf,
    /// Selected profile's provider credentials/catalogs and sidecar socket.
    pub agent_dir: PathBuf,
    pub profile: String,
    pub models_dir: PathBuf,
}

#[derive(Debug, Default, Clone)]
pub struct ResolveInput {
    pub cli_workspace: Option<PathBuf>,
    pub env_workspace: Option<String>,
    pub cli_profile: Option<String>,
    pub env_profile: Option<String>,
    pub env_agent_dir: Option<String>,
    pub env_models_dir: Option<String>,
    pub home: Option<PathBuf>,
}

pub fn resolve(input: ResolveInput) -> Result<Workspace> {
    let root = match input.cli_workspace {
        Some(path) => path,
        None => match non_empty(input.env_workspace) {
            Some(value) => PathBuf::from(value),
            None => default_root(input.home.as_deref())?,
        },
    };
    let root = absolutize(&root)?;

    let profile = input
        .cli_profile
        .or_else(|| non_empty(input.env_profile))
        .unwrap_or_else(|| "default".to_string());
    validate_profile(&profile)?;
    let agent_base = match non_empty(input.env_agent_dir) {
        Some(value) => absolutize(Path::new(&value))?,
        None => root.join(AGENT_DIR_NAME),
    };

    let agent_dir = if profile == "default" {
        agent_base.clone()
    } else {
        let path = agent_base.join("profiles").join(&profile);
        crate::util::ensure_no_symlinks(&agent_base, &path)?;
        path
    };

    let models_dir = match non_empty(input.env_models_dir) {
        Some(value) => absolutize(Path::new(&value))?,
        None => root.join(MODELS_DIR_NAME),
    };

    Ok(Workspace {
        root,
        agent_base_dir: agent_base,
        agent_dir,
        profile,
        models_dir,
    })
}

pub fn resolve_from_env(
    cli_workspace: Option<&Path>,
    cli_profile: Option<&str>,
) -> Result<Workspace> {
    resolve(ResolveInput {
        cli_workspace: cli_workspace.map(Path::to_path_buf),
        env_workspace: std::env::var("DOCFOO_WORKSPACE").ok(),
        cli_profile: cli_profile.map(str::to_string),
        env_profile: std::env::var("DOCFOO_PROFILE").ok(),
        env_agent_dir: std::env::var("DOCFOO_AGENT_DIR").ok(),
        env_models_dir: std::env::var("DOCFOO_MODELS_DIR").ok(),
        home: home_dir(),
    })
}

impl Workspace {
    pub fn resources_dir(&self) -> PathBuf {
        self.root.join("resources")
    }

    pub fn graphs_dir(&self) -> PathBuf {
        self.root.join("graphs")
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn kg_chats_dir(&self) -> PathBuf {
        self.root.join("kg-chats")
    }

    pub fn notes_path(&self) -> PathBuf {
        self.root.join("notes.json")
    }

    pub fn model_selection_path(&self) -> PathBuf {
        self.root.join("model-selection.json")
    }

    pub fn kg_settings_path(&self) -> PathBuf {
        self.root.join("kg-settings.json")
    }

    pub fn ensure_scaffold(&self) -> Result<()> {
        for dir in [
            &self.root,
            &self.agent_dir,
            &self.resources_dir(),
            &self.graphs_dir(),
            &self.tmp_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Portable, case-normalized names avoid path traversal and Windows aliases.
fn validate_profile(name: &str) -> Result<()> {
    let reserved = matches!(name, "con" | "prn" | "aux" | "nul")
        || (name.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && matches!(name.as_bytes()[3], b'1'..=b'9'));
    if name.is_empty()
        || name.len() > 64
        || reserved
        || !name.as_bytes()[0].is_ascii_lowercase()
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
    {
        return Err(CliError::Usage("profile must be 1-64 lowercase letters, digits, '-' or '_', start with a letter, and not be a reserved device name".into()));
    }
    Ok(())
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn default_root(home: Option<&Path>) -> Result<PathBuf> {
    let home = home.ok_or_else(|| {
        CliError::Message(
            "cannot determine the home directory; pass --workspace or set DOCFOO_WORKSPACE"
                .to_string(),
        )
    })?;
    Ok(home.join(DEFAULT_DIR_NAME))
}

/// Make a path absolute without requiring it to exist.
pub fn absolutize(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let cwd = std::env::current_dir()?;
    Ok(cwd.join(path))
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(root: &Path) -> ResolveInput {
        ResolveInput {
            cli_workspace: Some(root.join("ws")),
            home: Some(root.join("home")),
            ..ResolveInput::default()
        }
    }

    #[test]
    fn cli_workspace_wins_over_env() {
        let temp = tempfile::tempdir().unwrap();
        let mut resolve_input = input(temp.path());
        resolve_input.env_workspace = Some("ignored".to_string());
        let workspace = resolve(resolve_input).unwrap();
        assert_eq!(workspace.root, temp.path().join("ws"));
    }

    #[test]
    fn env_workspace_used_when_cli_absent() {
        let temp = tempfile::tempdir().unwrap();
        let mut resolve_input = input(temp.path());
        resolve_input.cli_workspace = None;
        resolve_input.env_workspace = Some(temp.path().join("from-env").display().to_string());
        let workspace = resolve(resolve_input).unwrap();
        assert_eq!(workspace.root, temp.path().join("from-env"));
    }

    #[test]
    fn blank_env_workspace_falls_back_to_default() {
        let temp = tempfile::tempdir().unwrap();
        let mut resolve_input = input(temp.path());
        resolve_input.cli_workspace = None;
        resolve_input.env_workspace = Some("   ".to_string());
        let workspace = resolve(resolve_input).unwrap();
        assert_eq!(
            workspace.root,
            temp.path().join("home").join(DEFAULT_DIR_NAME)
        );
    }

    #[test]
    fn default_root_is_home_dot_docfoo() {
        let temp = tempfile::tempdir().unwrap();
        let mut resolve_input = input(temp.path());
        resolve_input.cli_workspace = None;
        let workspace = resolve(resolve_input).unwrap();
        assert_eq!(
            workspace.root,
            temp.path().join("home").join(DEFAULT_DIR_NAME)
        );
    }

    #[test]
    fn agent_and_models_overrides_are_absolute() {
        let temp = tempfile::tempdir().unwrap();
        let mut resolve_input = input(temp.path());
        resolve_input.env_agent_dir = Some(temp.path().join("agent").display().to_string());
        resolve_input.env_models_dir = Some(temp.path().join("models").display().to_string());
        let workspace = resolve(resolve_input).unwrap();
        assert_eq!(workspace.agent_dir, temp.path().join("agent"));
        assert_eq!(workspace.models_dir, temp.path().join("models"));
    }

    #[test]
    fn default_agent_and_models_paths() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = resolve(input(temp.path())).unwrap();
        assert_eq!(workspace.agent_dir, workspace.root.join(AGENT_DIR_NAME));
        assert_eq!(workspace.models_dir, workspace.root.join(MODELS_DIR_NAME));
    }

    #[test]
    fn named_profiles_only_change_the_agent_directory_and_cli_wins() {
        let temp = tempfile::tempdir().unwrap();
        let default = resolve(input(temp.path())).unwrap();
        let mut options = input(temp.path());
        options.cli_profile = Some("first".into());
        options.env_profile = Some("second".into());
        let first = resolve(options.clone()).unwrap();
        assert_eq!(first.profile, "first");
        assert_eq!(first.agent_dir, default.agent_dir.join("profiles/first"));
        assert_eq!(first.root, default.root);
        assert_eq!(first.agent_base_dir, default.agent_base_dir);
        assert_eq!(first.model_selection_path(), default.model_selection_path());
        assert_eq!(first.models_dir, default.models_dir);
        options.cli_profile = None;
        options.env_agent_dir = Some(temp.path().join("custom").display().to_string());
        let second = resolve(options).unwrap();
        assert_eq!(second.profile, "second");
        assert_eq!(second.agent_dir, temp.path().join("custom/profiles/second"));
        assert!(!first.agent_dir.exists(), "resolution must be read-only");
    }

    #[test]
    fn explicit_default_preserves_existing_credentials_path() {
        let temp = tempfile::tempdir().unwrap();
        let mut options = input(temp.path());
        options.env_profile = Some("other".into());
        options.cli_profile = Some("default".into());
        assert_eq!(
            resolve(options).unwrap().agent_dir,
            resolve(input(temp.path())).unwrap().agent_dir
        );
    }

    #[test]
    fn unsafe_and_nonportable_profile_names_are_usage_errors() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "a:b",
            "Personal",
            "con",
            "nul",
            "com1",
            " a",
            "a ",
            ".hidden",
            "a\n",
        ] {
            let mut options = input(temp.path());
            options.cli_profile = Some(name.into());
            assert!(
                matches!(resolve(options), Err(CliError::Usage(_))),
                "{name:?}"
            );
        }
    }

    #[test]
    fn ensure_scaffold_creates_expected_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = resolve(input(temp.path())).unwrap();
        workspace.ensure_scaffold().unwrap();
        for dir in [
            workspace.root.clone(),
            workspace.agent_dir.clone(),
            workspace.resources_dir(),
            workspace.graphs_dir(),
            workspace.tmp_dir(),
        ] {
            assert!(dir.is_dir(), "{} should exist", dir.display());
        }
    }
}
