use serde_json::json;

use crate::cli::{ModelsArgs, ProvidersArgs};
use crate::error::{CliError, Result};
use crate::output::{self, OutputFormat};
use crate::sidecar::{ModelInfo, ProviderInfo, Sidecar};
use crate::workspace::Workspace;

fn load(workspace: &Workspace, refresh: bool) -> Result<Vec<ProviderInfo>> {
    let mut sidecar = Sidecar::locate(workspace)?;
    let mut providers = sidecar.client()?.models(refresh)?;
    providers.sort_by(|a, b| a.id.cmp(&b.id));
    for provider in &mut providers {
        provider.models.sort_by(|a, b| a.id.cmp(&b.id));
    }
    Ok(providers)
}

fn provider_matches(provider: &ProviderInfo, query: &str) -> bool {
    provider.id.to_lowercase().contains(query) || provider.name.to_lowercase().contains(query)
}

fn model_matches(model: &ModelInfo, query: &str) -> bool {
    model.id.to_lowercase().contains(query)
        || model
            .name
            .as_deref()
            .is_some_and(|name| name.to_lowercase().contains(query))
}

pub fn providers(format: OutputFormat, workspace: &Workspace, args: &ProvidersArgs) -> Result<()> {
    let catalog = load(workspace, args.filters.refresh)?;
    let total_models: usize = catalog.iter().map(|provider| provider.model_count).sum();
    let query = args.filters.search.as_deref().map(str::to_lowercase);
    let rows: Vec<_> = catalog
        .iter()
        .filter(|provider| !args.filters.configured || provider.configured)
        .filter(|provider| {
            query
                .as_deref()
                .is_none_or(|query| provider_matches(provider, query))
        })
        .map(|provider| {
            json!({
                "id":provider.id, "name":provider.name, "configured":provider.configured,
                "source":provider.source, "label":provider.label,
                "loginMethods":provider.login_methods, "modelCount":provider.model_count,
            })
        })
        .collect();
    let model_count: u64 = rows
        .iter()
        .filter_map(|row| row["modelCount"].as_u64())
        .sum();
    output::success(
        format,
        "providers",
        &workspace.root.display().to_string(),
        json!({
            "profile":workspace.profile, "agentDir":workspace.agent_dir.display().to_string(),
            "providerCount":rows.len(), "modelCount":model_count,
            "totalProviderCount":catalog.len(), "totalModelCount":total_models,
            "filters":{"search":args.filters.search, "configured":args.filters.configured},
            "providers":rows,
        }),
    )
}

pub fn models(format: OutputFormat, workspace: &Workspace, args: &ModelsArgs) -> Result<()> {
    let catalog = load(workspace, args.filters.refresh)?;
    if let Some(id) = &args.provider {
        if !catalog.iter().any(|provider| provider.id == *id) {
            return Err(CliError::Usage(format!(
                "unknown provider \"{id}\"; run `docfoo providers` to find its ID"
            )));
        }
    }
    let total_providers = catalog.len();
    let total_models: usize = catalog.iter().map(|provider| provider.model_count).sum();
    let query = args.filters.search.as_deref().map(str::to_lowercase);
    let filtered: Vec<_> = catalog
        .into_iter()
        .filter(|provider| args.provider.as_deref().is_none_or(|id| provider.id == id))
        .filter(|provider| !args.filters.configured || provider.configured)
        .filter_map(|mut provider| {
            let provider_matches = query
                .as_deref()
                .is_none_or(|query| provider_matches(&provider, query));
            provider.models.retain(|model| {
                (!args.vision
                    || model
                        .input
                        .as_ref()
                        .is_some_and(|input| input.iter().any(|kind| kind == "image")))
                    && (provider_matches
                        || query
                            .as_deref()
                            .is_some_and(|query| model_matches(model, query)))
            });
            let show_empty = args.provider.is_some()
                || (provider.model_count == 0 && provider_matches && !args.vision);
            (!provider.models.is_empty() || show_empty).then_some(provider)
        })
        .collect();
    let model_count: usize = filtered.iter().map(|provider| provider.models.len()).sum();
    output::success(
        format,
        "models",
        &workspace.root.display().to_string(),
        json!({
            "profile":workspace.profile, "agentDir":workspace.agent_dir.display().to_string(),
            "providerCount":filtered.len(), "modelCount":model_count,
            "totalProviderCount":total_providers, "totalModelCount":total_models,
            "filters":{"provider":args.provider, "search":args.filters.search,
                "configured":args.filters.configured, "vision":args.vision},
            "providers":filtered,
        }),
    )
}
