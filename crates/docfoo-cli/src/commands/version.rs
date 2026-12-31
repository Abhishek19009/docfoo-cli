use serde_json::json;

use crate::cli::{Cli, VersionArgs};
use crate::error::Result;
use crate::output::{self, OutputFormat};
use crate::sidecar::SidecarLaunch;
use crate::workspace::Workspace;

pub fn run(
    cli: &Cli,
    format: OutputFormat,
    workspace: &Workspace,
    _args: &VersionArgs,
) -> Result<()> {
    let version = env!("CARGO_PKG_VERSION");
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let workspace_display = workspace.root.display().to_string();
    let sidecar_path = SidecarLaunch::discover().ok().map(|launch| match launch {
        SidecarLaunch::Binary(path) => path.display().to_string(),
        SidecarLaunch::Ts { script, .. } => format!("{} (bun)", script.display()),
    });

    if format.is_json() {
        let data = json!({
            "cliVersion": version,
            "sidecarVersion": null,
            "sidecarPath": sidecar_path,
            "workspace": workspace_display,
            "agentDir": workspace.agent_dir.display().to_string(),
            "profile": workspace.profile,
            "modelsDir": workspace.models_dir.display().to_string(),
            "platform": platform,
        });
        return output::success(format, "version", &workspace_display, data);
    }

    if cli.verbose {
        let sidecar = sidecar_path
            .as_deref()
            .unwrap_or("not found (install docfoo-agent alongside docfoo or build sidecar/)");
        output::text(&format!("docfoo {version}\nsidecar: {sidecar}\nworkspace: {workspace_display}\nagent dir: {}\nauth profile: {}\nmodels dir: {}\nplatform: {platform}", workspace.agent_dir.display(), workspace.profile, workspace.models_dir.display()))
    } else {
        output::text(&format!("docfoo {version}"))
    }
}
