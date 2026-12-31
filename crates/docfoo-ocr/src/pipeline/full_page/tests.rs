use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::{Condvar, Mutex};
use std::time::Instant;

fn image_for(page: usize) -> RgbaImage {
    RgbaImage::from_pixel(48, 32, image::Rgba([page as u8, 0, 0, 255]))
}

fn page_number(bytes: &[u8]) -> usize {
    let image = image::load_from_memory(bytes).unwrap().to_rgba8();
    assert_eq!(image.dimensions(), (48, 32)); // whole page, not a region crop
    usize::from(image.get_pixel(0, 0).0[0])
}

#[derive(Default)]
struct Client {
    calls: Mutex<Vec<usize>>,
    finished: Mutex<Vec<usize>>,
    active: AtomicUsize,
    peak: AtomicUsize,
    overlap: bool,
    gate: Condvar,
    empty: bool,
}

impl CompletionClient for Client {
    fn complete_image(
        &self,
        model: &str,
        prompt: &str,
        bytes: &[u8],
        mime: &str,
        _: Option<&AtomicBool>,
    ) -> Result<String> {
        assert_eq!(model, "test/full-page");
        assert_eq!(prompt, "whole page prompt");
        assert_eq!(mime, "image/png");
        let page = page_number(bytes);
        let live = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(live, Ordering::SeqCst);
        let mut calls = self.calls.lock().unwrap();
        calls.push(page);
        self.gate.notify_all();
        if self.overlap && page <= 2 {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !(calls.contains(&1) && calls.contains(&2)) {
                if Instant::now() >= deadline {
                    self.active.fetch_sub(1, Ordering::SeqCst);
                    return Err(OcrError::Other("page requests did not overlap".into()));
                }
                calls = self
                    .gate
                    .wait_timeout(calls, Duration::from_millis(20))
                    .unwrap()
                    .0;
            }
        }
        drop(calls);
        if self.overlap && page == 1 {
            std::thread::sleep(Duration::from_millis(60));
        }
        self.finished.lock().unwrap().push(page);
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(if self.empty {
            "```\n\n```".into()
        } else {
            format!("page {page}")
        })
    }
}

fn fixture(client: Arc<dyn CompletionClient>) -> (tempfile::TempDir, PathBuf, ImportOptions) {
    let temp = tempfile::tempdir().unwrap();
    let out_dir = temp.path().join("card");
    std::fs::create_dir_all(out_dir.join("assets")).unwrap();
    let mut opts = ImportOptions::new(client);
    opts.no_layout = true;
    opts.ocr_model = "test/full-page".into();
    opts.ocr_prompt = "whole page prompt".into();
    opts.concurrency = 2;
    // A library caller's analysis setting must never cause extra requests.
    opts.analysis = Some(ImageAnalysisOptions {
        model: "must/not-run".into(),
        prompt: "analysis".into(),
    });
    (temp, out_dir, opts)
}

fn scan(
    out_dir: &Path,
    opts: &ImportOptions,
    wanted: &[usize],
    emit: &mut dyn FnMut(Progress),
) -> ImportOutput {
    let cache = load_cache(
        &out_dir.join("ocr_cache.jsonl"),
        &out_dir.join("ocr_cache.json"),
    );
    run(
        out_dir.to_path_buf(),
        wanted,
        opts,
        cache,
        |page| Ok(image_for(page)),
        Some(4),
        emit,
    )
    .unwrap()
}

#[test]
fn full_pages_overlap_but_markdown_preserves_order_and_resume_skips_rendering() {
    let client = Arc::new(Client {
        overlap: true,
        ..Client::default()
    });
    let (_temp, out_dir, opts) = fixture(client.clone());
    let mut events = Vec::new();
    let out = scan(&out_dir, &opts, &[1, 2, 3, 4], &mut |event| {
        events.push(event)
    });
    assert!(!out.partial && !out.cancelled);
    assert_eq!(out.pages, 4);
    assert_eq!(out.figures, 0);
    assert_eq!(client.peak.load(Ordering::SeqCst), 2);
    assert_eq!(&client.finished.lock().unwrap()[..2], &[2, 1]);
    let markdown = std::fs::read_to_string(&out.md_path).unwrap();
    assert_eq!(
        markdown,
        "page 1\n\n---\n\npage 2\n\n---\n\npage 3\n\n---\n\npage 4"
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        Progress::LayoutPage { .. }
            | Progress::LayoutUnavailable { .. }
            | Progress::Analyzing { .. }
    )));
    assert_eq!(
        std::fs::read_dir(out_dir.join("assets")).unwrap().count(),
        0
    );
    let cache = load_cache(&out_dir.join("ocr_cache.jsonl"), &out_dir.join("missing"));
    let out = run(
        out_dir,
        &[1, 2, 3, 4],
        &opts,
        cache,
        |_| panic!("cached page rendered"),
        Some(4),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(out.pages, 4);
    assert_eq!(client.calls.lock().unwrap().len(), 4);
    assert_eq!(std::fs::read_to_string(out.md_path).unwrap(), markdown);
}

struct FailureClient {
    out_dir: PathBuf,
    calls: Mutex<Vec<usize>>,
}

impl CompletionClient for FailureClient {
    fn complete_image(
        &self,
        _: &str,
        _: &str,
        bytes: &[u8],
        _: &str,
        _: Option<&AtomicBool>,
    ) -> Result<String> {
        let page = page_number(bytes);
        self.calls.lock().unwrap().push(page);
        if page == 2 {
            // Force page 3 to be durably checkpointed before page 2 fails.
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let cache = load_cache(
                    &self.out_dir.join("ocr_cache.jsonl"),
                    &self.out_dir.join("missing"),
                );
                if page_is_cached(&cache, 1, None) && page_is_cached(&cache, 3, None) {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(OcrError::Other("checkpoint wait timed out".into()));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(OcrError::provider("400 invalid request"));
        }
        Ok(format!("page {page}"))
    }
}

#[test]
fn failure_checkpoints_a_gap_and_continues_later_batches_then_retries_only_failed_pages() {
    let (_temp, out_dir, mut opts) = fixture(Arc::new(Client::default()));
    let failed = Arc::new(FailureClient {
        out_dir: out_dir.clone(),
        calls: Mutex::new(Vec::new()),
    });
    opts.client = failed.clone();
    opts.concurrency = 3;
    let out = scan(&out_dir, &opts, &[1, 2, 3, 4], &mut |_| {});
    assert!(out.partial && !out.cancelled);
    assert_eq!(out.failed_page, Some(2));
    assert_eq!(out.pages, 3);
    assert_eq!(out.page_failures.iter().map(|failure| failure.page).collect::<Vec<_>>(), vec![2]);
    let markdown = std::fs::read_to_string(out.md_path).unwrap();
    assert!(markdown.starts_with("page 1"));
    assert!(markdown.contains("page 3\n\n---\n\npage 4"));
    assert!(markdown.find("page 2 failed").unwrap() < markdown.find("page 3").unwrap());
    assert!(markdown.contains("SCAN INCOMPLETE"));
    assert!(!markdown.contains("!["));
    assert_eq!(failed.calls.lock().unwrap().len(), 4); // later batch ran; no retry for HTTP 400
    let cache = load_cache(&out_dir.join("ocr_cache.jsonl"), &out_dir.join("missing"));
    assert!(page_is_cached(&cache, 3, None));
    assert!(!page_is_cached(&cache, 2, None));
    assert!(cache[&page_failure_key(2, None)].contains("400"));
    let resumed = Arc::new(Client::default());
    opts.client = resumed.clone();
    opts.concurrency = 2;
    let out = scan(&out_dir, &opts, &[1, 2, 3, 4], &mut |_| {});
    assert!(!out.partial);
    assert_eq!(*resumed.calls.lock().unwrap(), vec![2]);
    assert!(out.page_failures.is_empty());
    let cache = load_cache(&out_dir.join("ocr_cache.jsonl"), &out_dir.join("missing"));
    assert!(cache[&page_failure_key(2, None)].is_empty());
    assert_eq!(
        std::fs::read_to_string(out.md_path).unwrap(),
        "page 1\n\n---\n\npage 2\n\n---\n\npage 3\n\n---\n\npage 4"
    );
}

#[test]
fn token_limits_on_multiple_pages_do_not_abort_siblings_or_count_as_complete() {
    struct LimitedClient;
    impl CompletionClient for LimitedClient {
        fn complete_image(&self, _: &str, _: &str, bytes: &[u8], _: &str, cancel: Option<&AtomicBool>) -> Result<String> {
            let page = page_number(bytes);
            if page == 1 || page == 3 {
                return Err(OcrError::provider("the model reached its output token limit"));
            }
            std::thread::sleep(Duration::from_millis(50));
            assert!(!crate::completion::flag_set(cancel), "sibling page failure aborted this page");
            Ok(format!("page {page}"))
        }
    }
    let (_temp, out_dir, mut opts) = fixture(Arc::new(LimitedClient));
    opts.concurrency = 3;
    let mut events = Vec::new();
    let out = scan(&out_dir, &opts, &[1, 2, 3, 4], &mut |event| events.push(event));
    assert!(out.partial && !out.cancelled);
    assert_eq!(out.pages, 2);
    assert_eq!(out.chars, "page 2page 4".len());
    assert_eq!(out.failed_page, Some(1));
    assert_eq!(out.page_failures.iter().map(|failure| failure.page).collect::<Vec<_>>(), vec![1, 3]);
    let cache = load_cache(&out_dir.join("ocr_cache.jsonl"), &out_dir.join("missing"));
    for page in [1, 3] {
        assert!(!page_is_cached(&cache, page, None));
        assert!(cache[&page_failure_key(page, None)].contains("token limit"));
        assert!(!events.iter().any(|event| matches!(event, Progress::OcrPageDone { page: done, .. } if *done == page as usize)));
    }
    assert!(!events.iter().any(|event| matches!(event, Progress::OcrRegionFailed { .. })));
    assert!(matches!(events.last(), Some(Progress::Done { failed_pages, .. }) if failed_pages == &[1, 3]));
    let markdown = std::fs::read_to_string(&out.md_path).unwrap();
    assert!(markdown.find("page 1 failed").unwrap() < markdown.find("page 2").unwrap());
    assert!(markdown.find("page 3 failed").unwrap() < markdown.find("page 4").unwrap());
    let resumed = Arc::new(Client::default());
    opts.client = resumed.clone();
    let out = scan(&out_dir, &opts, &[1, 2, 3, 4], &mut |_| {});
    let mut calls = resumed.calls.lock().unwrap().clone();
    calls.sort_unstable();
    assert_eq!(calls, vec![1, 3]);
    assert!(!out.partial);
    assert_eq!(out.pages, 4);
    assert!(!std::fs::read_to_string(out.md_path).unwrap().contains("SCAN INCOMPLETE"));
}

#[test]
fn empty_completion_keeps_full_page_image_once_without_analysis() {
    let client = Arc::new(Client {
        empty: true,
        ..Client::default()
    });
    let (_temp, out_dir, opts) = fixture(client.clone());
    let out = scan(&out_dir, &opts, &[1], &mut |_| {});
    assert!(!out.partial);
    assert_eq!(out.pages, 1);
    assert_eq!(out.chars, 0);
    assert_eq!(
        std::fs::read_to_string(out.md_path).unwrap(),
        "![Scanned page 1](assets/page_0001.png)"
    );
    assert_eq!(
        image::open(out_dir.join("assets/page_0001.png"))
            .unwrap()
            .to_rgba8(),
        image_for(1)
    );
    assert!(!scan(&out_dir, &opts, &[1], &mut |_| {}).partial);
    assert_eq!(*client.calls.lock().unwrap(), vec![1]);
}

#[test]
fn cancellation_checkpoints_completed_pages_and_never_starts_later_batch() {
    let client = Arc::new(Client::default());
    let (_temp, out_dir, mut opts) = fixture(client.clone());
    opts.concurrency = 1;
    let cancel = Arc::new(AtomicBool::new(false));
    opts.cancel = Some(cancel.clone());
    let out = scan(&out_dir, &opts, &[1, 2, 3], &mut |event| {
        if matches!(event, Progress::OcrPageDone { page: 1, .. }) {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(out.partial && out.cancelled);
    assert_eq!(out.pages, 1);
    assert_eq!(out.failed_page, Some(2));
    assert_eq!(*client.calls.lock().unwrap(), vec![1]);
    opts.cancel = None;
    let out = scan(&out_dir, &opts, &[1, 2, 3], &mut |_| {});
    assert!(!out.partial && !out.cancelled);
    assert_eq!(*client.calls.lock().unwrap(), vec![1, 2, 3]);
}

#[test]
fn render_failure_preserves_prior_pages_and_reports_the_failed_page() {
    let client = Arc::new(Client::default());
    let (_temp, out_dir, opts) = fixture(client.clone());
    let out = run(
        out_dir,
        &[1, 2, 3],
        &opts,
        HashMap::new(),
        |page| {
            if page == 2 {
                Err(OcrError::Input("render failure".into()))
            } else {
                Ok(image_for(page))
            }
        },
        Some(3),
        &mut |_| {},
    )
    .unwrap();
    assert!(out.partial);
    assert_eq!(out.pages, 2);
    assert_eq!(out.failed_page, Some(2));
    assert_eq!(*client.calls.lock().unwrap(), vec![1, 3]);
    let markdown = std::fs::read_to_string(out.md_path).unwrap();
    assert!(markdown.contains("page 2 failed"));
    assert!(markdown.contains("page 3"));
}

#[test]
fn page_selection_preserves_requested_order_and_deduplicates_requests() {
    let client = Arc::new(Client::default());
    let (_temp, out_dir, opts) = fixture(client.clone());
    let out = scan(&out_dir, &opts, &[3, 3, 1], &mut |_| {});
    assert!(!out.partial);
    assert_eq!(out.pages, 3);
    assert_eq!(*client.calls.lock().unwrap(), vec![3, 1]);
    assert_eq!(
        std::fs::read_to_string(out.md_path).unwrap(),
        "page 3\n\n---\n\npage 3\n\n---\n\npage 1"
    );
}

#[test]
fn shared_permits_limit_full_page_requests_and_pre_cancelled_scans_do_no_work() {
    let client = Arc::new(Client::default());
    let (_temp, out_dir, mut opts) = fixture(client.clone());
    opts.concurrency = 3;
    opts.permits = Some(Arc::new(OcrPermitPool::new(1)));
    assert!(!scan(&out_dir, &opts, &[1, 2, 3], &mut |_| {}).partial);
    assert_eq!(client.peak.load(Ordering::SeqCst), 1);
    opts.cancel = Some(Arc::new(AtomicBool::new(true)));
    let out = run(
        out_dir,
        &[4],
        &opts,
        HashMap::new(),
        |_| panic!("cancelled page rendered"),
        Some(4),
        &mut |_| {},
    )
    .unwrap();
    assert!(out.partial && out.cancelled);
    assert_eq!(out.pages, 0);
    assert_eq!(client.calls.lock().unwrap().len(), 3);
}
