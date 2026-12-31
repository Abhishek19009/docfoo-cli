use std::path::{Path, PathBuf};
use std::sync::Arc;

use docfoo_ocr::{ImportOutput, Progress};
use serde_json::{json, Value};

use crate::cli::{Cli, ScanArgs};
use crate::config::ModelPreferences;
use crate::error::{CliError, Result};
use crate::output::{self, OutputFormat};
use crate::scan::{self, ScanRequest};
use crate::sidecar::Sidecar;
use crate::workspace::Workspace;

pub fn run(cli: &Cli, format: OutputFormat, workspace: &Workspace, args: &ScanArgs) -> Result<()> {
    let files: Vec<PathBuf> = args
        .files
        .iter()
        .map(|file| crate::workspace::absolutize(file))
        .collect::<Result<Vec<_>>>()?;
    for file in &files {
        if !file.is_file() {
            return Err(CliError::NotFound(format!(
                "file not found: {}",
                file.display()
            )));
        }
    }

    let destination = args
        .output
        .as_ref()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    crate::resources::read::resolve_rel(&workspace.resources_dir(), &destination)?;
    let preferences = ModelPreferences::load(workspace)?;
    let text_model = match &args.text_model {
        Some(model) if !model.trim().is_empty() => model.trim().to_string(),
        _ => preferences
            .get("scan")?
            .map(str::to_string)
            .ok_or_else(|| {
                CliError::Message(
                    "no scan model selected. Use --text-model or run `docfoo model --set scan provider/model`"
                        .to_string(),
                )
            })?,
    };
    // The figure model defaults to the text model (per the CLI contract).
    let figure_model = if args.no_figures || args.no_layout {
        None
    } else {
        Some(
            args.figure_model
                .clone()
                .filter(|model| !model.trim().is_empty())
                .unwrap_or_else(|| text_model.clone()),
        )
    };

    let status = crate::setup::check(workspace);
    let missing = if args.no_layout {
        let needs_pdfium = files.iter().any(|file| {
            file.extension()
                .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("pdf"))
        });
        if needs_pdfium && status.pdfium_library.is_none() {
            vec!["PDFium"]
        } else {
            Vec::new()
        }
    } else {
        status.missing()
    };
    if !missing.is_empty() {
        return Err(CliError::Message(format!(
            "scan dependencies are missing ({}). Run `docfoo setup` first.",
            missing.join(", ")
        )));
    }
    if args.no_layout && !cli.quiet {
        crate::terminal::progress(format!(
            "scan: layout disabled; full-page OCR (up to {} pages per document at once)",
            args.parallel.unwrap_or(4)
        ));
    }

    let _lock = crate::util::workspace_activity(&workspace.root, "document scanning")?;
    let cancel = crate::interrupt::install()?;
    let mut sidecar = Sidecar::locate(workspace)?;
    let client = sidecar.client()?;
    let jobs = args.jobs.max(1);
    let multi = files.len() > 1;

    let mut results: Vec<(PathBuf, Result<ImportOutput>)> = Vec::with_capacity(files.len());
    for chunk in files.chunks(jobs) {
        let chunk_results: Vec<(PathBuf, Result<ImportOutput>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|file| {
                    let client = Arc::clone(&client);
                    let cancel = Arc::clone(&cancel);
                    let text_model = text_model.as_str();
                    let figure_model = figure_model.as_deref();
                    let destination = destination.as_str();
                    let analysis_prompt = args.analysis_prompt.as_deref();
                    let prompt = args.prompt.as_deref();
                    let concurrency = args.parallel.unwrap_or(4).clamp(1, 40);
                    scope.spawn(move || {
                        let request = ScanRequest {
                            file,
                            text_model,
                            figure_model,
                            reasoning: &args.reasoning,
                            analysis_prompt,
                            prompt,
                            concurrency,
                            no_layout: args.no_layout,
                            destination,
                            pages: args.pages.clone(),
                            cancel,
                        };
                        let mut progress =
                            |event: Progress| emit_progress(file, multi, cli.quiet, event);
                        (
                            file.clone(),
                            scan::run_scan(workspace, request, client, &mut progress),
                        )
                    })
                })
                .collect();
            handles
                .into_iter()
                .zip(chunk.iter())
                .map(|(handle, file)| {
                    handle.join().unwrap_or_else(|_| {
                        (
                            file.clone(),
                            Err(CliError::Message("scan worker panicked".to_string())),
                        )
                    })
                })
                .collect()
        });
        let stopped = chunk_results.iter().any(|(_, result)| scan_stopped(result));
        results.extend(chunk_results);
        if stopped {
            break;
        }
    }
    let started = results.len();
    for file in &files[started..] {
        results.push((file.clone(), Err(CliError::Message("not started because a preceding scan stopped; rerun the same files and destination to resume saved progress".to_string()))));
    }

    if !multi {
        let (_, result) = results.pop().expect("one result per file");
        let output = result?;
        let data = scan_data(workspace, &output);
        return output::success(format, "scan", &workspace.root.display().to_string(), data);
    }

    let produced = results.iter().filter(|(_, result)| result.is_ok()).count();
    let succeeded = results
        .iter()
        .filter(|(_, result)| matches!(result, Ok(out) if !out.partial && !out.cancelled))
        .count();
    if produced == 0 {
        let detail = results
            .iter()
            .find_map(|(file, result)| {
                result
                    .as_ref()
                    .err()
                    .map(|error| format!("{}: {error}", file.display()))
            })
            .unwrap_or_default();
        return Err(CliError::Message(format!(
            "all {} scans failed; {detail}",
            results.len()
        )));
    }
    let entries: Vec<Value> = results
        .iter()
        .map(|(file, result)| match result {
            Ok(output) => {
                let mut data = scan_data(workspace, output);
                data["file"] = json!(file.display().to_string());
                data["ok"] = json!(true);
                data
            }
            Err(error) => json!({
                "file": file.display().to_string(),
                "ok": false,
                "message": error.to_string(),
            }),
        })
        .collect();
    let data = json!({
        "message": format!(
            "scan results for {} file(s): {} completed, {} incomplete, {} failed/not started",
            results.len(),
            succeeded,
            produced - succeeded,
            results.len() - produced
        ),
        "results": entries,
    });
    output::success(format, "scan", &workspace.root.display().to_string(), data)
}

fn scan_stopped(result: &Result<ImportOutput>) -> bool {
    result
        .as_ref()
        .map_or(true, |output| output.partial || output.cancelled)
}

fn scan_data(workspace: &Workspace, output: &ImportOutput) -> Value {
    let rel = output
        .out_dir
        .strip_prefix(workspace.resources_dir())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    json!({
        "outDir": output.out_dir.display().to_string(),
        "rel": rel,
        "md": output.md_path.display().to_string(),
        "pages": output.pages,
        "figures": output.figures,
        "chars": output.chars,
        "partial": output.partial,
        "failedPage": output.failed_page,
        "failedPages": output.page_failures.iter().map(|failure| failure.page).collect::<Vec<_>>(),
        "failures": output.page_failures,
        "cancelled": output.cancelled,
        "message": output.error,
    })
}

fn emit_progress(file: &Path, multi: bool, quiet: bool, event: Progress) {
    if quiet {
        return;
    }
    let prefix = if multi {
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        format!("[{name}] ")
    } else {
        String::new()
    };
    let message = match event {
        Progress::Started { pages, cached } => format!("scan: {pages} page(s), {cached} cached"),
        Progress::RenderedPage { page, total } => format!("  rendered {page}/{total}"),
        Progress::LayoutPage {
            page,
            regions,
            figures,
            cached,
        } => format!(
            "  layout p{page}: {regions} regions, {figures} figures{}",
            if cached { " (cached)" } else { "" }
        ),
        Progress::LayoutUnavailable { reason } => format!("  layout unavailable: {reason}"),
        Progress::OcrBatch { start, end } => format!("  OCR batch pages {start}-{end}"),
        Progress::OcrRegionDone { .. } => return,
        Progress::OcrRegionFailed {
            page,
            region,
            message,
        } => format!("  p{page} region {region}: keeping image ({message})"),
        Progress::PageFailed { page, message } => {
            format!("  p{page} failed (checkpoint saved; continuing): {message}")
        }
        Progress::OcrPageDone {
            page,
            chars,
            cached,
        } => format!(
            "  p{page} OCR complete ({chars} chars){}",
            if cached { " (cached)" } else { "" }
        ),
        Progress::Analyzing { page, assets } => format!("  analyzing p{page}: {assets} asset(s)"),
        Progress::AnalysisFailed {
            page,
            assets,
            message,
        } => format!("  analysis failed p{page} ({assets} assets): {message}"),
        Progress::Assembling => "  assembling Markdown…".into(),
        Progress::Done {
            out_dir,
            pages,
            figures,
            partial,
            failed_page,
            failed_pages,
            cancelled,
            ..
        } => {
            let state = if cancelled {
                "cancelled"
            } else if partial {
                "incomplete"
            } else {
                "complete"
            };
            let mut detail = if failed_pages.is_empty() {
                String::new()
            } else {
                format!(
                    "; retry pages {}",
                    failed_pages
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            if cancelled {
                if let Some(page) = failed_page {
                    detail.push_str(&format!("; stopped at page {page}"));
                }
            }
            format!("  {state}: {pages} pages, {figures} figures{detail} → {out_dir}")
        }
    };
    crate::terminal::progress(format!("{prefix}{message}"));
}
