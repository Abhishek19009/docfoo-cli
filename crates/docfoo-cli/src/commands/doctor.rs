use serde_json::{json, Value};

use crate::config::ModelPreferences;
use crate::error::Result;
use crate::output::{self, OutputFormat};
use crate::sidecar::SidecarLaunch;
use crate::workspace::Workspace;

pub fn run(format: OutputFormat, workspace: &Workspace) -> Result<()> {
    let mut checks: Vec<Value> = Vec::new();
    if workspace.root.is_dir() {
        checks.push(json!({"name":"Workspace", "status":"ok", "detail":"directory exists"}));
    } else if workspace.root.exists() {
        checks.push(json!({"name":"Workspace", "status":"error", "detail":"path is not a directory", "hint":"Choose a directory with --workspace DIR."}));
    } else {
        checks.push(json!({"name":"Workspace", "status":"info", "detail":"not created yet; read-only commands will not create it"}));
    }
    match SidecarLaunch::discover() {
        Ok(SidecarLaunch::Binary(path)) => checks.push(json!({"name":"Model sidecar", "status":"ok", "detail":path.display().to_string()})),
        Ok(SidecarLaunch::Ts { script, .. }) => checks.push(json!({"name":"Model sidecar", "status":"ok", "detail":format!("{} (Bun)", script.display())})),
        Err(error) => checks.push(json!({"name":"Model sidecar", "status":"warning", "detail":error.to_string(), "hint":"Install the matching docfoo-agent alongside docfoo, or build sidecar/ and set DOCFOO_SIDECAR_BIN or DOCFOO_SIDECAR_TS. Setup provisions native libraries, not the sidecar."})),
    }
    let status = crate::setup::check(workspace);
    checks.push(if status.ready() {
        json!({"name":"Scan dependencies", "status":"ok", "detail":"required files are present (availability check, not a load test)"})
    } else {
        json!({"name":"Scan dependencies", "status":"warning", "detail":format!("missing {}", status.missing().join(", ")), "hint":"Run docfoo setup to provision native scan dependencies."})
    });
    match ModelPreferences::load(workspace) {
        Ok(prefs) => {
            for slot in ["scan", "kg"] {
                let key = prefs.get(slot)?.or(if slot == "kg" { prefs.get("chat")? } else { None });
                checks.push(match key.filter(|key| !key.trim().is_empty()) {
                    Some(key) => json!({"name":format!("{slot} model"), "status":"ok", "detail":key}),
                    None => json!({"name":format!("{slot} model"), "status":"warning", "detail":"not selected", "hint":format!("Run docfoo model --set {slot} provider/model, or pass the command's model override.")}),
                });
            }
        }
        Err(error) => checks.push(json!({"name":"Model settings", "status":"error", "detail":error.to_string(), "hint":"Repair model-selection.json; existing settings have not been changed."})),
    }
    if workspace.tmp_dir().join("restore-journal.json").exists() {
        checks.push(json!({"name":"Restore recovery", "status":"warning", "detail":"an unfinished restore journal exists", "hint":"Keep tmp/restore-* and tmp/pre-restore-* intact. The next confirmed restore attempts recovery before proceeding."}));
    }
    let ready = checks
        .iter()
        .all(|check| !matches!(check["status"].as_str(), Some("warning" | "error")));
    output::success(
        format,
        "doctor",
        &workspace.root.display().to_string(),
        json!({"workspace":workspace.root.display().to_string(), "ready":ready, "checks":checks}),
    )
}
