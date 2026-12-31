use std::collections::HashMap;
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::checkpoint::{reserve_scan_dir, ScanIdentity};
use crate::completion::CompletionWorkers;
#[cfg(test)]
use crate::completion::{complete_with_retry, COMPLETION_ATTEMPTS};

use image::RgbaImage;

use crate::analyze::{omitted_regions, order_regions};
use crate::assemble::{
    clean_region_text, group_bullets, normalize_analysis_alt, png_bytes, prepare_asset_crops,
    region_image, render_page_fragments, AssetCrop, RegionJob, RenderCtx,
};
use crate::client::CompletionClient;
use crate::error::{OcrError, Result};
use crate::layout::{acquire_detector, ensure_onnx_runtime, Region};
use crate::raster::PdfiumRasterizer;

mod full_page;

#[derive(Debug)]
pub struct OcrPermitPool {
    max: std::sync::atomic::AtomicUsize,
    live: std::sync::Mutex<usize>,
    cv: std::sync::Condvar,
}

/// RAII permit: releasing on drop, one in-flight request each.
pub struct OcrPermit<'a> {
    pool: &'a OcrPermitPool,
}

impl Drop for OcrPermit<'_> {
    fn drop(&mut self) {
        let mut live = self.pool.live.lock().unwrap();
        *live -= 1;
        self.pool.cv.notify_one();
    }
}

impl OcrPermitPool {
    #[must_use]
    pub fn new(max: usize) -> Self {
        Self {
            max: std::sync::atomic::AtomicUsize::new(max.max(1)),
            live: std::sync::Mutex::new(0),
            cv: std::sync::Condvar::new(),
        }
    }

    pub fn set_max(&self, max: usize) {
        self.max.store(max.max(1), std::sync::atomic::Ordering::Relaxed);
        self.cv.notify_all();
    }

    /// Blocks until a permit is free.
    pub fn acquire(&self) -> OcrPermit<'_> {
        let mut live = self.live.lock().unwrap();
        while *live >= self.max.load(std::sync::atomic::Ordering::Relaxed) {
            live = self.cv.wait(live).unwrap();
        }
        *live += 1;
        OcrPermit { pool: self }
    }

    /// A stopped batch must not wait indefinitely for another scan's permit.
    pub(crate) fn acquire_cancelable(&self, cancel: &AtomicBool) -> Option<OcrPermit<'_>> {
        let mut live = self.live.lock().unwrap();
        while *live >= self.max.load(Ordering::Relaxed) {
            if cancel.load(Ordering::Relaxed) { return None; }
            live = self.cv.wait_timeout(live, Duration::from_millis(50)).unwrap().0;
        }
        if cancel.load(Ordering::Relaxed) { return None; }
        *live += 1;
        Some(OcrPermit { pool: self })
    }
}

#[cfg(target_os = "android")]
const MODEL_FILE: &str = "libppdoclayoutv3.so";
#[cfg(not(target_os = "android"))]
const MODEL_FILE: &str = "PP-DocLayoutV3.onnx";

/// ONNX Runtime library file name inside the models dir.
#[cfg(target_os = "windows")]
const ORT_DLL_FILE: &str = "onnxruntime.dll";
#[cfg(not(target_os = "windows"))]
const ORT_DLL_FILE: &str = "libonnxruntime.so";

/// PDFium library file name inside the models dir.
#[cfg(target_os = "windows")]
const PDFIUM_DLL_FILE: &str = "pdfium.dll";
#[cfg(not(target_os = "windows"))]
const PDFIUM_DLL_FILE: &str = "libpdfium.so";

/// Platform file name of the layout model (see [`MODEL_FILE`]).
pub fn layout_model_file_name() -> &'static str {
    MODEL_FILE
}

/// Platform file name of the ONNX Runtime library (see [`ORT_DLL_FILE`]).
pub fn ort_library_file_name() -> &'static str {
    ORT_DLL_FILE
}

/// Platform file name of the PDFium library (see [`PDFIUM_DLL_FILE`]).
pub fn pdfium_library_file_name() -> &'static str {
    PDFIUM_DLL_FILE
}

/// Independent configuration for optional asset image analysis.
#[derive(Debug, Clone)]
pub struct ImageAnalysisOptions {
    /// Model key passed to the completion client (`provider/modelId`).
    pub model: String,
    /// Prompt sent for each detected figure, chart, image, or table.
    pub prompt: String,
}

/// Options for one import job.
#[derive(Clone)]
pub struct ImportOptions {
    pub client: Arc<dyn CompletionClient>,
    pub ocr_model: String,
    /// Prompt sent with each uncached region OCR request.
    pub ocr_prompt: String,
    pub analysis: Option<ImageAnalysisOptions>,
    /// Render DPI for PDFs (300 like the reference).
    pub dpi: u32,
    /// Downscale pages to this max side in pixels (0 = keep full size).
    pub max_side: u32,
    /// Parallel region OCR requests, or whole pages when `no_layout` is set.
    pub concurrency: usize,
    pub no_layout: bool,
    /// Directory holding the runtime dependencies (model + dlls).
    pub models_dir: PathBuf,
    /// Directory where results are written (`db/resources`).
    pub output_dir: PathBuf,
    /// 1-based page numbers to process (None = all pages).
    pub pages: Option<Vec<u32>>,
    pub cancel: Option<Arc<AtomicBool>>,
    /// Optional process-wide budget for OCR and analysis HTTP requests.
    pub permits: Option<std::sync::Arc<OcrPermitPool>>,
}

impl ImportOptions {
    /// Options for `client` with the built-in defaults.
    #[must_use]
    pub fn new(client: Arc<dyn CompletionClient>) -> Self {
        Self {
            client,
            ocr_model: crate::ocr::MODEL.to_string(),
            ocr_prompt: crate::ocr::REGION_PROMPT.to_string(),
            analysis: None,
            dpi: 300,
            max_side: 2048,
            concurrency: 4,
            no_layout: false,
            models_dir: PathBuf::new(),
            output_dir: PathBuf::new(),
            pages: None,
            cancel: None,
            permits: None,
        }
    }
}

/// The result of a completed import.
#[derive(Debug, Clone)]
pub struct ImportOutput {
    /// The result directory (contains `content.md`, `assets/` and the cache).
    pub out_dir: PathBuf,
    /// The markdown file (partial when `partial` is set).
    pub md_path: PathBuf,
    /// Number of fully completed pages (not the requested count on failure).
    pub pages: usize,
    pub figures: usize,
    /// Total characters OCR'd (cached + fresh).
    pub chars: usize,
    pub partial: bool,
    /// First failed page, or the page at which cancellation stopped the run.
    pub failed_page: Option<u32>,
    pub page_failures: Vec<PageFailure>,
    /// True when the run was stopped by the user (partial output written).
    pub cancelled: bool,
    /// The failure message, if any.
    pub error: Option<String>,
}

/// A failed page, persisted separately from completed OCR in the journal.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PageFailure {
    pub page: u32,
    pub message: String,
}

impl PageFailure {
    fn checkpoint(
        &self,
        namespace: Option<&str>,
        cache: &mut HashMap<String, String>,
        pending: &mut Vec<(String, String)>,
        path: &Path,
        emit: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        record(cache, pending, page_failure_key(self.page, namespace), self.message.clone());
        flush_cache(path, pending)?;
        emit(Progress::PageFailed { page: self.page, message: self.message.clone() });
        Ok(())
    }

    fn markdown(&self) -> String {
        let message = self.message.replace("--", "—").replace('<', "&lt;").replace('>', "&gt;");
        format!("> **SCAN INCOMPLETE: page {} failed.** Rerun the same scan to retry.\n\n<!-- {message} -->", self.page)
    }
}

/// Progress events emitted during an import.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Progress {
    Started { pages: usize, cached: usize },
    /// A page was rendered (PDFs only).
    RenderedPage { page: usize, total: usize },
    LayoutPage {
        page: usize,
        regions: usize,
        figures: usize,
        cached: bool,
    },
    LayoutUnavailable { reason: String },
    /// An OCR batch started (pages are 1-based).
    OcrBatch { start: usize, end: usize },
    OcrRegionDone { page: usize, done: usize, total: usize },
    OcrRegionFailed {
        page: usize,
        region: usize,
        message: String,
    },
    /// A page failed and was checkpointed; later pages can still proceed.
    PageFailed { page: u32, message: String },
    OcrPageDone { page: usize, chars: usize, cached: bool },
    /// Figures & Tables analysis started for a page with `assets` crops.
    Analyzing { page: usize, assets: usize },
    AnalysisFailed {
        page: usize,
        assets: usize,
        message: String,
    },
    /// Assembling the final markdown.
    Assembling,
    /// Everything finished (or the partial result was written).
    Done {
        out_dir: String,
        pages: usize,
        figures: usize,
        chars: usize,
        partial: bool,
        failed_page: Option<u32>,
        failed_pages: Vec<u32>,
        cancelled: bool,
    },
}

/// True when the user requested a stop.
fn is_cancelled(opts: &ImportOptions) -> bool {
    opts.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
}

struct PageData {
    img: RgbaImage,
    ordered: Vec<Region>,
    omitted: std::collections::HashSet<usize>,
}

type Prefetched = (usize, Result<(PageData, Option<String>)>);

struct DetectorState {
    /// True once the warm-up thread was joined / acquisition attempted.
    tried: bool,
    /// Why layout is unavailable (missing model/runtime), if so.
    failure: Option<String>,
    model_thread: Option<std::thread::JoinHandle<std::result::Result<(), String>>>,
    resolved_model: Option<PathBuf>,
}

pub fn run_import(
    input: &Path,
    opts: &ImportOptions,
    emit: &mut dyn FnMut(Progress),
) -> Result<ImportOutput> {
    let ext = input
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let is_pdf = ext == "pdf";
    let base = sanitize_stem(input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
    let identity = ScanIdentity::read(input, opts.dpi, opts.max_side)?.with_no_layout(opts.no_layout);
    let dir_lock = reserve_scan_dir(&opts.output_dir, &base, &identity)?;
    let out_dir = dir_lock.dir.clone();
    let assets_dir = out_dir.join("assets");
    std::fs::create_dir_all(&assets_dir)
        .map_err(|e| OcrError::Output(format!("could not create {out_dir:?}: {e}")))?;

    let analysis_namespace = opts
        .analysis
        .as_ref()
        .map(|analysis| analysis_cache_namespace(&analysis.model, effective_analysis_prompt(&analysis.prompt)));
    let cache_path = out_dir.join("ocr_cache.jsonl");
    let legacy_cache_path = out_dir.join("ocr_cache.json");
    let mut cache: HashMap<String, String> = load_cache(&cache_path, &legacy_cache_path);
    let mut pending_cache: Vec<(String, String)> = Vec::new();

    let rasterizer: Option<PdfiumRasterizer> = if is_pdf {
        let bytes = std::fs::read(input)
            .map_err(|e| OcrError::Input(format!("Could not read the file: {e}")))?;
        let pdfium_dll = resolve_in_models(&opts.models_dir, PDFIUM_DLL_FILE, "DOCFOO_PDFIUM_DLL")?;
        Some(PdfiumRasterizer::new(bytes, opts.dpi, &pdfium_dll)?)
    } else {
        None
    };
    let total: usize = match &rasterizer {
        Some(r) => r.page_count() as usize,
        None => 1,
    };
    let wanted: Vec<usize> = match &opts.pages {
        Some(list) => list
            .iter()
            .copied()
            .filter(|p| (1..=total as u32).contains(p))
            .map(|p| p as usize)
            .collect(),
        None => (1..=total).collect(),
    };
    if opts.no_layout {
        return full_page::run(
            out_dir, &wanted, opts, cache,
            |page| read_page(page, rasterizer.as_ref(), input, opts),
            is_pdf.then_some(total), emit,
        );
    }
    let need_layout = wanted.iter().any(|p| {
        !page_is_cached(&cache, *p as u32, analysis_namespace.as_deref())
            && cache.get(&page_layout_key(*p as u32))
                .and_then(|value| serde_json::from_str::<Vec<Region>>(value).ok()).is_none()
    });
    emit(Progress::Started {
        pages: total,
        cached: wanted
            .iter()
            .filter(|p| page_is_cached(&cache, **p as u32, analysis_namespace.as_deref()))
            .count(),
    });

    let mut cancelled = false;
    let mut partial: Option<(u32, String)> = None;
    let mut page_failures: Vec<PageFailure> = Vec::new();

    let model_res: std::result::Result<PathBuf, String> =
        resolve_in_models(&opts.models_dir, MODEL_FILE, "DOCFOO_LAYOUT_MODEL").map_err(|e| e.to_string());
    let resolved_model = model_res.clone().ok();
    let mut layout_failure: Option<String> = None;
    // Resuming cached layouts needs no model load even if OCR is unfinished.
    let model_thread = match (need_layout, model_res) {
        (false, _) => None,
        (true, Ok(model_path)) => {
            let ort_dll = resolve_in_models(&opts.models_dir, ORT_DLL_FILE, "DOCFOO_ORT_DLL");
            let model_path_clone = model_path.clone();
            Some(std::thread::spawn(move || {
                ensure_onnx_runtime(&ort_dll.map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                acquire_detector(&model_path_clone).map(|_| ()).map_err(|e| e.to_string())
            }))
        }
        (true, Err(e)) => {
            layout_failure = Some(e);
            None
        }
    };
    let mut det = DetectorState {
        tried: false,
        failure: layout_failure,
        model_thread,
        resolved_model,
    };

    let md_path = out_dir.join("content.md");
    let mut md_file = std::io::BufWriter::new(
        std::fs::File::create(&md_path)
            .map_err(|e| OcrError::Output(format!("could not create content.md: {e}")))?,
    );
    let mut md_pages_written = 0usize;

    let concurrency = opts.concurrency.max(1);
    let model = opts.ocr_model.clone();
    let prompt = opts.ocr_prompt.clone();
    let client = Arc::clone(&opts.client);

    let mut ctx = RenderCtx::default();
    let mut total_chars = 0usize;
    let mut completed_pages = 0usize;
    let mut completed_figures = 0usize;

    let mut prefetched: Option<Prefetched> = None;

    'pages: for &p in &wanted {
        if is_cancelled(opts) {
            cancelled = true;
            partial = Some((p as u32, "Stopped by user".to_string()));
            break 'pages;
        }
        // Do not retry a duplicated failed --pages entry within this run.
        if let Some(failure) = page_failures.iter().find(|failure| failure.page == p as u32) {
            append_page_md(&mut md_file, &mut md_pages_written, &failure.markdown())
                .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
            md_file.flush().map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
            continue;
        }
        if page_is_cached(&cache, p as u32, analysis_namespace.as_deref()) {
            let md = cache
                .get(&page_md_key(p as u32, analysis_namespace.as_deref()))
                .cloned()
                .unwrap_or_default();
            if !md.is_empty() {
                append_page_md(&mut md_file, &mut md_pages_written, &md)
                    .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
            }
            let chars: usize = cache
                .get(&page_chars_key(p as u32))
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let regions: usize = cache
                .get(&page_regions_key(p as u32))
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let figures: usize = cache
                .get(&page_layout_key(p as u32))
                .and_then(|serialized| serde_json::from_str::<Vec<Region>>(serialized).ok())
                .map(|found| {
                    let omitted = omitted_regions(&found);
                    count_figures(&found, &omitted)
                })
                .or_else(|| {
                    cache
                        .get(&page_figures_key(p as u32))
                        .and_then(|s| s.parse().ok())
                })
                .unwrap_or(0);
            ctx.figure_n = cache
                .get(&page_figure_n_key(p as u32))
                .and_then(|s| s.parse().ok())
                .unwrap_or(ctx.figure_n);
            ctx.table_n = cache
                .get(&page_table_n_key(p as u32))
                .and_then(|s| s.parse().ok())
                .unwrap_or(ctx.table_n);
            ctx.region_n = cache.get(&page_region_n_key(p as u32)).and_then(|s| s.parse().ok()).unwrap_or(ctx.region_n);
            md_file.flush().map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
            total_chars += chars;
            emit(Progress::LayoutPage { page: p, regions, figures, cached: true });
            emit(Progress::OcrPageDone { page: p, chars, cached: true });
            completed_pages += 1;
            completed_figures += figures;
            continue;
        }
        let prepared = match prefetched.take() {
            Some((q, ready)) if q == p => ready,
            _ => prepare_page(p, total, &mut det, rasterizer.as_ref(), input, opts, &cache, emit),
        };
        let (page_data, layout_entry) = match prepared {
            Ok(page) => page,
            Err(error) => {
                let failure = PageFailure { page: p as u32, message: error.to_string() };
                failure.checkpoint(analysis_namespace.as_deref(), &mut cache, &mut pending_cache, &cache_path, emit)?;
                append_page_md(&mut md_file, &mut md_pages_written, &failure.markdown())
                    .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
                md_file.flush().map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
                page_failures.push(failure);
                continue 'pages;
            }
        };
        if let Some(serialized) = layout_entry {
            record(&mut cache, &mut pending_cache, page_layout_key(p as u32), serialized);
        }
        flush_cache(&cache_path, &mut pending_cache)?;
        let PageData { img: page_img, ordered, omitted } = page_data;

        // region index -> transcription for THIS page (dropped with it)
        let mut region_texts: HashMap<usize, String> = HashMap::new();
        let mut failed_regions: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let jobs: Vec<(usize, String, Arc<Vec<u8>>)> = ordered
            .iter()
            .enumerate()
            .filter(|(idx, r)| !omitted.contains(idx) && r.label != "reference" && r.label != "inline_formula" && !crate::assemble::is_asset_region(r))
            .map(|(idx, r)| {
                let key = region_cache_key(p as u32, r);
                let img = region_image(&RegionJob { region: r, page: &page_img });
                (idx, key, Arc::new(png_bytes(&img)))
            })
            .collect();
        emit(Progress::OcrBatch { start: p, end: p });
        let mut chars = 0usize;
        let page_parts = jobs.len();
        let mut parts_done = 0usize;
        // serve cached regions without any API call
        let mut to_fetch: Vec<(usize, String, Arc<Vec<u8>>)> = Vec::new();
        for (idx, key, png) in jobs {
            if let Some(text) = cache.get(&key) {
                chars += text.len();
                parts_done += 1;
                region_texts.insert(idx, text.clone());
                if text.trim().is_empty() { failed_regions.insert(idx); }
            } else {
                to_fetch.push((idx, key, png));
            }
        }
        if page_parts > 0 {
            emit(Progress::OcrRegionDone { page: p, done: parts_done, total: page_parts });
        }
        let has_requests = !to_fetch.is_empty();
        let workers = CompletionWorkers::spawn(
            to_fetch, Arc::clone(&client), model.clone(), prompt.clone(), concurrency,
            opts.cancel.clone(), opts.permits.clone(),
        );
        if has_requests {
            let after = wanted.iter().position(|&x| x == p).map_or(wanted.len(), |i| i + 1);
            prefetched = wanted[after..].iter().copied()
                .find(|&q| !page_is_cached(&cache, q as u32, analysis_namespace.as_deref()))
                .filter(|_| !is_cancelled(opts))
                .map(|q| (q, prepare_page(q, total, &mut det, rasterizer.as_ref(), input, opts, &cache, emit)));
        }
        let batch = workers.collect(opts.cancel.as_deref(), |idx, key, result| {
            let text = match result {
                Ok(text) => clean_region_text(&text),
                Err(OcrError::EmptyResponse) => {
                    failed_regions.insert(idx);
                    emit(Progress::OcrRegionFailed { page: p, region: idx, message: "No usable text returned; keeping the scanned region.".to_string() });
                    String::new()
                }
                Err(_) => return Ok(()),
            };
            chars += text.len();
            record(&mut cache, &mut pending_cache, key, text.clone());
            flush_cache(&cache_path, &mut pending_cache)?;
            region_texts.insert(idx, text);
            parts_done += 1;
            emit(Progress::OcrRegionDone { page: p, done: parts_done, total: page_parts });
            Ok(())
        })?;
        if let Some(error) = batch.error {
            let failure = PageFailure { page: p as u32, message: error };
            failure.checkpoint(analysis_namespace.as_deref(), &mut cache, &mut pending_cache, &cache_path, emit)?;
            append_page_md(&mut md_file, &mut md_pages_written, &failure.markdown())
                .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
            md_file.flush().map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
            page_failures.push(failure);
            continue 'pages;
        }
        if batch.cancelled {
            cancelled = true;
            partial = Some((p as u32, "Stopped by user".to_string()));
            break 'pages;
        }
        let asset_crops = prepare_asset_crops(
            p as u32,
            &ordered,
            &omitted,
            &failed_regions,
            &page_img,
            &mut ctx,
            &assets_dir,
        )?;
        let mut asset_descriptions: HashMap<usize, String> = HashMap::new();
        if let Some(analysis) = opts.analysis.as_ref() {
            let asset_total = asset_crops.len();
            if asset_total > 0 {
                emit(Progress::Analyzing { page: p, assets: asset_total });
            }
            let analysis_cache: HashMap<String, String> = asset_crops.iter().filter_map(|asset| {
                let key = analysis_cache_key(asset, &analysis.model, effective_analysis_prompt(&analysis.prompt));
                cache.get(&key).map(|value| (key, value.clone()))
            }).collect();
            let analysis_result = analyze_assets(
                &asset_crops, analysis, &analysis_cache, &client, concurrency,
                opts.cancel.clone(), opts.permits.clone(),
                &mut |key, value| {
                    record(&mut cache, &mut pending_cache, key, value);
                    flush_cache(&cache_path, &mut pending_cache)
                },
            )?;
            asset_descriptions = analysis_result.descriptions;
            if let Some(error) = analysis_result.error {
                let failure = PageFailure { page: p as u32, message: error };
                failure.checkpoint(analysis_namespace.as_deref(), &mut cache, &mut pending_cache, &cache_path, emit)?;
                append_page_md(&mut md_file, &mut md_pages_written, &failure.markdown())
                    .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
                md_file.flush().map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
                page_failures.push(failure);
                continue 'pages;
            }
            if analysis_result.cancelled {
                cancelled = true;
                partial = Some((p as u32, "Stopped by user".to_string()));
                break 'pages;
            }
            if analysis_result.empty > 0 {
                emit(Progress::AnalysisFailed { page: p, assets: analysis_result.empty, message: "No usable description returned; keeping generic image alt text.".to_string() });
            }
        }

        // assemble this page immediately and append it to content.md
        let ocr = |idx: usize, _r: &Region| -> Result<String> {
            region_texts.get(&idx).cloned().ok_or_else(|| {
                OcrError::Other(format!("page {p}: region {idx} missing OCR result"))
            })
        };
        let frags = render_page_fragments(
            &ordered,
            &omitted,
            &ocr,
            &asset_crops,
            &asset_descriptions,
            "assets",
        )?;
        let frags = group_bullets(frags);
        if !frags.is_empty() {
            append_page_md(&mut md_file, &mut md_pages_written, &frags.join("\n\n"))
                .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
        }
        let page_figures = count_figures(&ordered, &omitted);
        record(&mut cache, &mut pending_cache, page_md_key(p as u32, analysis_namespace.as_deref()), frags.join("\n\n"));
        record(&mut cache, &mut pending_cache, page_failure_key(p as u32, analysis_namespace.as_deref()), String::new());
        record(&mut cache, &mut pending_cache, page_chars_key(p as u32), chars.to_string());
        record(&mut cache, &mut pending_cache, page_regions_key(p as u32), ordered.len().to_string());
        record(&mut cache, &mut pending_cache, page_figures_key(p as u32), page_figures.to_string());
        record(&mut cache, &mut pending_cache, page_figure_n_key(p as u32), ctx.figure_n.to_string());
        record(&mut cache, &mut pending_cache, page_table_n_key(p as u32), ctx.table_n.to_string());
        record(&mut cache, &mut pending_cache, page_region_n_key(p as u32), ctx.region_n.to_string());
        total_chars += chars;
        md_file.flush().map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
        flush_cache(&cache_path, &mut pending_cache)?;
        completed_pages += 1;
        completed_figures += page_figures;
        emit(Progress::OcrPageDone { page: p, chars, cached: false });
    }

    // reap the warm-up thread when no page ended up needing detection
    if !det.tried {
        if let Some(handle) = det.model_thread.take() {
            let _ = handle.join();
        }
    }
    // persist anything not yet journaled (cancel/failure exits land here)
    flush_cache(&cache_path, &mut pending_cache)?;

    if partial.is_none() && rasterizer.is_some() {
        emit(Progress::RenderedPage { page: total, total });
    }

    finish_import(ImportOutput {
        out_dir,
        md_path,
        pages: completed_pages,
        figures: completed_figures,
        chars: total_chars,
        partial: partial.is_some(),
        failed_page: partial.as_ref().map(|(p, _)| *p),
        page_failures,
        cancelled,
        error: partial.map(|(_, m)| m),
    }, &mut md_file, emit)
}

/// Both scan modes share partial-output markers and the final progress contract.
fn finish_import(
    mut out: ImportOutput,
    md_file: &mut impl Write,
    emit: &mut dyn FnMut(Progress),
) -> Result<ImportOutput> {
    if let Some(first) = out.page_failures.first() {
        out.partial = true;
        out.failed_page.get_or_insert(first.page);
        out.error.get_or_insert_with(|| first.message.clone());
    }
    emit(Progress::Assembling);
    if let (Some(failed_page), Some(message)) = (out.failed_page, &out.error) {
        let message = message.replace("--", "—").replace('<', "&lt;").replace('>', "&gt;");
        let comment = if out.cancelled {
            format!(
                "\n\n<!-- SCAN STOPPED: page {failed_page} ({message}). \
                 Run the scan again to continue from where it stopped. -->\n"
            )
        } else {
            format!(
                "\n\n<!-- SCAN INCOMPLETE: page {failed_page} failed ({message}). \
                 Run the same scan again to retry failed pages; completed pages are reused. -->\n"
            )
        };
        md_file
            .write_all(comment.as_bytes())
            .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
    }
    md_file
        .flush()
        .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;

    emit(Progress::Done {
        out_dir: out.out_dir.to_string_lossy().to_string(),
        pages: out.pages,
        figures: out.figures,
        chars: out.chars,
        partial: out.partial,
        failed_page: out.failed_page,
        failed_pages: out.page_failures.iter().map(|failure| failure.page).collect(),
        cancelled: out.cancelled,
    });
    Ok(out)
}

struct AnalysisBatch {
    descriptions: HashMap<usize, String>,
    empty: usize,
    cancelled: bool,
    error: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn analyze_assets(
    assets: &[AssetCrop],
    config: &ImageAnalysisOptions,
    cache: &HashMap<String, String>,
    client: &Arc<dyn CompletionClient>,
    concurrency: usize,
    cancel: Option<Arc<AtomicBool>>,
    permits: Option<Arc<OcrPermitPool>>,
    on_record: &mut dyn FnMut(String, String) -> Result<()>,
) -> Result<AnalysisBatch> {
    let mut descriptions = HashMap::new();
    let mut empty = 0;
    let mut jobs = Vec::new();
    let prompt = effective_analysis_prompt(&config.prompt);
    for asset in assets {
        let key = analysis_cache_key(asset, &config.model, prompt);
        if let Some(description) = cache.get(&key) {
            if description.trim().is_empty() { empty += 1; }
            else { descriptions.insert(asset.region_index, description.clone()); }
        } else {
            jobs.push((asset.region_index, key, Arc::clone(&asset.bytes)));
        }
    }
    let workers = CompletionWorkers::spawn(
        jobs, Arc::clone(client), config.model.clone(), prompt.to_string(),
        concurrency, cancel.clone(), permits,
    );
    let status = workers.collect(cancel.as_deref(), |idx, key, result| {
        let description = match result {
            Ok(text) => normalize_analysis_alt(&clean_region_text(&text)),
            Err(OcrError::EmptyResponse) => { empty += 1; String::new() },
            Err(_) => return Ok(()),
        };
        on_record(key, description.clone())?;
        if !description.is_empty() { descriptions.insert(idx, description); }
        Ok(())
    })?;
    Ok(AnalysisBatch { descriptions, empty, cancelled: status.cancelled, error: status.error })
}

fn fnv1a(parts: &[&[u8]]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for part in parts {
        for byte in *part {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn effective_analysis_prompt(prompt: &str) -> &str {
    let trimmed = prompt.trim();
    if trimmed.is_empty() { crate::ocr::IMAGE_ANALYSIS_PROMPT } else { trimmed }
}

fn analysis_cache_namespace(model: &str, prompt: &str) -> String {
    format!("{:016x}", fnv1a(&[model.as_bytes(), prompt.as_bytes()]))
}

fn analysis_cache_key(asset: &AssetCrop, model: &str, prompt: &str) -> String {
    let kind = match asset.kind {
        crate::assemble::AssetKind::Figure => b"figure".as_slice(),
        crate::assemble::AssetKind::Table => b"table".as_slice(),
        crate::assemble::AssetKind::Region => b"region".as_slice(),
    };
    format!("analysis_v1_{:016x}", fnv1a(&[kind, model.as_bytes(), prompt.as_bytes(), asset.bytes.as_slice()]))
}

#[allow(clippy::too_many_arguments)]
fn prepare_page(
    page: usize,
    total: usize,
    det: &mut DetectorState,
    rasterizer: Option<&PdfiumRasterizer>,
    input: &Path,
    opts: &ImportOptions,
    cache: &HashMap<String, String>,
    emit: &mut dyn FnMut(Progress),
) -> Result<(PageData, Option<String>)> {
    let img = read_page(page, rasterizer, input, opts)?;
    if rasterizer.is_some() {
        emit(Progress::RenderedPage { page, total });
    }

    let mut ordered: Option<Vec<Region>> = None;
    let mut omitted = std::collections::HashSet::new();
    let mut journal_entry: Option<String> = None;
    if let Some(stored) = cache.get(&page_layout_key(page as u32)) {
        if let Ok(found) = serde_json::from_str::<Vec<Region>>(stored) {
            omitted = omitted_regions(&found);
            emit(Progress::LayoutPage {
                page,
                regions: found.len(),
                figures: count_figures(&found, &omitted),
                cached: true,
            });
            ordered = Some(found);
        }
    }
    if ordered.is_none() {
        ensure_detector(det, emit);
        let acquired = if det.failure.is_none() {
            det.resolved_model.as_deref().map(acquire_detector)
        } else {
            None
        };
        match acquired {
            Some(Ok(mut guard)) => {
                let rgb = rgba_to_rgb(&img);
                let detected = guard.detect_image(&rgb).map_err(|e| match e {
                    OcrError::LayoutInference { page: _, message } => OcrError::LayoutInference {
                        page: page as u32,
                        message,
                    },
                    other => other,
                })?;
                let found = order_regions(detected);
                omitted = omitted_regions(&found);
                let serialized = serde_json::to_string(&found).unwrap_or_default();
                emit(Progress::LayoutPage {
                    page,
                    regions: found.len(),
                    figures: count_figures(&found, &omitted),
                    cached: false,
                });
                ordered = Some(found);
                journal_entry = Some(serialized);
            }
            Some(Err(e)) => {
                det.failure = Some(e.to_string());
                emit(Progress::LayoutUnavailable { reason: e.to_string() });
            }
            None => {} // layout unavailable — the page proceeds without regions
        }
    }
    let ordered = ordered.filter(|regions| !regions.is_empty()).unwrap_or_else(|| vec![crate::layout::Region {
        kind: crate::layout::RegionKind::Text, label: "text".to_string(),
        confidence: 1.0, bbox: [0.0, 0.0, img.width() as f32, img.height() as f32], order: 0,
    }]);
    Ok((
        PageData {
            img,
            ordered,
            omitted,
        },
        journal_entry,
    ))
}

/// Render/load one full page without touching the layout model or runtime.
fn read_page(
    page: usize,
    rasterizer: Option<&PdfiumRasterizer>,
    input: &Path,
    opts: &ImportOptions,
) -> Result<RgbaImage> {
    let rgba = match rasterizer {
        Some(rasterizer) => rasterizer.render_page((page - 1) as u32)?,
        None => image::open(input)
            .map_err(|e| OcrError::Input(format!("Could not read the image: {e}")))?
            .to_rgba8(),
    };
    Ok(downscale_if_needed(rgba, opts.max_side))
}

fn ensure_detector(det: &mut DetectorState, emit: &mut dyn FnMut(Progress)) {
    if det.tried {
        return;
    }
    det.tried = true;
    if let Some(handle) = det.model_thread.take() {
        match handle.join() {
            Ok(Ok(())) => {},
            Ok(Err(reason)) => det.failure = Some(reason),
            Err(_) => det.failure = Some("layout worker stopped unexpectedly".to_string()),
        }
    }
    if let Some(reason) = &det.failure {
        emit(Progress::LayoutUnavailable { reason: reason.clone() });
    }
}

fn region_cache_key(page_no: u32, r: &Region) -> String {
    fn round1(v: f32) -> f32 {
        (v * 10.0).round_ties_even() / 10.0
    }
    format!(
        "[{}, \"{}\", {:.1}, {:.1}, {:.1}, {:.1}]",
        page_no,
        r.label,
        round1(r.bbox[0]),
        round1(r.bbox[1]),
        round1(r.bbox[2]),
        round1(r.bbox[3])
    )
}

fn page_md_key(page_no: u32, analysis_namespace: Option<&str>) -> String {
    match analysis_namespace {
        Some(namespace) => format!("page_md_{page_no}_analysis_{namespace}"),
        None => format!("page_md_{page_no}"),
    }
}

fn page_failure_key(page_no: u32, analysis_namespace: Option<&str>) -> String {
    format!("{}_failure", page_md_key(page_no, analysis_namespace))
}

fn page_is_cached(
    cache: &HashMap<String, String>,
    page_no: u32,
    analysis_namespace: Option<&str>,
) -> bool {
    cache.contains_key(&page_md_key(page_no, analysis_namespace))
        && cache.get(&page_failure_key(page_no, analysis_namespace)).is_none_or(String::is_empty)
}

fn page_chars_key(page_no: u32) -> String {
    format!("page_chars_{page_no}")
}

fn page_regions_key(page_no: u32) -> String {
    format!("page_regions_{page_no}")
}

fn page_layout_key(page_no: u32) -> String {
    format!("page_layout_{page_no}")
}

fn page_figures_key(page_no: u32) -> String {
    format!("page_figures_{page_no}")
}

fn page_figure_n_key(page_no: u32) -> String {
    format!("page_figure_n_{page_no}")
}

fn page_table_n_key(page_no: u32) -> String {
    format!("page_table_n_{page_no}")
}

fn page_region_n_key(page_no: u32) -> String {
    format!("page_region_n_{page_no}")
}

fn load_cache(journal: &Path, legacy: &Path) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = std::fs::read_to_string(legacy)
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, String>>(&s).ok())
        .unwrap_or_default();
    if let Ok(file) = std::fs::File::open(journal) {
        for line in std::io::BufReader::new(file).split(b'\n').map_while(std::result::Result::ok) {
            if let Ok((key, value)) = serde_json::from_slice::<(String, String)>(&line) {
                map.insert(key, value);
            }
        }
    }
    map
}

fn flush_cache(journal: &Path, pending: &mut Vec<(String, String)>) -> Result<()> {
    if pending.is_empty() { return Ok(()); }
    let save = || -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().create(true).read(true).append(true).open(journal)?;
        let len = file.metadata()?.len();
        if len > 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            if last[0] != b'\n' { file.write_all(b"\n")?; }
        }
        let mut buf = Vec::new();
        for record in pending.iter() {
            serde_json::to_writer(&mut buf, record)?;
            buf.push(b'\n');
        }
        file.write_all(&buf)?;
        file.sync_data()
    };
    save().map_err(|e| OcrError::Output(format!("could not save OCR checkpoint {}: {e}", journal.display())))?;
    pending.clear();
    Ok(())
}

fn record(
    cache: &mut HashMap<String, String>,
    pending: &mut Vec<(String, String)>,
    key: String,
    value: String,
) {
    cache.insert(key.clone(), value.clone());
    pending.push((key, value));
}

fn append_page_md(
    file: &mut impl std::io::Write,
    pages_written: &mut usize,
    md: &str,
) -> std::io::Result<()> {
    if *pages_written > 0 {
        file.write_all(b"\n\n---\n\n")?;
    }
    file.write_all(md.as_bytes())?;
    *pages_written += 1;
    Ok(())
}

fn count_figures(ordered: &[Region], omitted: &std::collections::HashSet<usize>) -> usize {
    ordered
        .iter()
        .enumerate()
        .filter(|(idx, r)| crate::assemble::is_asset_region(r) && !omitted.contains(idx))
        .count()
}

fn rgba_to_rgb(rgba: &RgbaImage) -> image::RgbImage {
    let mut out = image::RgbImage::new(rgba.width(), rgba.height());
    for (x, y, dst) in out.enumerate_pixels_mut() {
        let src = rgba.get_pixel(x, y);
        *dst = image::Rgb([src[0], src[1], src[2]]);
    }
    out
}

fn downscale_if_needed(rgba: RgbaImage, max_side: u32) -> RgbaImage {
    if max_side == 0 {
        return rgba;
    }
    let (w, h) = (rgba.width(), rgba.height());
    let max = w.max(h);
    if max <= max_side {
        return rgba;
    }
    let scale = f64::from(max_side) / f64::from(max);
    let nw = ((f64::from(w) * scale).round()).max(1.0) as u32;
    let nh = ((f64::from(h) * scale).round()).max(1.0) as u32;
    crate::preprocess::resize_fixed_point(&rgba, nw, nh)
}

pub fn warm_layout(models_dir: &Path) -> Result<()> {
    let model = resolve_in_models(models_dir, MODEL_FILE, "DOCFOO_LAYOUT_MODEL")?;
    let ort_dll = resolve_in_models(models_dir, ORT_DLL_FILE, "DOCFOO_ORT_DLL")?;
    ensure_onnx_runtime(&ort_dll)?;
    acquire_detector(&model).map(|_| ())
}

/// Resolve a models-dir file, honoring an env-var override.
fn resolve_in_models(models_dir: &Path, file: &str, env: &str) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
    }
    let p = models_dir.join(file);
    if p.is_file() {
        return Ok(p);
    }
    Err(OcrError::MissingDependency(format!(
        "The document scanner could not find {}. Run `docfoo setup` to install scanning dependencies.",
        p.display()
    )))
}

#[must_use]
pub fn sanitize_stem(stem: String) -> String {
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        "document".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::RegionKind;

    #[test]
    fn cache_key_is_stable_and_distinct() {
        let a = Region {
            kind: RegionKind::Text,
            label: "text".to_string(),
            confidence: 0.9,
            bbox: [100.04, 200.06, 300.0, 400.0],
            order: 1,
        };
        let b = Region {
            kind: RegionKind::Text,
            label: "text".to_string(),
            confidence: 0.9,
            bbox: [100.05, 200.15, 300.0, 400.0],
            order: 2,
        };
        let k1 = region_cache_key(7, &a);
        let k2 = region_cache_key(7, &b);
        assert_eq!(k1, "[7, \"text\", 100.0, 200.1, 300.0, 400.0]");
        assert_ne!(k1, k2); // half-to-even rounding separates .04/.05
        assert_ne!(k1, region_cache_key(8, &a));
    }

    #[test]
    fn cache_journal_roundtrip_and_legacy_merge() {
        let dir = std::env::temp_dir().join("docfoo-cache-journal-test");
        std::fs::create_dir_all(&dir).unwrap();
        let journal = dir.join("ocr_cache.jsonl");
        let legacy = dir.join("ocr_cache.json");
        let _ = std::fs::remove_file(&journal);
        let _ = std::fs::remove_file(&legacy);

        // legacy single-JSON file loads as the base layer
        std::fs::write(&legacy, r#"{"a":"1"}"#).unwrap();
        let loaded = load_cache(&journal, &legacy);
        assert_eq!(loaded.get("a").map(String::as_str), Some("1"));

        let mut pending = vec![("b".to_string(), "2".to_string())];
        flush_cache(&journal, &mut pending).unwrap();
        assert!(pending.is_empty());
        let mut pending = vec![("a".to_string(), "9".to_string()), ("c".to_string(), "3".to_string())];
        flush_cache(&journal, &mut pending).unwrap();
        let merged = load_cache(&journal, &legacy);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged.get("a").map(String::as_str), Some("9"));
        assert_eq!(merged.get("b").map(String::as_str), Some("2"));
        assert_eq!(merged.get("c").map(String::as_str), Some("3"));

        // corrupt journal lines are skipped, never fatal
        let mut file = std::fs::OpenOptions::new().append(true).open(&journal).unwrap();
        file.write_all(b"not json{{\n").unwrap();
        drop(file);
        let merged = load_cache(&journal, &legacy);
        assert_eq!(merged.len(), 3);

        // corrupt legacy file -> empty base layer (journal still applies)
        std::fs::write(&legacy, "not json{{").unwrap();
        let merged = load_cache(&journal, &legacy);
        assert_eq!(merged.len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_md_streaming_joins_with_separators() {
        let mut buf: Vec<u8> = Vec::new();
        let mut count = 0usize;
        append_page_md(&mut buf, &mut count, "one").unwrap();
        append_page_md(&mut buf, &mut count, "two").unwrap();
        append_page_md(&mut buf, &mut count, "three").unwrap();
        assert_eq!(String::from_utf8(buf).unwrap(), "one\n\n---\n\ntwo\n\n---\n\nthree");
        assert_eq!(count, 3);
    }

    #[test]
    fn analysis_cache_key_distinguishes_asset_model_prompt_and_content() {
        let asset = AssetCrop {
            region_index: 0,
            kind: crate::assemble::AssetKind::Figure,
            name: "figure_1.png".to_string(),
            bytes: Arc::new(vec![1, 2, 3]),
        };
        let same_content_other_model = analysis_cache_key(&asset, "model-b", "prompt-a");
        let other_prompt = analysis_cache_key(&asset, "model-a", "prompt-b");
        let other_content = AssetCrop {
            bytes: Arc::new(vec![1, 2, 4]),
            ..asset.clone()
        };
        assert_ne!(analysis_cache_key(&asset, "model-a", "prompt-a"), same_content_other_model);
        assert_ne!(analysis_cache_key(&asset, "model-a", "prompt-a"), other_prompt);
        assert_ne!(
            analysis_cache_key(&asset, "model-a", "prompt-a"),
            analysis_cache_key(&other_content, "model-a", "prompt-a")
        );
        assert_eq!(analysis_cache_namespace("model-a", "prompt-a"), analysis_cache_namespace("model-a", "prompt-a"));
        assert_ne!(
            analysis_cache_namespace("model-a", "prompt-a"),
            analysis_cache_namespace("model-b", "prompt-a")
        );
    }

    #[test]
    fn count_includes_tables_and_figures() {
        let regions = vec![
            Region {
                kind: RegionKind::Figure,
                label: "chart".to_string(),
                confidence: 1.0,
                bbox: [0.0; 4],
                order: 0,
            },
            Region {
                kind: RegionKind::Table,
                label: "table".to_string(),
                confidence: 1.0,
                bbox: [0.0; 4],
                order: 1,
            },
        ];
        assert_eq!(count_figures(&regions, &std::collections::HashSet::new()), 2);
    }

    enum StubFail {
        Transport(&'static str),
        Model(&'static str),
    }

    enum StubBehavior {
        Ok(&'static str),
        TransportOnceThenOk(&'static str),
        Fail(StubFail),
    }

    struct StubClient {
        calls: std::sync::atomic::AtomicUsize,
        behavior: StubBehavior,
    }

    impl StubClient {
        fn new(behavior: StubBehavior) -> Self {
            Self { calls: std::sync::atomic::AtomicUsize::new(0), behavior }
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl CompletionClient for StubClient {
        fn complete_image(
            &self,
            _model: &str,
            _prompt: &str,
            _image: &[u8],
            _mime: &str,
            _cancel: Option<&AtomicBool>,
        ) -> Result<String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.behavior {
                StubBehavior::Ok(text) => Ok((*text).to_string()),
                StubBehavior::TransportOnceThenOk(text) => {
                    if n == 0 {
                        Err(OcrError::Transport("network down".to_string()))
                    } else {
                        Ok((*text).to_string())
                    }
                }
                StubBehavior::Fail(StubFail::Transport(message)) => Err(OcrError::Transport((*message).to_string())),
                StubBehavior::Fail(StubFail::Model(message)) => Err(OcrError::OcrPage {
                    page: 0,
                    message: (*message).to_string(),
                }),
            }
        }
    }

    #[test]
    fn completion_retries_transport_failures_once() {
        let client = StubClient::new(StubBehavior::TransportOnceThenOk("recovered"));
        let out = complete_with_retry(&client, "m", "p", &[1], "image/png", None).unwrap();
        assert_eq!(out, "recovered");
        assert_eq!(client.calls(), 2);
    }

    #[test]
    fn completion_gives_up_after_three_transport_failures() {
        let client = StubClient::new(StubBehavior::Fail(StubFail::Transport("down")));
        let error = complete_with_retry(&client, "m", "p", &[1], "image/png", None).unwrap_err();
        assert!(matches!(error, OcrError::Transport(_)));
        assert_eq!(client.calls(), 3);
    }

    #[test]
    fn completion_does_not_retry_model_errors() {
        let client = StubClient::new(StubBehavior::Fail(StubFail::Model("bad model")));
        let error = complete_with_retry(&client, "m", "p", &[1], "image/png", None).unwrap_err();
        assert!(matches!(error, OcrError::OcrPage { .. }));
        assert_eq!(client.calls(), 1);
    }

    #[test]
    fn completion_rejects_empty_responses_without_retry() {
        let client = StubClient::new(StubBehavior::Ok("   "));
        let error = complete_with_retry(&client, "m", "p", &[1], "image/png", None).unwrap_err();
        assert!(matches!(error, OcrError::EmptyResponse));
        assert_eq!(client.calls(), 1);
    }

    #[test]
    fn analyze_assets_records_descriptions() {
        let assets = vec![
            AssetCrop {
                region_index: 0,
                kind: crate::assemble::AssetKind::Figure,
                name: "figure_1.png".to_string(),
                bytes: Arc::new(vec![1, 2, 3]),
            },
            AssetCrop {
                region_index: 1,
                kind: crate::assemble::AssetKind::Table,
                name: "table_1.png".to_string(),
                bytes: Arc::new(vec![4, 5, 6]),
            },
        ];
        let config = ImageAnalysisOptions { model: "test/model".to_string(), prompt: "describe".to_string() };
        let client: Arc<dyn CompletionClient> = Arc::new(StubClient::new(StubBehavior::Ok("A table of values.")));
        let mut records = Vec::new();
        let batch = analyze_assets(&assets, &config, &HashMap::new(), &client, 2, None, None, &mut |key, value| { records.push((key, value)); Ok(()) }).unwrap();
        assert!(!batch.cancelled);
        assert!(batch.error.is_none());
        assert_eq!(batch.descriptions.len(), 2);
        assert_eq!(records.len(), 2);
        assert_eq!(batch.descriptions.get(&1).map(String::as_str), Some("A table of values."));
    }

    #[test]
    fn analyze_assets_reports_failure_without_records() {
        let assets = vec![AssetCrop {
            region_index: 0,
            kind: crate::assemble::AssetKind::Figure,
            name: "figure_1.png".to_string(),
            bytes: Arc::new(vec![1, 2, 3]),
        }];
        let config = ImageAnalysisOptions { model: "test/model".to_string(), prompt: "describe".to_string() };
        let client: Arc<dyn CompletionClient> = Arc::new(StubClient::new(StubBehavior::Fail(StubFail::Model("no vision"))));
        let mut records = Vec::new();
        let batch = analyze_assets(&assets, &config, &HashMap::new(), &client, 1, None, None, &mut |key, value| { records.push((key, value)); Ok(()) }).unwrap();
        assert!(batch.error.is_some());
        assert!(records.is_empty());
        assert!(batch.descriptions.is_empty());
        assert!(batch.error.as_deref().is_some_and(|error| error.contains("no vision")));
    }

    #[test]
    fn analysis_failed_event_serializes_with_type_tag() {
        let value = serde_json::to_value(Progress::AnalysisFailed {
            page: 2,
            assets: 3,
            message: "400 Invalid request parameters".to_string(),
        })
        .unwrap();
        assert_eq!(value["type"], "analysis_failed");
        assert_eq!(value["page"], 2);
        assert_eq!(value["assets"], 3);
        assert_eq!(value["message"], "400 Invalid request parameters");
    }

    #[test]
    fn analysis_is_disabled_by_default() {
        let client: Arc<dyn CompletionClient> = Arc::new(StubClient::new(StubBehavior::Ok("x")));
        assert!(ImportOptions::new(client).analysis.is_none());
        assert_eq!(COMPLETION_ATTEMPTS, 3);
        assert_eq!(effective_analysis_prompt(" \n\t "), crate::ocr::IMAGE_ANALYSIS_PROMPT);
    }

    struct SequenceClient {
        responses: std::sync::Mutex<std::collections::VecDeque<Result<String>>>,
        models: std::sync::Mutex<Vec<String>>,
    }

    impl SequenceClient {
        fn new(responses: Vec<Result<String>>) -> Self {
            Self { responses: std::sync::Mutex::new(responses.into()), models: std::sync::Mutex::new(Vec::new()) }
        }
        fn calls(&self) -> usize { self.models.lock().unwrap().len() }
    }

    impl CompletionClient for SequenceClient {
        fn complete_image(&self, model: &str, _: &str, _: &[u8], _: &str, _: Option<&AtomicBool>) -> Result<String> {
            self.models.lock().unwrap().push(model.to_string());
            self.responses.lock().unwrap().pop_front().expect("unexpected completion request")
        }
    }

    fn scan_fixture(client: Arc<dyn CompletionClient>, labels: &[&str]) -> (tempfile::TempDir, PathBuf, ImportOptions, PathBuf, Vec<Region>) {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("document.png");
        RgbaImage::from_pixel(120, 120, image::Rgba([255, 255, 255, 255])).save(&input).unwrap();
        let mut options = ImportOptions::new(client);
        options.output_dir = temp.path().join("resources");
        options.ocr_model = "test/ocr".into();
        options.concurrency = 1;
        let identity = ScanIdentity::read(&input, options.dpi, options.max_side).unwrap();
        let lock = reserve_scan_dir(&options.output_dir, "document", &identity).unwrap();
        let out_dir = lock.dir.clone();
        let regions: Vec<_> = labels.iter().enumerate().map(|(i, label)| Region {
            kind: match *label { "table" => RegionKind::Table, "image" => RegionKind::Figure, _ => RegionKind::Text },
            label: (*label).into(), confidence: 1.0,
            bbox: [0.0, i as f32 * 30.0, 100.0, i as f32 * 30.0 + 20.0], order: i as i32,
        }).collect();
        let mut pending = vec![(page_layout_key(1), serde_json::to_string(&regions).unwrap())];
        flush_cache(&out_dir.join("ocr_cache.jsonl"), &mut pending).unwrap();
        drop(lock);
        (temp, input, options, out_dir, regions)
    }

    #[test]
    fn operational_ocr_failure_stops_without_embedding_and_resumes_completed_regions() {
        let first = Arc::new(SequenceClient::new(vec![
            Ok("saved first region".into()),
            Err(OcrError::provider("503 provider down")), Err(OcrError::provider("503 provider down")), Err(OcrError::provider("503 provider down")),
            Ok("must stay queued".into()),
        ]));
        let (_temp, input, mut options, out_dir, regions) = scan_fixture(first.clone(), &["text", "text", "text"]);
        let mut events = Vec::new();
        let output = run_import(&input, &options, &mut |event| events.push(event)).unwrap();
        assert!(output.partial && !output.cancelled);
        assert_eq!(output.failed_page, Some(1));
        assert_eq!(output.pages, 0);
        assert_eq!(first.calls(), 4); // one success + exactly three failed attempts
        assert!(output.error.as_deref().unwrap().contains("after 3 attempts"));
        let md = std::fs::read_to_string(&output.md_path).unwrap();
        assert!(!md.contains("!["));
        assert!(!md.contains("saved first region")); // unfinished page is checkpointed, not assembled
        assert!(!events.iter().any(|event| matches!(event, Progress::OcrRegionFailed { .. })));
        let cache = load_cache(&out_dir.join("ocr_cache.jsonl"), &out_dir.join("ocr_cache.json"));
        assert_eq!(cache.get(&region_cache_key(1, &regions[0])).unwrap(), "saved first region");
        assert!(!cache.contains_key(&region_cache_key(1, &regions[1])));
        assert!(!page_is_cached(&cache, 1, None));
        let resumed = Arc::new(SequenceClient::new(vec![Ok("second region".into()), Ok("third region".into())]));
        options.client = resumed.clone();
        options.ocr_model = "test/new-model".into();
        options.ocr_prompt = "new prompt".into();
        let output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert_eq!(output.out_dir, out_dir);
        assert!(!output.partial);
        assert_eq!(output.pages, 1);
        assert_eq!(resumed.calls(), 2); // completed OCR survives a model/prompt switch
        let md = std::fs::read_to_string(&output.md_path).unwrap();
        assert_eq!(md, "saved first region\n\nsecond region\n\nthird region");
    }

    #[test]
    fn successful_empty_ocr_is_an_image_and_a_completed_checkpoint() {
        let first = Arc::new(SequenceClient::new(vec![Ok("```\n\n```".into())]));
        let (_temp, input, mut options, out_dir, _) = scan_fixture(first.clone(), &["text"]);
        let output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert!(!output.partial);
        assert_eq!(output.pages, 1);
        assert_eq!(first.calls(), 1);
        let md = std::fs::read_to_string(&output.md_path).unwrap();
        assert!(md.contains("![Scanned region](assets/region_1_p01_01.jpg)"));
        assert!(out_dir.join("assets/region_1_p01_01.jpg").is_file());
        let resumed = Arc::new(SequenceClient::new(Vec::new()));
        options.client = resumed.clone();
        let cached = run_import(&input, &options, &mut |_| {}).unwrap();
        assert!(!cached.partial);
        assert_eq!(resumed.calls(), 0);
        assert_eq!(std::fs::read_to_string(cached.md_path).unwrap(), md);
    }

    #[test]
    fn analysis_failure_stops_and_reuses_both_text_and_completed_descriptions() {
        let first = Arc::new(SequenceClient::new(vec![
            Ok("body text".into()), Ok("table description".into()),
            Err(OcrError::Transport("network down".into())), Err(OcrError::Transport("network down".into())), Err(OcrError::Transport("network down".into())),
        ]));
        let (_temp, input, mut options, out_dir, _) = scan_fixture(first.clone(), &["text", "table", "image"]);
        options.analysis = Some(ImageAnalysisOptions { model: "test/analysis".into(), prompt: "describe".into() });
        let output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert!(output.partial && !output.cancelled);
        assert_eq!(output.figures, 0); // unassembled page assets are not reported as embedded
        assert_eq!(first.calls(), 5);
        assert_eq!(first.models.lock().unwrap().iter().filter(|model| *model == "test/ocr").count(), 1); // known assets are not text-OCR'd
        assert!(!std::fs::read_to_string(output.md_path).unwrap().contains("!["));
        let resumed = Arc::new(SequenceClient::new(vec![Ok("figure description".into())]));
        options.client = resumed.clone();
        let output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert_eq!(output.out_dir, out_dir);
        assert!(!output.partial);
        assert_eq!(output.figures, 2);
        assert_eq!(resumed.calls(), 1);
        let md = std::fs::read_to_string(output.md_path).unwrap();
        assert!(md.starts_with("body text"));
        assert!(md.contains("![table description]"));
        assert!(md.contains("![figure description]"));
    }

    #[test]
    fn token_limited_ocr_is_a_persisted_failure_not_completed_text_or_image_fallback() {
        let client = Arc::new(SequenceClient::new(vec![Err(OcrError::provider("the model reached its output token limit"))]));
        let (_temp, input, options, out_dir, regions) = scan_fixture(client.clone(), &["text"]);
        let output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert!(output.partial && !output.cancelled);
        assert_eq!(client.calls(), 1);
        assert!(!std::fs::read_to_string(output.md_path).unwrap().contains("!["));
        let cache = load_cache(&out_dir.join("ocr_cache.jsonl"), &out_dir.join("ocr_cache.json"));
        assert!(!cache.contains_key(&region_cache_key(1, &regions[0])));
        assert!(!page_is_cached(&cache, 1, None));
        assert!(cache[&page_failure_key(1, None)].contains("token limit"));
        assert_eq!(output.page_failures.len(), 1);
    }

    #[test]
    fn provider_failures_share_the_same_three_attempt_budget() {
        let client = SequenceClient::new(vec![
            Err(OcrError::provider("429 rate limited")),
            Err(OcrError::provider("502 upstream failed")),
            Ok("recovered".into()),
        ]);
        assert_eq!(complete_with_retry(&client, "m", "p", &[1], "image/png", None).unwrap(), "recovered");
        assert_eq!(client.calls(), 3);
    }

    #[test]
    fn cancelled_scan_keeps_results_already_reported_and_reuses_them() {
        struct CancelClient(std::sync::atomic::AtomicUsize);
        impl CompletionClient for CancelClient {
            fn complete_image(&self, _: &str, _: &str, _: &[u8], _: &str, cancel: Option<&AtomicBool>) -> Result<String> {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 { return Ok("saved before cancellation".into()); }
                while !crate::completion::flag_set(cancel) { std::thread::sleep(Duration::from_millis(5)); }
                Err(OcrError::Cancelled)
            }
        }
        let first = Arc::new(CancelClient(std::sync::atomic::AtomicUsize::new(0)));
        let (_temp, input, mut options, out_dir, regions) = scan_fixture(first, &["text", "text"]);
        let cancel = Arc::new(AtomicBool::new(false));
        options.cancel = Some(cancel.clone());
        let output = run_import(&input, &options, &mut |event| {
            if matches!(event, Progress::OcrRegionDone { done: 1, .. }) {
                let cache = load_cache(&out_dir.join("ocr_cache.jsonl"), &out_dir.join("absent"));
                assert_eq!(cache.get(&region_cache_key(1, &regions[0])).unwrap(), "saved before cancellation");
                cancel.store(true, Ordering::Relaxed);
            }
        }).unwrap();
        assert!(output.partial && output.cancelled);
        let resumed = Arc::new(SequenceClient::new(vec![Ok("remaining text".into())]));
        options.cancel = None;
        options.client = resumed.clone();
        let output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert!(!output.partial);
        assert_eq!(resumed.calls(), 1);
        assert_eq!(std::fs::read_to_string(output.md_path).unwrap(), "saved before cancellation\n\nremaining text");
    }

    #[test]
    fn empty_analysis_completes_with_generic_alt_and_is_not_repeated() {
        let first = Arc::new(SequenceClient::new(vec![Ok(String::new())]));
        let (_temp, input, mut options, _, _) = scan_fixture(first.clone(), &["table"]);
        options.analysis = Some(ImageAnalysisOptions { model: "test/analysis".into(), prompt: "describe".into() });
        let output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert!(!output.partial);
        assert_eq!(first.calls(), 1); // analysis only; no unused table OCR
        let md = std::fs::read_to_string(output.md_path).unwrap();
        assert!(md.contains("![Table](assets/"));
        let resumed = Arc::new(SequenceClient::new(Vec::new()));
        options.client = resumed.clone();
        assert!(!run_import(&input, &options, &mut |_| {}).unwrap().partial);
        assert_eq!(resumed.calls(), 0);
    }

    #[test]
    fn checkpoint_write_failure_keeps_pending_and_torn_utf8_keeps_earlier_work() {
        let temp = tempfile::tempdir().unwrap();
        let mut pending = vec![("b".to_string(), "2".to_string())];
        assert!(matches!(flush_cache(temp.path(), &mut pending), Err(OcrError::Output(_))));
        assert_eq!(pending.len(), 1);
        let journal = temp.path().join("journal");
        std::fs::write(&journal, b"[\"a\",\"1\"]\n[\"torn\",\"\xff").unwrap();
        flush_cache(&journal, &mut pending).unwrap();
        let cache = load_cache(&journal, &temp.path().join("absent"));
        assert_eq!(cache.get("a").unwrap(), "1");
        assert_eq!(cache.get("b").unwrap(), "2");
    }

    #[test]
    fn no_layout_ocr_ignores_cached_layout_and_resumes_in_a_separate_card() {
        let first = Arc::new(SequenceClient::new(vec![Ok("region text".into())]));
        let (temp, input, mut options, layout_dir, _) = scan_fixture(first, &["text", "table"]);
        let layout_output = run_import(&input, &options, &mut |_| {}).unwrap();
        assert!(!layout_output.partial);
        let layout_md = std::fs::read_to_string(&layout_output.md_path).unwrap();
        assert!(layout_md.contains("![Table]"));
        options.no_layout = true;
        options.models_dir = temp.path().join("missing-models");
        options.analysis = Some(ImageAnalysisOptions { model: "must/not-run".into(), prompt: "describe".into() });
        let client = Arc::new(SequenceClient::new(vec![Ok("whole page text".into())]));
        options.client = client.clone();
        let mut events = Vec::new();
        let out = run_import(&input, &options, &mut |event| events.push(event)).unwrap();
        assert!(!out.partial);
        assert_eq!(out.pages, 1);
        assert_eq!(out.figures, 0);
        assert_ne!(out.out_dir, layout_dir);
        assert_eq!(client.calls(), 1);
        assert_eq!(std::fs::read_to_string(&out.md_path).unwrap(), "whole page text");
        assert_eq!(std::fs::read_to_string(&layout_output.md_path).unwrap(), layout_md);
        assert!(!events.iter().any(|event| matches!(event, Progress::LayoutPage { .. } | Progress::LayoutUnavailable { .. } | Progress::Analyzing { .. })));
        let identity: serde_json::Value = serde_json::from_slice(&std::fs::read(out.out_dir.join(".scan_identity.json")).unwrap()).unwrap();
        assert_eq!(identity["no_layout"], true);
        let resumed = Arc::new(SequenceClient::new(Vec::new()));
        options.client = resumed.clone();
        let cached = run_import(&input, &options, &mut |_| {}).unwrap();
        assert_eq!(cached.out_dir, out.out_dir);
        assert_eq!(resumed.calls(), 0);
        options.no_layout = false;
        options.analysis = None;
        let cached_layout = run_import(&input, &options, &mut |_| {}).unwrap();
        assert_eq!(cached_layout.out_dir, layout_dir);
        assert_eq!(std::fs::read_to_string(cached_layout.md_path).unwrap(), layout_md);
    }

    #[test]
    fn rgba_to_rgb_drops_alpha_without_clone() {
        let mut rgba = RgbaImage::new(2, 2);
        for (x, y, px) in rgba.enumerate_pixels_mut() {
            *px = image::Rgba([x as u8, y as u8, 7, 255]);
        }
        let rgb = rgba_to_rgb(&rgba);
        assert_eq!(rgb.width(), 2);
        assert_eq!(*rgb.get_pixel(1, 1), image::Rgb([1, 1, 7]));
    }
}
