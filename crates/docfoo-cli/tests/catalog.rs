use std::process::Command;

use serde_json::{json, Value};

fn docfoo(workspace: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_docfoo"));
    command
        .env("DOCFOO_SIDECAR_BIN", env!("CARGO_BIN_EXE_fake-sidecar"))
        .env_remove("DOCFOO_PROFILE")
        .env_remove("DOCFOO_AGENT_DIR")
        .env_remove("DOCFOO_SIDECAR_SOCKET")
        .arg("--workspace")
        .arg(workspace);
    command
}

fn data(workspace: &std::path::Path, args: &[&str]) -> Value {
    let output = docfoo(workspace).args(args).arg("--json").output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["schema"], "docfoo.cli/1");
    assert_eq!(envelope["command"], args[0]);
    assert_eq!(envelope["ok"], true);
    envelope["data"].clone()
}

fn provider<'a>(data: &'a Value, id: &str) -> &'a Value {
    data["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .unwrap()
}

#[test]
fn bare_providers_lists_unconfigured_and_empty_catalogs_without_dumping_models() {
    let temp = tempfile::tempdir().unwrap();
    let data = data(temp.path(), &["providers"]);
    assert_eq!(data["profile"], "default");
    assert_eq!(data["providerCount"], 3);
    assert_eq!(data["modelCount"], 3);
    assert_eq!(provider(&data, "unconfigured")["configured"], false);
    assert_eq!(provider(&data, "empty-provider")["modelCount"], 0);
    assert_eq!(
        provider(&data, "fake-provider")["loginMethods"],
        json!(["api_key", "oauth"])
    );
    assert!(data["providers"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p.get("models").is_none()));
    assert!(!data.to_string().contains("apiKey"));
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn provider_filters_match_names_case_insensitively_and_keep_total_counts() {
    let temp = tempfile::tempdir().unwrap();
    let configured = data(temp.path(), &["providers", "--configured"]);
    assert_eq!(configured["providerCount"], 1);
    assert_eq!(configured["totalProviderCount"], 3);
    assert_eq!(configured["modelCount"], 2);
    let named = data(temp.path(), &["providers", "--search", "eMpTy CaTaLoG"]);
    assert_eq!(named["providers"][0]["id"], "empty-provider");
    assert_eq!(named["modelCount"], 0);
}

#[test]
fn bare_models_exposes_capabilities_without_guessing_missing_legacy_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let data = data(temp.path(), &["models"]);
    assert_eq!(data["providerCount"], 3);
    assert_eq!(data["modelCount"], 3);
    let models = &provider(&data, "fake-provider")["models"];
    assert_eq!(models[0]["input"], json!(["text", "image"]));
    assert_eq!(models[0]["reasoning"], true);
    assert_eq!(models[0]["contextWindow"], 128000);
    assert_eq!(models[0]["maxTokens"], 8192);
    assert!(models[1].get("input").is_none());
    assert!(models[1].get("reasoning").is_none());
    assert_eq!(
        provider(&data, "unconfigured")["models"][0]["reasoning"],
        false
    );
}

#[test]
fn combined_model_filters_include_only_explicit_image_input() {
    let temp = tempfile::tempdir().unwrap();
    let found = data(
        temp.path(),
        &[
            "models",
            "--provider",
            "fake-provider",
            "--configured",
            "--vision",
            "--search",
            "FAKE MODEL",
        ],
    );
    assert_eq!(found["providerCount"], 1);
    assert_eq!(found["modelCount"], 1);
    assert_eq!(
        found["providers"][0]["modelCount"], 2,
        "provider total remains distinct from matching models"
    );
    assert_eq!(found["providers"][0]["models"][0]["id"], "fake-model");
    let vision = data(temp.path(), &["models", "--vision"]);
    assert_eq!(
        vision["modelCount"], 1,
        "unknown inputs and explicit text-only models must be excluded"
    );
    let slashed = data(temp.path(), &["models", "--search", "SLASHED"]);
    assert_eq!(slashed["providers"][0]["models"][0]["id"], "other/model");
    let by_provider = data(temp.path(), &["models", "--search", "Fake Provider"]);
    assert_eq!(by_provider["modelCount"], 2);
}

#[test]
fn human_discovery_has_login_selection_and_empty_result_guidance() {
    let temp = tempfile::tempdir().unwrap();
    let output = docfoo(temp.path())
        .args(["providers", "--profile", "plus-one"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "Auth profile: plus-one",
        "Browser/device",
        "API key",
        "ChatGPT",
        "openai-codex",
        "models --provider",
        "docfoo --profile plus-one auth --login",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    let output = docfoo(temp.path())
        .args(["models", "--provider", "fake-provider"])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "fake-provider/other/model",
        "text + image",
        "unknown",
        "128000",
        "8192",
        "model --set SLOT",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    let output = docfoo(temp.path())
        .args([
            "models",
            "--provider",
            "empty-provider",
            "--profile",
            "plus-two",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("No model catalog is currently known"));
    assert!(text.contains("docfoo --profile plus-two auth --login empty-provider"));
    assert!(text.contains("models --provider empty-provider --refresh"));
    let empty = data(temp.path(), &["models", "--search", "nothing-like-this"]);
    assert_eq!(empty["providerCount"], 0);
    assert_eq!(empty["modelCount"], 0);
    let output = docfoo(temp.path())
        .args(["models", "--search", "nothing-like-this"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("No models matched"));
}

#[test]
fn discovery_preserves_shared_model_settings_and_legacy_commands() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("model-selection.json");
    let original = r#"{"kgModelKey":"fake-provider/fake-model","custom":"preserved"}"#;
    std::fs::write(&path, original).unwrap();
    for command in ["providers", "models"] {
        let output = docfoo(temp.path())
            .args([command, "--profile", "plus-one", "--json"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["data"]["profile"], "plus-one");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
    let output = docfoo(temp.path())
        .args(["model", "--list", "--provider", "fake-provider", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["command"], "model");
    assert_eq!(
        value["data"]["providers"][0]["models"][1]["id"],
        "other/model"
    );
    let output = docfoo(temp.path())
        .args(["model", "--get", "kg", "--json"])
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["data"]["key"], "fake-provider/fake-model");
}

#[test]
fn invalid_discovery_arguments_fail_cleanly_with_usage_envelopes() {
    let temp = tempfile::tempdir().unwrap();
    for args in [
        vec!["models", "--provider", "typo"],
        vec!["models", "--search", "  "],
        vec!["providers", "--vision"],
        vec!["models", "--set", "kg", "p/m"],
    ] {
        let output = docfoo(temp.path())
            .args(&args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "usage");
        assert!(output.stderr.is_empty());
    }
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn explicit_refresh_is_forwarded_without_model_completion_calls() {
    let temp = tempfile::tempdir().unwrap();
    let calls = temp.path().join("completions.log");
    for command in ["providers", "models"] {
        let output = docfoo(temp.path())
            .args([command, "--refresh", "--json"])
            .env("FAKE_SIDECAR_REQUIRE_REFRESH", "1")
            .env("FAKE_SIDECAR_CALL_LOG", &calls)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    assert!(
        !calls.exists(),
        "catalog discovery must not make completion requests"
    );
}

#[test]
fn discovery_is_in_root_help_and_shell_completions() {
    let temp = tempfile::tempdir().unwrap();
    let output = docfoo(temp.path()).arg("--help").output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("providers"));
    assert!(text.contains("models"));
    for command in ["providers", "models"] {
        let output = docfoo(temp.path())
            .args([command, "--help"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("Examples:"));
        assert!(text.contains("--configured"));
    }
    let output = docfoo(temp.path())
        .args(["completions", "bash"])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("providers"));
    assert!(text.contains("models"));
}
