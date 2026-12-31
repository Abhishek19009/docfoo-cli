use serde_json::json;

use crate::cli::ModelArgs;
use crate::config::{slot_key, ModelPreferences};
use crate::error::{CliError, Result};
use crate::output::{self, OutputFormat};
use crate::sidecar::Sidecar;
use crate::workspace::Workspace;

pub fn run(format: OutputFormat, workspace: &Workspace, args: &ModelArgs) -> Result<()> {
    let workspace_display = workspace.root.display().to_string();

    if let Some(slot) = &args.get {
        let prefs = ModelPreferences::load(workspace)?;
        let key = prefs.get(slot)?;
        let data = json!({ "slot": slot, "key": key, "configured": key.is_some() });
        return output::success(format, "model", &workspace_display, data);
    }

    if let Some(set) = &args.set {
        let slot = set
            .first()
            .ok_or_else(|| CliError::Usage("model --set needs SLOT and KEY".to_string()))?;
        let key = set
            .get(1)
            .ok_or_else(|| CliError::Usage("model --set needs SLOT and KEY".to_string()))?;
        slot_key(slot)?;
        let _lock = crate::util::workspace_lock(&workspace.root, "model selection")?;
        let mut prefs = ModelPreferences::load(workspace)?;
        let key = key.trim();
        validate_model(workspace, key)?;
        workspace.ensure_scaffold()?;
        prefs.set(slot, key)?;
        prefs.save(workspace)?;
        let data = json!({ "slot": slot, "key": key, "saved": true });
        return output::success(format, "model", &workspace_display, data);
    }

    let mut sidecar = Sidecar::locate(workspace)?;
    let providers = sidecar.client()?.models(args.refresh)?;
    let filtered: Vec<_> = providers
        .iter()
        .filter(|provider| {
            args.provider
                .as_deref()
                .is_none_or(|wanted| provider.id == wanted)
        })
        .collect();

    output::success(
        format,
        "model",
        &workspace_display,
        json!({ "providers": filtered }),
    )
}

fn validate_model(workspace: &Workspace, key: &str) -> Result<()> {
    let (provider_id, model_id) = key.split_once('/').ok_or_else(|| {
        CliError::Usage(format!("model key \"{key}\" must look like provider/model"))
    })?;
    if provider_id.is_empty() || model_id.is_empty() {
        return Err(CliError::Usage(format!(
            "model key \"{key}\" must look like provider/model"
        )));
    }
    let mut sidecar = Sidecar::locate(workspace)?;
    let providers = sidecar.client()?.models(false)?;
    let provider = providers
        .iter()
        .find(|provider| provider.id == provider_id)
        .ok_or_else(|| CliError::Message(format!("unknown provider \"{provider_id}\"")))?;
    if !provider.models.iter().any(|model| model.id == model_id) {
        return Err(CliError::Message(format!(
            "unknown model \"{key}\" in provider \"{provider_id}\""
        )));
    }
    Ok(())
}
