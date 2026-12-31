use std::process::Command;

#[test]
fn decision_options_require_a_query_and_validate_provider_and_model() {
    for args in [
        vec!["kg", "--status", "--decision-model=nace-ai/drex-v2"],
        vec!["kg", "--index", "--decision-provider=openrouter"],
        vec!["kg", "--status", "--no-decision-routing"],
        vec!["kg", "--query=question", "--decision-provider=unknown"],
        vec!["kg", "--query=question", "--decision-model="],
        vec!["kg", "--query=question", "--decision-model=two words"],
    ] {
        let root = tempfile::tempdir().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_docfoo"))
            .args(["--workspace", root.path().to_str().unwrap(), "--json"])
            .args(&args)
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "args: {args:?}, stdout: {}, stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let error = String::from_utf8_lossy(&output.stderr);
        let envelope = String::from_utf8_lossy(&output.stdout);
        assert!(error.contains("decision") || envelope.contains("decision"));
    }
}

#[test]
fn status_advertises_request_scoped_decision_model_support_without_models_or_keys() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_docfoo"))
        .args([
            "--workspace",
            root.path().to_str().unwrap(),
            "--json",
            "kg",
            "--status",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(value["data"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "kg.decision-model/1"));
}
