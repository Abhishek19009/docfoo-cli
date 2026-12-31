use serde_json::Value;

use super::human::{cell, field, provider_status, table};

fn login_methods(provider: &Value) -> String {
    let methods: Vec<_> = provider["loginMethods"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|method| match method {
            "oauth" => "Browser/device",
            "api_key" => "API key",
            other => other,
        })
        .collect();
    if methods.is_empty() {
        "Environment/config".into()
    } else {
        methods.join(", ")
    }
}

fn header(data: &Value) -> String {
    format!("Auth profile: {}\nShowing {} provider(s), {} model(s) from a known chat-model catalog of {} providers / {} models.\n\n",
        field(data, "profile"), field(data, "providerCount"), field(data, "modelCount"),
        field(data, "totalProviderCount"), field(data, "totalModelCount"))
}

fn command_prefix(data: &Value) -> String {
    format!(
        "docfoo --profile {}",
        cell(data["profile"].as_str().unwrap_or("default"))
    )
}

pub(super) fn providers(data: &Value) -> String {
    let mut out = header(data);
    let providers = data["providers"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if providers.is_empty() {
        out.push_str("No providers matched. Try removing --search or --configured.\n");
    } else {
        let rows = providers
            .iter()
            .map(|provider| {
                vec![
                    field(provider, "id"),
                    field(provider, "name"),
                    field(provider, "modelCount"),
                    provider_status(provider),
                    login_methods(provider),
                ]
            })
            .collect::<Vec<_>>();
        out.push_str(&table(
            &[
                "PROVIDER",
                "NAME",
                "MODELS",
                "AUTHENTICATION",
                "LOGIN METHODS",
            ],
            &rows,
        ));
    }
    let prefix = command_prefix(data);
    out.push_str(&format!("\nBrowse models: {prefix} models --provider PROVIDER\nBrowser/device login: {prefix} auth --login PROVIDER\nAPI-key login: {prefix} auth --set PROVIDER\nChatGPT Plus/Pro subscriptions use openai-codex; OpenAI API keys use openai.\n"));
    out.push_str("Keep the same --workspace when following these examples. Zero models means no known chat/completion models; discovery/login may be needed, or the provider may only offer other model types.\nConfigured means credentials are present, not that account/model access has been verified.\n");
    out
}

pub(super) fn models(data: &Value) -> String {
    let mut out = header(data);
    let providers = data["providers"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if providers.is_empty() {
        out.push_str("No models matched. Try removing --search, --configured or --vision; use `docfoo providers` to browse providers.\n");
    }
    let prefix = command_prefix(data);
    for provider in providers {
        let models = provider["models"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let id = cell(provider["id"].as_str().unwrap_or_default());
        out.push_str(&format!(
            "{} ({}) | {} | showing {}/{} known models\nLogin methods: {}\n",
            id,
            cell(&field(provider, "name")),
            cell(&provider_status(provider)),
            models.len(),
            field(provider, "modelCount"),
            login_methods(provider)
        ));
        if provider["configured"] != true {
            for method in provider["loginMethods"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                match method {
                    "oauth" => out.push_str(&format!("Sign in: {prefix} auth --login {id}\n")),
                    "api_key" => {
                        out.push_str(&format!("Store API key: {prefix} auth --set {id}\n"))
                    }
                    _ => {}
                }
            }
        }
        if models.is_empty() {
            if provider["modelCount"].as_u64() == Some(0) {
                out.push_str(&format!("No model catalog is currently known for chat/completions. Discovery/login may be needed, or this provider may only offer other model types.\nSign in if required, then try:\n  {prefix} models --provider {id} --refresh\n"));
            } else {
                out.push_str("No models from this provider matched the current filters.\n");
            }
        } else {
            let rows = models
                .iter()
                .map(|model| {
                    let input = model["input"]
                        .as_array()
                        .filter(|input| !input.is_empty())
                        .map(|input| {
                            input
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" + ")
                        })
                        .unwrap_or_else(|| "unknown".into());
                    let reasoning = match model["reasoning"].as_bool() {
                        Some(true) => "yes",
                        Some(false) => "no",
                        None => "unknown",
                    };
                    let limit = |key: &str| {
                        model[key]
                            .as_u64()
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "unknown".into())
                    };
                    vec![
                        format!("{id}/{}", field(model, "id")),
                        model["name"]
                            .as_str()
                            .unwrap_or_else(|| model["id"].as_str().unwrap_or_default())
                            .into(),
                        input,
                        reasoning.into(),
                        limit("contextWindow"),
                        limit("maxTokens"),
                    ]
                })
                .collect::<Vec<_>>();
            out.push_str(&table(
                &[
                    "MODEL KEY",
                    "NAME",
                    "INPUT",
                    "REASONING",
                    "CONTEXT",
                    "MAX OUTPUT",
                ],
                &rows,
            ));
        }
        out.push('\n');
    }
    out.push_str("Context/output limits are tokens. Capabilities are catalog metadata, not verified account access.\nUnknown metadata stays unknown; --vision includes only models explicitly advertising image input.\nSelect: docfoo model --set SLOT PROVIDER/MODEL (slots: chat, scan, scan-analysis, kg).\nSelections are shared across profiles. Keep the same --workspace when following these examples.\n");
    out
}
