use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::client::CompletionClient;
use crate::error::{OcrError, Result};
use crate::pipeline::OcrPermitPool;

pub(crate) const COMPLETION_ATTEMPTS: usize = 3;

pub(crate) fn flag_set(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

pub(crate) fn retry_completion(
    mut request: impl FnMut() -> Result<String>,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    for attempt in 0..COMPLETION_ATTEMPTS {
        if flag_set(cancel) {
            return Err(OcrError::Cancelled);
        }
        let result = request();
        if result.is_err() && flag_set(cancel) {
            return Err(OcrError::Cancelled);
        }
        match result {
            Ok(text) if !crate::assemble::clean_region_text(&text).trim().is_empty() => {
                return Ok(text)
            }
            Ok(_) => return Err(OcrError::EmptyResponse),
            Err(error) => {
                if !error.is_retryable() {
                    return Err(error);
                }
                if attempt + 1 == COMPLETION_ATTEMPTS {
                    let suffix = format!(" (after {COMPLETION_ATTEMPTS} attempts)");
                    return Err(match error {
                        OcrError::Transport(message) => OcrError::Transport(message + &suffix),
                        OcrError::Provider { message, retryable } => OcrError::Provider {
                            message: message + &suffix,
                            retryable,
                        },
                        OcrError::OcrPage { page, message } => OcrError::OcrPage {
                            page,
                            message: message + &suffix,
                        },
                        other => other,
                    });
                }
            }
        }
        let deadline = Instant::now() + Duration::from_millis(500 << attempt);
        while Instant::now() < deadline {
            if flag_set(cancel) {
                return Err(OcrError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    unreachable!("completion attempt budget is nonzero")
}

pub(crate) fn complete_with_retry(
    client: &dyn CompletionClient,
    model: &str,
    prompt: &str,
    image: &[u8],
    mime: &str,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    retry_completion(
        || client.complete_image(model, prompt, image, mime, cancel),
        cancel,
    )
}

type Job = (usize, String, Arc<Vec<u8>>);
type Output = (usize, String, Result<String>);

#[derive(Default)]
pub(crate) struct BatchStatus {
    pub error: Option<String>,
    pub cancelled: bool,
}

pub(crate) struct CompletionWorkers {
    receiver: mpsc::Receiver<Output>,
    handles: Vec<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    expected: usize,
    fail_fast: bool,
}

impl Drop for CompletionWorkers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl CompletionWorkers {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        jobs: Vec<Job>,
        client: Arc<dyn CompletionClient>,
        model: String,
        prompt: String,
        concurrency: usize,
        cancel: Option<Arc<AtomicBool>>,
        permits: Option<Arc<OcrPermitPool>>,
    ) -> Self {
        Self::spawn_with_policy(jobs, client, model, prompt, concurrency, cancel, permits, true)
    }

    /// Whole pages are independent: a failed request must not abort siblings.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_pages(
        jobs: Vec<Job>,
        client: Arc<dyn CompletionClient>,
        model: String,
        prompt: String,
        concurrency: usize,
        cancel: Option<Arc<AtomicBool>>,
        permits: Option<Arc<OcrPermitPool>>,
    ) -> Self {
        Self::spawn_with_policy(jobs, client, model, prompt, concurrency, cancel, permits, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_with_policy(
        jobs: Vec<Job>,
        client: Arc<dyn CompletionClient>,
        model: String,
        prompt: String,
        concurrency: usize,
        cancel: Option<Arc<AtomicBool>>,
        permits: Option<Arc<OcrPermitPool>>,
        fail_fast: bool,
    ) -> Self {
        let expected = jobs.len();
        let queue = Arc::new(Mutex::new(VecDeque::from(jobs)));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let mut handles = Vec::new();
        for _ in 0..concurrency.max(1).min(expected) {
            let queue = Arc::clone(&queue);
            let stop = Arc::clone(&stop);
            let client = Arc::clone(&client);
            let model = model.clone();
            let prompt = prompt.clone();
            let cancel = cancel.clone();
            let permits = permits.clone();
            let sender = sender.clone();
            handles.push(std::thread::spawn(move || loop {
                if flag_set(Some(&stop)) || flag_set(cancel.as_deref()) {
                    break;
                }
                let Some((idx, key, bytes)) =
                    queue.lock().ok().and_then(|mut jobs| jobs.pop_front())
                else {
                    break;
                };
                let permit = match permits.as_ref() {
                    Some(pool) => match pool.acquire_cancelable(&stop) {
                        Some(permit) => Some(permit),
                        None => break,
                    },
                    None => None,
                };
                if flag_set(Some(&stop)) || flag_set(cancel.as_deref()) {
                    break;
                }
                let result = complete_with_retry(
                    client.as_ref(),
                    &model,
                    &prompt,
                    &bytes,
                    crate::client::image_mime(&bytes),
                    Some(&stop),
                );
                drop(permit);
                if fail_fast && matches!(&result, Err(error) if !matches!(error, OcrError::EmptyResponse)) {
                    stop.store(true, Ordering::Relaxed);
                }
                if sender.send((idx, key, result)).is_err() {
                    break;
                }
            }));
        }
        drop(sender);
        Self {
            receiver,
            handles,
            stop,
            expected,
            fail_fast,
        }
    }

    pub fn collect(
        mut self,
        cancel: Option<&AtomicBool>,
        mut on_result: impl FnMut(usize, String, Result<String>) -> Result<()>,
    ) -> Result<BatchStatus> {
        let mut status = BatchStatus::default();
        let mut received = 0;
        let mut disconnected = false;
        let mut observed_cancel = false;
        loop {
            if flag_set(cancel) {
                status.cancelled = true;
                self.stop.store(true, Ordering::Relaxed);
            }
            let stopping = status.cancelled || (self.fail_fast && status.error.is_some());
            let output = if stopping {
                match self.receiver.try_recv() {
                    Ok(output) => Some(output),
                    Err(_) => None,
                }
            } else {
                match self.receiver.recv_timeout(Duration::from_millis(50)) {
                    Ok(output) => Some(output),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        disconnected = true;
                        None
                    }
                }
            };
            let Some((idx, key, result)) = output else {
                break;
            };
            received += 1;
            match &result {
                Err(OcrError::Cancelled) => observed_cancel = true,
                Err(OcrError::EmptyResponse) | Ok(_) => {}
                Err(error) => {
                    if status.error.is_none() {
                        status.error = Some(error.to_string());
                    }
                    if self.fail_fast {
                        self.stop.store(true, Ordering::Relaxed);
                    }
                }
            }
            on_result(idx, key, result)?;
        }
        if status.error.is_none() && observed_cancel {
            status.cancelled = true;
        }
        if disconnected {
            let mut panicked = false;
            for handle in self.handles.drain(..) {
                panicked |= handle.join().is_err();
            }
            if status.error.is_none() && !status.cancelled && (panicked || received < self.expected)
            {
                status.error = Some("completion worker stopped unexpectedly".to_string());
            }
        }
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct FailingClient(AtomicUsize);
    impl CompletionClient for FailingClient {
        fn complete_image(
            &self,
            _: &str,
            _: &str,
            _: &[u8],
            _: &str,
            _: Option<&AtomicBool>,
        ) -> Result<String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(OcrError::provider("400 invalid request"))
        }
    }

    #[test]
    fn stops_queued_work_after_permanent_failure_without_user_cancel() {
        let client = Arc::new(FailingClient(AtomicUsize::new(0)));
        let cancel = Arc::new(AtomicBool::new(false));
        let jobs = (0..10)
            .map(|i| (i, i.to_string(), Arc::new(vec![1])))
            .collect();
        let workers = CompletionWorkers::spawn(
            jobs,
            client.clone(),
            "m".into(),
            "p".into(),
            1,
            Some(cancel.clone()),
            None,
        );
        let status = workers.collect(Some(&cancel), |_, _, _| Ok(())).unwrap();
        assert!(status.error.as_deref().unwrap().contains("400"));
        assert!(!status.cancelled);
        assert!(!cancel.load(Ordering::Relaxed));
        assert_eq!(client.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn independent_pages_drain_queued_work_after_permanent_failures() {
        let client = Arc::new(FailingClient(AtomicUsize::new(0)));
        let jobs = (0..10).map(|i| (i, i.to_string(), Arc::new(vec![1]))).collect();
        let workers = CompletionWorkers::spawn_pages(jobs, client.clone(), "m".into(), "p".into(), 1, None, None);
        let mut received = 0;
        let status = workers.collect(None, |_, _, result| {
            assert!(result.is_err());
            received += 1;
            Ok(())
        }).unwrap();
        assert!(!status.cancelled);
        assert_eq!(received, 10);
        assert_eq!(client.0.load(Ordering::SeqCst), 10);
    }

    #[test]
    fn empty_and_cleaned_empty_outputs_are_not_retried() {
        for text in [" \n ", "```\n\n```"] {
            let mut calls = 0;
            let result = retry_completion(
                || {
                    calls += 1;
                    Ok(text.to_string())
                },
                None,
            );
            assert!(matches!(result, Err(OcrError::EmptyResponse)));
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn cancellation_interrupts_retry_backoff() {
        let cancel = AtomicBool::new(false);
        let mut calls = 0;
        let result = retry_completion(
            || {
                calls += 1;
                cancel.store(true, Ordering::Relaxed);
                Err(OcrError::Transport("down".into()))
            },
            Some(&cancel),
        );
        assert!(matches!(result, Err(OcrError::Cancelled)));
        assert_eq!(calls, 1);
    }
}
