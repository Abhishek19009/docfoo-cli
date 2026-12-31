use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Parser;
use docfoo_cli::cli::{Cli, Command};
use docfoo_cli::scan::SidecarCompletionClient;
use docfoo_cli::sidecar::{SidecarClient, SidecarLaunch};
use docfoo_ocr::CompletionClient;

#[test]
fn scan_reasoning_defaults_off_and_accepts_only_supported_levels() {
    let cli = Cli::try_parse_from(["docfoo", "scan", "file.png"]).unwrap();
    let Command::Scan(args) = cli.command else {
        panic!("expected scan")
    };
    assert_eq!(args.reasoning, "off");
    for level in [
        "off", "default", "minimal", "low", "medium", "high", "xhigh", "max",
    ] {
        let cli = Cli::try_parse_from([
            "docfoo",
            "scan",
            "one.png",
            "two.png",
            "--jobs=2",
            "--reasoning",
            level,
        ])
        .unwrap();
        let Command::Scan(args) = cli.command else {
            panic!("expected scan")
        };
        assert_eq!(args.reasoning, level);
        assert_eq!(args.files.len(), 2);
        assert_eq!(args.jobs, 2);
    }
    for invalid in ["", "automatic", "HIGH", "--invalid"] {
        assert!(
            Cli::try_parse_from(["docfoo", "scan", "file.png", "--reasoning", invalid]).is_err()
        );
    }
}

#[test]
fn scan_ocr_and_figure_clients_forward_reasoning_even_concurrently() {
    for level in [
        "off", "default", "minimal", "low", "medium", "high", "xhigh", "max",
    ] {
        let sidecar = Arc::new(
            SidecarClient::spawn_with_env(
                &SidecarLaunch::Binary(PathBuf::from(env!("CARGO_BIN_EXE_fake-sidecar"))),
                Path::new("."),
                &[("FAKE_SIDECAR_REASONING", level)],
            )
            .unwrap(),
        );
        let client = SidecarCompletionClient::with_reasoning(sidecar, level);
        std::thread::scope(|scope| {
            let ocr = scope.spawn(|| {
                client.complete_image(
                    "fake-provider/ocr",
                    "Transcribe",
                    b"image",
                    "image/png",
                    None,
                )
            });
            let figure = scope.spawn(|| {
                client.complete_image(
                    "fake-provider/figures",
                    "Analyze table",
                    b"image",
                    "image/png",
                    None,
                )
            });
            assert_eq!(ocr.join().unwrap().unwrap(), "fake completion");
            assert_eq!(figure.join().unwrap().unwrap(), "fake completion");
        });
    }
}

#[test]
fn legacy_scan_completion_client_keeps_thinking_off() {
    let sidecar = Arc::new(
        SidecarClient::spawn_with_env(
            &SidecarLaunch::Binary(PathBuf::from(env!("CARGO_BIN_EXE_fake-sidecar"))),
            Path::new("."),
            &[("FAKE_SIDECAR_REASONING", "off")],
        )
        .unwrap(),
    );
    let client = SidecarCompletionClient::new(sidecar);
    assert_eq!(
        client
            .complete_image(
                "fake-provider/ocr",
                "Transcribe",
                b"image",
                "image/png",
                None
            )
            .unwrap(),
        "fake completion"
    );
}

#[test]
fn setup_advertises_scan_reasoning_without_native_dependencies() {
    let temp = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_docfoo"))
        .args(["setup", "--check", "--json", "--workspace"])
        .arg(temp.path())
        .output()
        .unwrap();
    assert!(status.status.success());
    let data: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert!(data["data"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value == "scan.reasoning/1"));
}
