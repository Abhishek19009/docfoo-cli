use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;

fn docfoo() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_docfoo"));
    for name in [
        "DOCFOO_WORKSPACE",
        "DOCFOO_AGENT_DIR",
        "DOCFOO_MODELS_DIR",
        "DOCFOO_LAYOUT_MODEL",
        "DOCFOO_ORT_DLL",
        "DOCFOO_PDFIUM_DLL",
    ] {
        command.env_remove(name);
    }
    command
}

fn fake() -> Command {
    let mut command = docfoo();
    command.env("DOCFOO_SIDECAR_BIN", env!("CARGO_BIN_EXE_fake-sidecar"));
    command
}

#[test]
fn help_is_grouped_by_workflow_and_actions() {
    let output = docfoo().arg("--help").output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for section in [
        "Document library:",
        "Knowledge graph:",
        "Data management:",
        "Configuration and health:",
        "Application:",
    ] {
        assert!(text.contains(section));
    }
    for command in ["kg", "resources", "notes", "model", "auth", "collections"] {
        let output = docfoo().args([command, "--help"]).output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("Actions (choose one)"));
        assert!(text.contains("Examples:"));
    }
}

#[test]
fn invalid_json_arguments_return_one_usage_envelope() {
    for args in [
        vec!["--json", "version", "--unknown"],
        vec!["version", "--unknown", "--format=json"],
        vec!["kg", "--json", "--status", "--fresh"],
    ] {
        let output = docfoo().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["schema"], "docfoo.cli/1");
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["code"], "usage");
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn options_cannot_be_silently_ignored_or_clamped() {
    for args in [
        vec!["resources", "--list", "--offset", "2"],
        vec!["resources", "--read", "a.md", "--tree"],
        vec!["notes", "--read", "id", "--resource", "a.md"],
        vec!["auth", "--status", "--key", "value"],
        vec!["model", "--get", "kg", "--refresh"],
        vec!["collections", "--list", "--force"],
        vec!["setup", "--check", "--force"],
        vec!["scan", "file.pdf", "--jobs", "0"],
        vec!["scan", "file.pdf", "--parallel", "41"],
        vec!["scan", "file.pdf", "--pages", "0"],
        vec![
            "scan",
            "file.pdf",
            "--no-layout",
            "--figure-model",
            "provider/model",
        ],
        vec![
            "scan",
            "file.pdf",
            "--no-layout",
            "--analysis-prompt",
            "describe",
        ],
        vec!["kg", "--query", "question", "--reasoning", "invalid"],
    ] {
        let output = docfoo().args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "args: {args:?}");
    }
}

#[test]
fn old_and_kebab_case_scan_model_flags_remain_accepted() {
    for flag in [
        "--text_model",
        "--text-model",
        "--figure_model",
        "--figure-model",
    ] {
        let output = docfoo()
            .args([
                "scan",
                "definitely-missing.pdf",
                flag,
                "provider/model",
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["error"]["code"], "not_found");
    }
}

#[test]
fn verbose_is_global_in_both_positions_without_changing_json() {
    let temp = tempfile::tempdir().unwrap();
    for args in [["--verbose", "version"], ["version", "--verbose"]] {
        let output = docfoo()
            .args(args)
            .args(["--json", "--workspace"])
            .arg(temp.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["command"], "version");
        let diagnostics = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostics.contains("debug:"));
        assert!(diagnostics.contains("workspace="));
    }
}

#[test]
fn no_color_and_no_color_environment_override_forced_colors() {
    for flag in [true, false] {
        let mut command = docfoo();
        command.env("CLICOLOR_FORCE", "1");
        if flag {
            command.arg("--no-color");
        } else {
            command.env("NO_COLOR", "1");
        }
        let output = command.args(["kg", "--help"]).output().unwrap();
        assert!(output.status.success());
        assert!(!output.stdout.contains(&0x1b));
        assert!(!output.stderr.contains(&0x1b));
    }
}

#[test]
fn read_only_commands_do_not_create_a_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("absent");
    for args in [
        vec!["version"],
        vec!["doctor"],
        vec!["resources", "--list"],
        vec!["notes", "--list"],
        vec!["kg", "--status"],
        vec!["setup", "--check"],
    ] {
        let output = fake()
            .args(args)
            .args(["--workspace"])
            .arg(&workspace)
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!workspace.exists());
    }
}

#[test]
fn doctor_never_reads_credentials_or_recovers_an_interrupted_restore() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join(".agent")).unwrap();
    std::fs::create_dir_all(temp.path().join("tmp")).unwrap();
    std::fs::write(
        temp.path().join(".agent/auth.json"),
        br#"{"provider":{"key":"secret-do-not-display"}}"#,
    )
    .unwrap();
    let journal = temp.path().join("tmp/restore-journal.json");
    std::fs::write(&journal, b"broken journal").unwrap();
    let output = fake()
        .args(["doctor", "--json", "--workspace"])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["command"], "doctor");
    assert_eq!(value["data"]["ready"], false);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("secret-do-not-display"));
    assert_eq!(std::fs::read(journal).unwrap(), b"broken journal");
}

#[test]
fn authentication_without_input_fails_before_starting_a_sidecar() {
    let temp = tempfile::tempdir().unwrap();
    let output = docfoo()
        .env("DOCFOO_SIDECAR_BIN", "definitely-missing-sidecar")
        .args(["auth", "--set", "provider", "--json", "--workspace"])
        .arg(temp.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--key-stdin"));
    assert!(!temp.path().join(".agent").exists());
}

#[test]
fn piped_auth_keys_are_trimmed_and_never_echoed() {
    let temp = tempfile::tempdir().unwrap();
    let mut child = fake()
        .args([
            "auth",
            "--set",
            "fake-provider",
            "--key-stdin",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"private-key\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["data"]["saved"], true);
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("private-key"));
    }
}

#[test]
fn malformed_model_settings_are_not_overwritten() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("model-selection.json");
    std::fs::write(&path, b"broken settings").unwrap();
    let output = fake()
        .args([
            "model",
            "--set",
            "kg",
            "fake-provider/fake-model",
            "--json",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(std::fs::read(path).unwrap(), b"broken settings");
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("model settings"));
}

#[test]
fn plain_resource_reads_have_no_headers_figures_or_paging_footers() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("resources/Book")).unwrap();
    std::fs::write(
        temp.path().join("resources/Book/content.md"),
        "alpha\n![](assets/f.png)\nthird\n",
    )
    .unwrap();
    let output = docfoo()
        .args([
            "resources",
            "--read",
            "Book/content.md",
            "--plain",
            "--limit",
            "2",
            "--workspace",
        ])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "alpha\n![](assets/f.png)\n"
    );
}

#[test]
fn tree_figure_option_includes_full_resource_relative_paths() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("resources/Book/assets")).unwrap();
    std::fs::write(
        temp.path().join("resources/Book/assets/figure.png"),
        b"image",
    )
    .unwrap();
    let output = docfoo()
        .args(["resources", "--list", "--tree", "--figures", "--workspace"])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("figure: Book/assets/figure.png"));
}

#[test]
fn closed_stdout_is_not_a_panic_or_command_failure() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("resources")).unwrap();
    std::fs::write(
        temp.path().join("resources/long.md"),
        "x".repeat(200 * 1024),
    )
    .unwrap();
    let mut child = docfoo()
        .args(["resources", "--read", "long.md", "--json", "--workspace"])
        .arg(temp.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
}

#[test]
fn completions_do_not_require_a_home_or_workspace() {
    let output = docfoo()
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .args(["completions", "bash"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("complete"));
}

#[test]
fn update_api_overrides_never_receive_github_tokens() {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut buffer = [0u8; 4096];
        let n = stream.read(&mut buffer).unwrap();
        let request = String::from_utf8_lossy(&buffer[..n]).to_string();
        stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        request
    });
    let output = docfoo()
        .env("DOCFOO_UPDATE_TOKEN", "private-github-token")
        .env("DOCFOO_UPDATE_API_URL", format!("http://{address}/latest"))
        .args(["update", "--check", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let request = server.join().unwrap();
    assert!(!request.to_lowercase().contains("authorization:"));
    assert!(!request.contains("private-github-token"));
}
