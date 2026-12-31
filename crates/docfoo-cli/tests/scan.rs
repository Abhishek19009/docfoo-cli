use std::path::{Path, PathBuf};
use std::process::Command;

/// 1x1 RGBA PNG (valid input for the `image` decoder).
const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn docfoo_with_fake_sidecar() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_docfoo"));
    command.env("DOCFOO_SIDECAR_BIN", env!("CARGO_BIN_EXE_fake-sidecar"));
    command
}

fn real_models_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let dir = std::env::var_os("DOCFOO_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home).join(".docfoo").join("models"));
    let present = [
        docfoo_ocr::layout_model_file_name(),
        docfoo_ocr::ort_library_file_name(),
        docfoo_ocr::pdfium_library_file_name(),
    ]
    .iter()
    .all(|name| dir.join(name).is_file());
    present.then_some(dir)
}

fn write_png(path: &Path) {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(PNG_1X1)
        .expect("valid png base64");
    std::fs::write(path, bytes).unwrap();
}

fn seed_verified_layout(workspace: &Path, source: &Path) {
    use sha2::{Digest, Sha256};
    let card = workspace
        .join("resources")
        .join(source.file_stem().unwrap());
    std::fs::create_dir_all(&card).unwrap();
    let digest = format!("{:x}", Sha256::digest(std::fs::read(source).unwrap()));
    std::fs::write(
        card.join(".scan_identity.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1, "source_sha256": digest, "pdf": false, "dpi": 300, "max_side": 2048
        }))
        .unwrap(),
    )
    .unwrap();
    let layout = vec![docfoo_ocr::layout::Region {
        kind: docfoo_ocr::layout::RegionKind::Text,
        label: "text".into(),
        confidence: 1.0,
        bbox: [0.0, 0.0, 1.0, 1.0],
        order: 0,
    }];
    let record = ("page_layout_1", serde_json::to_string(&layout).unwrap());
    std::fs::write(
        card.join("ocr_cache.jsonl"),
        format!("{}\n", serde_json::to_string(&record).unwrap()),
    )
    .unwrap();
}

#[test]
fn provider_failure_retries_then_stops_queued_files_and_resumes_in_place() {
    let Some(models_dir) = real_models_dir() else {
        eprintln!(
            "skipping provider failure/resume CLI test: native scan dependencies not installed"
        );
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let files: Vec<_> = ["first.png", "second.png", "third.png"]
        .iter()
        .map(|name| {
            let file = temp.path().join(name);
            write_png(&file);
            file
        })
        .collect();
    seed_verified_layout(&workspace, &files[0]);
    let log = temp.path().join("requests.log");
    let output = docfoo_with_fake_sidecar()
        .args([
            "scan",
            "--jobs=1",
            "--parallel=1",
            "--no-figures",
            "--quiet",
            "--json",
            "--text_model=fake-provider/fake-model",
            "--workspace",
        ])
        .arg(&workspace)
        .args(&files)
        .env("DOCFOO_MODELS_DIR", &models_dir)
        .env("FAKE_SIDECAR_FAIL", "1")
        .env("FAKE_SIDECAR_CALL_LOG", &log)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let results = value["data"]["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["partial"], true);
    assert_eq!(results[0]["cancelled"], false);
    assert_eq!(results[0]["pages"], 0);
    assert!(results[0]["message"]
        .as_str()
        .unwrap()
        .contains("after 3 attempts"));
    for result in &results[1..] {
        assert_eq!(result["ok"], false);
        assert!(result["message"].as_str().unwrap().contains("not started"));
    }
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 3);
    assert!(!workspace.join("resources/second").exists());
    assert!(!workspace.join("resources/third").exists());
    let card = workspace.join("resources/first");
    assert!(!std::fs::read_to_string(card.join("content.md"))
        .unwrap()
        .contains("!["));
    // Simulate a leftover UI marker. The OS lease, not its existence, owns the scan.
    std::fs::write(card.join(".scan_lock"), "stale").unwrap();
    let resumed = docfoo_with_fake_sidecar()
        .args([
            "scan",
            "--no-figures",
            "--quiet",
            "--json",
            "--text_model=fake-provider/fake-model",
            "--workspace",
        ])
        .arg(&workspace)
        .arg(&files[0])
        .env("DOCFOO_MODELS_DIR", &models_dir)
        .env("FAKE_SIDECAR_CALL_LOG", &log)
        .output()
        .unwrap();
    assert!(
        resumed.status.success(),
        "{}",
        String::from_utf8_lossy(&resumed.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(value["data"]["partial"], false);
    assert_eq!(value["data"]["rel"], "first");
    assert_eq!(value["data"]["pages"], 1);
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 4);
    assert_eq!(
        std::fs::read_to_string(card.join("content.md")).unwrap(),
        "fake completion"
    );
    assert!(!workspace.join("resources/first-2").exists());
}

#[test]
fn separate_terminals_can_scan_with_different_profiles_in_one_workspace() {
    use std::process::Stdio;
    let Some(models_dir) = real_models_dir() else {
        eprintln!("skipping concurrent scan test: native scan dependencies not installed");
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let first_file = temp.path().join("first.png");
    let second_file = temp.path().join("second.png");
    for file in [&first_file, &second_file] {
        write_png(file);
        seed_verified_layout(&workspace, file);
    }
    let release = temp.path().join("release-first");
    let first_log = temp.path().join("first.log");
    let second_log = temp.path().join("second.log");
    let scan = |file: &Path, profile: &str| {
        let mut command = docfoo_with_fake_sidecar();
        command
            .args([
                "scan",
                "--no-figures",
                "--quiet",
                "--json",
                "--profile",
                profile,
                "--text-model=fake-provider/fake-model",
                "--workspace",
            ])
            .arg(&workspace)
            .arg(file)
            .env("DOCFOO_MODELS_DIR", &models_dir)
            .env_remove("DOCFOO_AGENT_DIR");
        command
    };
    let first = scan(&first_file, "first")
        .env("FAKE_SIDECAR_AGENT_LOG", &first_log)
        .env("FAKE_SIDECAR_WAIT_FOR", &release)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !first_log.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let second = scan(&second_file, "second")
        .env("FAKE_SIDECAR_AGENT_LOG", &second_log)
        .output()
        .unwrap();
    std::fs::write(&release, "go").unwrap();
    let first = first.wait_with_output().unwrap();
    for output in [&first, &second] {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["data"]["partial"], false, "{value}");
    }
    for (name, log) in [("first", first_log), ("second", second_log)] {
        let path = workspace.join(".agent").join("profiles").join(name);
        assert!(std::fs::read_to_string(log)
            .unwrap()
            .lines()
            .all(|line| Path::new(line) == path));
        assert_eq!(
            std::fs::read_to_string(workspace.join("resources").join(name).join("content.md"))
                .unwrap(),
            "fake completion"
        );
    }
}

#[test]
fn scan_multiple_files_with_jobs_emits_results_array() {
    scan_multiple_files(None);
}

#[test]
fn scan_multiple_files_forward_explicit_reasoning() {
    scan_multiple_files(Some("high"));
}

fn scan_multiple_files(reasoning: Option<&str>) {
    let Some(models_dir) = real_models_dir() else {
        eprintln!(
            "skipping scan_multiple_files_with_jobs_emits_results_array: \
             real scan dependencies not found (run `docfoo setup`)"
        );
        return;
    };

    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let first = temp.path().join("first.png");
    let second = temp.path().join("second.png");
    write_png(&first);
    write_png(&second);

    let mut command = docfoo_with_fake_sidecar();
    command.arg("scan");
    if let Some(level) = reasoning {
        command.args(["--reasoning", level]);
    }
    let output = command
        .env("FAKE_SIDECAR_REASONING", reasoning.unwrap_or("off"))
        .args(["--jobs", "2", "--quiet", "--json", "--workspace"])
        .arg(&workspace)
        .args(["--text_model", "fake-provider/fake-model"])
        .args(["--no-figures"])
        .arg(&first)
        .arg(&second)
        .env("DOCFOO_MODELS_DIR", &models_dir)
        .output()
        .expect("run docfoo scan");

    assert!(
        output.status.success(),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json envelope");
    assert_eq!(value["ok"], true, "{value:#?}");
    assert_eq!(value["command"], "scan");
    let results = value["data"]["results"].as_array().expect("results array");
    assert_eq!(results.len(), 2, "{value:#?}");
    assert!(
        results.iter().all(|result| result["ok"] == true
            && result["partial"] == false
            && result["cancelled"] == false),
        "{value:#?}"
    );

    let rels: Vec<String> = results
        .iter()
        .map(|result| result["rel"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(rels.iter().all(|rel| !rel.is_empty()));
    assert_ne!(rels[0], rels[1]);
    for rel in &rels {
        assert!(
            workspace
                .join("resources")
                .join(rel)
                .join("content.md")
                .is_file(),
            "missing card {rel}"
        );
    }
}
