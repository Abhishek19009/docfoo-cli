use std::path::Path;
use std::process::{Command, Stdio};

fn docfoo() -> Command {
    Command::new(env!("CARGO_BIN_EXE_docfoo"))
}

fn write_fixture(root: &Path) {
    std::fs::create_dir_all(root.join("resources/Book/assets")).unwrap();
    std::fs::write(root.join("resources/Book/content.md"), "book content\n").unwrap();
    std::fs::write(root.join("resources/Book/assets/figure_1.png"), b"png").unwrap();
    std::fs::write(root.join("notes.json"), r#"{"Book/content.md":[]}"#).unwrap();
    std::fs::create_dir_all(root.join(".agent/sessions")).unwrap();
    let session = format!(
        "{{\"type\":\"meta\",\"cwd\":\"{}\"}}\n",
        root.display().to_string().replace('\\', "\\\\")
    );
    std::fs::write(root.join(".agent/sessions/s1.jsonl"), session).unwrap();
}

#[test]
fn backup_then_restore_round_trip() {
    round_trip("default");
}

#[test]
fn auth_profiles_do_not_move_shared_sessions_or_include_credentials_in_backups() {
    round_trip("private");
}

fn round_trip(profile: &str) {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let target = temp.path().join("target");
    let backup_file = temp.path().join("backup.zip");
    write_fixture(&source);
    let agent = if profile == "default" {
        source.join(".agent")
    } else {
        source.join(".agent/profiles").join(profile)
    };
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("auth.json"),
        r#"{"fixture":{"type":"api_key","key":"offline-not-for-backups"}}"#,
    )
    .unwrap();

    let output = docfoo()
        .env_remove("DOCFOO_AGENT_DIR")
        .args(["--profile", profile, "backup", "--json", "--out"])
        .arg(&backup_file)
        .arg("--workspace")
        .arg(&source)
        .output()
        .expect("run docfoo backup");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(backup_file.is_file(), "backup zip was not created");
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("backup json envelope");
    assert_eq!(value["command"], "backup");
    assert_eq!(value["data"]["resources"], 2);

    let output = docfoo()
        .env_remove("DOCFOO_AGENT_DIR")
        .args(["--profile", profile, "restore", "--json", "--yes"])
        .arg(&backup_file)
        .arg("--workspace")
        .arg(&target)
        .output()
        .expect("run docfoo restore");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("restore json envelope");
    assert_eq!(value["command"], "restore");
    assert_eq!(value["data"]["resources"], 2);
    assert!(target.join("resources/Book/content.md").is_file());
    assert!(target.join("resources/Book/assets/figure_1.png").is_file());
    assert!(target.join("notes.json").is_file());
    assert!(target.join(".agent/sessions/s1.jsonl").is_file());
    assert!(!target
        .join(".agent/profiles")
        .join(profile)
        .join("sessions")
        .exists());
    assert!(!target.join(".agent/auth.json").exists());
    assert!(!target
        .join(".agent/profiles")
        .join(profile)
        .join("auth.json")
        .exists());

    // Workspace paths inside sessions are rewritten to the new root.
    let session = std::fs::read_to_string(target.join(".agent/sessions/s1.jsonl")).unwrap();
    let session_value: serde_json::Value =
        serde_json::from_str(session.lines().next().unwrap()).unwrap();
    assert_eq!(
        session_value["cwd"].as_str().unwrap(),
        target.display().to_string()
    );
}

#[test]
fn non_interactive_restore_requires_explicit_confirmation() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let target = temp.path().join("target");
    let backup_file = temp.path().join("backup.zip");
    write_fixture(&source);
    docfoo()
        .args(["backup", "--out"])
        .arg(&backup_file)
        .arg("--workspace")
        .arg(&source)
        .output()
        .expect("backup");

    let output = docfoo()
        .arg("restore")
        .arg(&backup_file)
        .arg("--workspace")
        .arg(&target)
        .stdin(Stdio::null())
        .output()
        .expect("run restore");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("requires --yes"), "stderr: {stderr}");
    assert!(!stderr.contains("[y/N]"));
    assert!(!target.join("resources").exists());
}

#[test]
fn restore_rejects_a_non_backup_zip() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target");
    let not_a_backup = temp.path().join("random.zip");
    // A valid zip with no manifest inside.
    {
        let file = std::fs::File::create(&not_a_backup).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        use std::io::Write as _;
        zip.start_file("hello.txt", options).unwrap();
        zip.write_all(b"hi").unwrap();
        zip.finish().unwrap();
    }
    let output = docfoo()
        .args(["restore"])
        .arg(&not_a_backup)
        .arg("--yes")
        .arg("--workspace")
        .arg(&target)
        .output()
        .expect("restore");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not a DocFoo backup"), "stderr: {stderr}");
}

#[test]
fn backup_cannot_include_itself_or_replace_data() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("ws");
    write_fixture(&workspace);
    let existing = workspace.join("resources/archive.zip");
    std::fs::write(&existing, b"previous archive").unwrap();
    for out in [&existing, &workspace.join("notes.json")] {
        let before = std::fs::read(out).unwrap();
        let output = docfoo()
            .args(["backup", "--json", "--workspace"])
            .arg(&workspace)
            .arg("--out")
            .arg(out)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["ok"],
            false
        );
        assert_eq!(std::fs::read(out).unwrap(), before);
    }
}

#[test]
fn resource_folders_named_sessions_and_chats_keep_their_namespace() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("ws");
    let out = temp.path().join("backup.zip");
    std::fs::create_dir_all(workspace.join("resources/sessions")).unwrap();
    std::fs::create_dir_all(workspace.join("resources/chats")).unwrap();
    std::fs::write(workspace.join("resources/sessions/content.md"), b"resource").unwrap();
    std::fs::write(workspace.join("resources/chats/content.md"), b"resource").unwrap();
    let result = docfoo()
        .args(["backup", "--workspace"])
        .arg(&workspace)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert!(result.status.success());
    let mut zip = zip::ZipArchive::new(std::fs::File::open(out).unwrap()).unwrap();
    assert!(zip.by_name("resources/sessions/content.md").is_ok());
    assert!(zip.by_name("resources/chats/content.md").is_ok());
    assert!(zip.by_name("sessions/content.md").is_err());
    assert!(zip.by_name("chats/content.md").is_err());
}

#[test]
fn backup_missing_workspace_is_empty_but_valid() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("fresh");
    let backup_file = temp.path().join("empty.zip");
    let output = docfoo()
        .args(["backup", "--out"])
        .arg(&backup_file)
        .arg("--workspace")
        .arg(&workspace)
        .output()
        .expect("backup");
    assert!(output.status.success());
    assert!(backup_file.is_file());
}
