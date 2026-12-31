use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn command(workspace: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_docfoo"));
    command
        .args(["--workspace"])
        .arg(workspace)
        .args(["--json", "--profile", "default"])
        .env("DOCFOO_SIDECAR_BIN", env!("CARGO_BIN_EXE_fake-sidecar"))
        .env("DOCFOO_MODELS_DIR", workspace.join("missing-models"))
        .env_remove("DOCFOO_AGENT_DIR");
    for name in ["DOCFOO_LAYOUT_MODEL", "DOCFOO_ORT_DLL", "DOCFOO_PDFIUM_DLL"] {
        command.env(name, workspace.join("missing-override"));
    }
    command
}

fn scan(workspace: &Path) -> Command {
    let mut command = command(workspace);
    command.args([
        "scan",
        "--no-layout",
        "--text-model",
        "fake-provider/fake-model",
    ]);
    command
}

fn write_png(path: &Path) {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==").unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn success(output: std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn image_without_native_dependencies_scans_once_and_resumes() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let input = temp.path().join("page.png");
    let log = temp.path().join("calls.log");
    write_png(&input);
    let output = scan(&workspace)
        .arg(&input)
        .args([
            "--parallel",
            "3",
            "--reasoning",
            "high",
            "--prompt",
            "full page prompt",
        ])
        .env("FAKE_SIDECAR_REASONING", "high")
        .env("FAKE_SIDECAR_CALL_LOG", &log)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(stderr.contains("layout disabled"));
    assert!(!stderr.contains("layout unavailable") && !stderr.contains("analyzing"));
    let value = success(output);
    assert_eq!(value["data"]["pages"], 1);
    assert_eq!(value["data"]["figures"], 0);
    assert_eq!(value["data"]["partial"], false);
    let card = workspace.join("resources/page");
    assert_eq!(
        std::fs::read_to_string(card.join("content.md")).unwrap(),
        "fake completion"
    );
    assert_eq!(std::fs::read_dir(card.join("assets")).unwrap().count(), 0);
    let resumed = success(
        scan(&workspace)
            .arg(&input)
            .arg("--no-figures")
            .env("FAKE_SIDECAR_CALL_LOG", &log)
            .output()
            .unwrap(),
    );
    assert_eq!(resumed["data"]["rel"], "page");
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 1);
    assert!(!workspace.join("missing-models").exists());
    let setup = success(
        command(&workspace)
            .args(["setup", "--check"])
            .output()
            .unwrap(),
    );
    assert_eq!(setup["data"]["ready"], false); // full-layout setup still reports its requirements
    assert!(setup["data"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|cap| cap == "scan.no-layout/1"));
}

#[test]
fn pdf_without_pdfium_requires_only_pdfium_before_any_scan_starts() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let image = temp.path().join("page.png");
    let pdf = temp.path().join("page.PDF");
    write_png(&image);
    std::fs::write(&pdf, b"%PDF-1.4").unwrap();
    let output = scan(&workspace).args([&image, &pdf]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let message = value["error"]["message"].as_str().unwrap();
    assert!(message.contains("PDFium") && message.contains("docfoo setup"));
    assert!(!message.contains("ONNX") && !message.contains("layout model"));
    assert!(!workspace.join("resources").exists());
}

#[test]
fn multiple_images_support_document_jobs_without_native_dependencies() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let files = [
        temp.path().join("first.png"),
        temp.path().join("second.png"),
    ];
    for file in &files {
        write_png(file);
    }
    let value = success(
        scan(&workspace)
            .args(&files)
            .args(["--jobs", "2", "--parallel", "2"])
            .output()
            .unwrap(),
    );
    let results = value["data"]["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    for result in results {
        assert_eq!(result["partial"], false);
        assert_eq!(result["pages"], 1);
        assert_eq!(result["figures"], 0);
    }
}

#[test]
fn whole_page_failure_retries_stops_queued_documents_and_resumes() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let files = [
        temp.path().join("first.png"),
        temp.path().join("second.png"),
    ];
    let log = temp.path().join("calls.log");
    for file in &files {
        write_png(file);
    }
    let value = success(
        scan(&workspace)
            .args(&files)
            .args(["--jobs", "1", "--parallel", "1"])
            .env("FAKE_SIDECAR_FAIL", "1")
            .env("FAKE_SIDECAR_CALL_LOG", &log)
            .output()
            .unwrap(),
    );
    let results = value["data"]["results"].as_array().unwrap();
    assert_eq!(results[0]["partial"], true);
    assert_eq!(results[0]["pages"], 0);
    assert_eq!(results[1]["ok"], false);
    assert!(results[1]["message"]
        .as_str()
        .unwrap()
        .contains("not started"));
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 3);
    let resumed = success(
        scan(&workspace)
            .arg(&files[0])
            .env("FAKE_SIDECAR_CALL_LOG", &log)
            .output()
            .unwrap(),
    );
    assert_eq!(resumed["data"]["rel"], "first");
    assert_eq!(resumed["data"]["partial"], false);
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 4);
}

fn pdfium_library() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DOCFOO_PDFIUM_DLL")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(path);
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let models = std::env::var_os("DOCFOO_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home).join(".docfoo/models"));
    let library = models.join(docfoo_ocr::pdfium_library_file_name());
    library.is_file().then_some(library)
}

fn write_pdf(path: &Path) {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![0];
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 4 /Kids [3 0 R 4 0 R 5 0 R 6 0 R] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << >> >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << >> >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << >> >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << >> >>",
    ];
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
    for offset in &offsets[1..] {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    std::fs::write(path, pdf).unwrap();
}

#[test]
fn whole_page_token_limits_continue_and_report_every_failed_page_for_retry() {
    page_failures_resume(true, false);
}

#[test]
fn layout_token_limits_continue_and_report_every_failed_page_for_retry() {
    page_failures_resume(false, false);
}

#[test]
fn analysis_token_limits_continue_and_resume_without_repeating_successful_assets() {
    page_failures_resume(false, true);
}

fn page_failures_resume(no_layout: bool, analysis: bool) {
    let Some(pdfium) = pdfium_library() else {
        eprintln!("skipping page failure/resume PDF test: PDFium not installed");
        return;
    };
    let models = pdfium.parent().unwrap();
    if !no_layout
        && ![
            docfoo_ocr::layout_model_file_name(),
            docfoo_ocr::ort_library_file_name(),
        ]
        .iter()
        .all(|file| models.join(file).is_file())
    {
        eprintln!("skipping layout page failure/resume test: native dependencies not installed");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let input = temp.path().join("document.pdf");
    let log = temp.path().join("calls.log");
    write_pdf(&input);
    let card = workspace.join("resources/document");
    if !no_layout {
        use sha2::{Digest, Sha256};
        std::fs::create_dir_all(&card).unwrap();
        std::fs::write(
            card.join(".scan_identity.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "source_sha256": format!("{:x}", Sha256::digest(std::fs::read(&input).unwrap())),
                "pdf": true, "dpi": 300, "max_side": 2048, "no_layout": false
            }))
            .unwrap(),
        )
        .unwrap();
        let mut regions = vec![docfoo_ocr::layout::Region {
            kind: if analysis {
                docfoo_ocr::layout::RegionKind::Table
            } else {
                docfoo_ocr::layout::RegionKind::Text
            },
            label: if analysis { "table" } else { "text" }.into(),
            confidence: 1.0,
            bbox: [0.0, 0.0, 300.0, 300.0],
            order: 0,
        }];
        let mut journal = String::new();
        for page in 1..=4 {
            regions[0].bbox[2] = 200.0 + page as f32 * 10.0;
            journal.push_str(
                &serde_json::to_string(&(
                    format!("page_layout_{page}"),
                    serde_json::to_string(&regions).unwrap(),
                ))
                .unwrap(),
            );
            journal.push('\n');
        }
        std::fs::write(card.join("ocr_cache.jsonl"), journal).unwrap();
    }
    let make_scan = || {
        let mut command = command(&workspace);
        command
            .args([
                "scan",
                "--parallel=1",
                "--text-model=fake-provider/fake-model",
            ])
            .arg(&input)
            .env("DOCFOO_PDFIUM_DLL", &pdfium)
            .env("DOCFOO_MODELS_DIR", models)
            .env("FAKE_SIDECAR_CALL_LOG", &log);
        if no_layout {
            command.arg("--no-layout");
        }
        if !analysis {
            command.arg("--no-figures");
        }
        command
    };
    let output = make_scan()
        .env("FAKE_SIDECAR_TOKEN_LIMIT_CALLS", "1,3")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(stderr.contains("retry pages 1, 3"), "{stderr}");
    assert!(!stderr.contains("stopped at page"), "{stderr}");
    let value = success(output);
    assert_eq!(value["data"]["partial"], true);
    assert_eq!(value["data"]["cancelled"], false);
    assert_eq!(value["data"]["pages"], 2);
    assert_eq!(value["data"]["failedPage"], 1);
    assert_eq!(value["data"]["failedPages"], serde_json::json!([1, 3]));
    let failures = value["data"]["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 2);
    for (failure, page) in failures.iter().zip([1, 3]) {
        assert_eq!(failure["page"], page);
        assert!(failure["message"].as_str().unwrap().contains("token limit"));
    }
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 4);
    let markdown = std::fs::read_to_string(card.join("content.md")).unwrap();
    assert!(markdown.contains("page 1 failed") && markdown.contains("page 3 failed"));
    assert_eq!(markdown.matches("fake completion").count(), 2);
    let journal = std::fs::read_to_string(card.join("ocr_cache.jsonl")).unwrap();
    assert_eq!(
        journal
            .lines()
            .filter(|line| line.contains("_failure") && line.contains("token limit"))
            .count(),
        2
    );
    let resumed = success(make_scan().output().unwrap());
    assert_eq!(resumed["data"]["partial"], false);
    assert_eq!(resumed["data"]["failedPage"], Value::Null);
    assert_eq!(resumed["data"]["failedPages"], serde_json::json!([]));
    assert_eq!(resumed["data"]["failures"], serde_json::json!([]));
    assert_eq!(resumed["data"]["pages"], 4);
    assert_eq!(resumed["data"]["rel"], "document");
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 6);
    let markdown = std::fs::read_to_string(card.join("content.md")).unwrap();
    assert!(!markdown.contains("SCAN INCOMPLETE"));
    assert_eq!(markdown.matches("fake completion").count(), 4);
}

#[test]
fn multipage_pdf_uses_only_pdfium_and_resumes_selected_pages() {
    let Some(pdfium) = pdfium_library() else {
        eprintln!("skipping native PDF test: PDFium not installed");
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let input = temp.path().join("document.pdf");
    let log = temp.path().join("calls.log");
    write_pdf(&input);
    let value = success(
        scan(&workspace)
            .arg(&input)
            .args(["--parallel", "2", "--pages", "3,1"])
            .env("DOCFOO_PDFIUM_DLL", &pdfium)
            .env("FAKE_SIDECAR_CALL_LOG", &log)
            .output()
            .unwrap(),
    );
    assert_eq!(value["data"]["partial"], false);
    assert_eq!(value["data"]["pages"], 2);
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2);
    let resumed = success(
        scan(&workspace)
            .arg(&input)
            .args(["--parallel", "3"])
            .env("DOCFOO_PDFIUM_DLL", pdfium)
            .env("FAKE_SIDECAR_CALL_LOG", &log)
            .output()
            .unwrap(),
    );
    assert_eq!(resumed["data"]["partial"], false);
    assert_eq!(resumed["data"]["pages"], 4);
    assert_eq!(resumed["data"]["figures"], 0);
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 4);
    let md = std::fs::read_to_string(workspace.join("resources/document/content.md")).unwrap();
    assert_eq!(md.matches("fake completion").count(), 4);
    assert_eq!(md.matches("\n\n---\n\n").count(), 3);
    assert!(!workspace.join("missing-models").exists());
}
