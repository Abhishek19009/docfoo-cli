use super::*;

struct MarkdownWriter {
    file: std::io::BufWriter<std::fs::File>,
    next: usize,
    written: usize,
    completed: usize,
    chars: usize,
}

impl MarkdownWriter {
    fn append_ready(
        &mut self,
        wanted: &[usize],
        cache: &HashMap<String, String>,
        failures: &[PageFailure],
    ) -> Result<()> {
        while let Some(&page) = wanted.get(self.next) {
            if page_is_cached(cache, page as u32, None) {
                let md = &cache[&page_md_key(page as u32, None)];
                if !md.is_empty() {
                    append_page_md(&mut self.file, &mut self.written, md)
                        .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
                }
                self.chars += cache
                    .get(&page_chars_key(page as u32))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                self.completed += 1;
            } else if let Some(failure) = failures.iter().find(|failure| failure.page == page as u32) {
                append_page_md(&mut self.file, &mut self.written, &failure.markdown())
                    .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))?;
            } else {
                break;
            }
            self.next += 1;
        }
        self.file
            .flush()
            .map_err(|e| OcrError::Output(format!("could not write content.md: {e}")))
    }
}

pub(super) fn run(
    out_dir: PathBuf,
    wanted: &[usize],
    opts: &ImportOptions,
    mut cache: HashMap<String, String>,
    mut render: impl FnMut(usize) -> Result<RgbaImage>,
    pdf_pages: Option<usize>,
    emit: &mut dyn FnMut(Progress),
) -> Result<ImportOutput> {
    emit(Progress::Started {
        pages: pdf_pages.unwrap_or(1),
        cached: wanted
            .iter()
            .filter(|&&page| page_is_cached(&cache, page as u32, None))
            .count(),
    });
    let md_path = out_dir.join("content.md");
    let file = std::fs::File::create(&md_path)
        .map_err(|e| OcrError::Output(format!("could not create content.md: {e}")))?;
    let mut writer = MarkdownWriter {
        file: std::io::BufWriter::new(file),
        next: 0,
        written: 0,
        completed: 0,
        chars: 0,
    };
    let cache_path = out_dir.join("ocr_cache.jsonl");
    let mut pending = Vec::new();
    let mut page_failures: Vec<PageFailure> = Vec::new();
    let mut stopped_page = None;
    let mut cancelled = false;

    for batch in wanted.chunks(opts.concurrency.max(1)) {
        writer.append_ready(wanted, &cache, &page_failures)?;
        if is_cancelled(opts) {
            cancelled = true;
            stopped_page = Some(batch[0] as u32);
            break;
        }
        let mut jobs = Vec::new();
        let mut images = HashMap::new();
        for &page in batch {
            if page_is_cached(&cache, page as u32, None) {
                let chars = cache
                    .get(&page_chars_key(page as u32))
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0);
                emit(Progress::OcrPageDone {
                    page,
                    chars,
                    cached: true,
                });
                continue;
            }
            // Repeated --pages entries must not cause duplicate paid requests.
            if images.contains_key(&page) || page_failures.iter().any(|failure| failure.page == page as u32) {
                continue;
            }
            if is_cancelled(opts) {
                cancelled = true;
                stopped_page = Some(page as u32);
                break;
            }
            let image = match render(page) {
                Ok(image) => image,
                Err(error) => {
                    let failure = PageFailure { page: page as u32, message: error.to_string() };
                    failure.checkpoint(None, &mut cache, &mut pending, &cache_path, emit)?;
                    page_failures.push(failure);
                    writer.append_ready(wanted, &cache, &page_failures)?;
                    continue;
                }
            };
            if let Some(total) = pdf_pages {
                emit(Progress::RenderedPage { page, total });
            }
            let bytes = Arc::new(png_bytes(&image));
            jobs.push((page, page_md_key(page as u32, None), Arc::clone(&bytes)));
            images.insert(page, bytes);
        }
        if let (Some(first), Some(last)) = (jobs.first(), jobs.last()) {
            emit(Progress::OcrBatch {
                start: first.0,
                end: last.0,
            });
        }
        let workers = CompletionWorkers::spawn_pages(
            jobs,
            Arc::clone(&opts.client),
            opts.ocr_model.clone(),
            opts.ocr_prompt.clone(),
            opts.concurrency,
            opts.cancel.clone(),
            opts.permits.clone(),
        );
        let status = workers.collect(opts.cancel.as_deref(), |page, key, result| {
            let (md, chars) = match result {
                Ok(text) => {
                    let text = clean_region_text(&text);
                    let chars = text.len();
                    (text, chars)
                }
                Err(OcrError::EmptyResponse) => {
                    let name = format!("page_{page:04}.png");
                    let bytes = images.get(&page).ok_or_else(|| {
                        OcrError::Other(format!("page {page}: missing page image"))
                    })?;
                    std::fs::write(out_dir.join("assets").join(&name), bytes.as_slice())
                        .map_err(|e| OcrError::Output(format!("could not save page image: {e}")))?;
                    emit(Progress::OcrRegionFailed {
                        page,
                        region: 0,
                        message: "No usable text returned; keeping the scanned page.".into(),
                    });
                    (format!("![Scanned page {page}](assets/{name})"), 0)
                }
                Err(OcrError::Cancelled) => return Ok(()),
                Err(error) => {
                    let failure = PageFailure { page: page as u32, message: error.to_string() };
                    failure.checkpoint(None, &mut cache, &mut pending, &cache_path, emit)?;
                    page_failures.push(failure);
                    writer.append_ready(wanted, &cache, &page_failures)?;
                    return Ok(());
                }
            };
            record(
                &mut cache,
                &mut pending,
                page_chars_key(page as u32),
                chars.to_string(),
            );
            record(&mut cache, &mut pending, key, md);
            record(&mut cache, &mut pending, page_failure_key(page as u32, None), String::new());
            flush_cache(&cache_path, &mut pending)?;
            writer.append_ready(wanted, &cache, &page_failures)?;
            emit(Progress::OcrRegionDone {
                page,
                done: 1,
                total: 1,
            });
            emit(Progress::OcrPageDone {
                page,
                chars,
                cached: false,
            });
            Ok(())
        })?;
        if status.cancelled || cancelled {
            cancelled = true;
            stopped_page = wanted.get(writer.next).map(|&page| page as u32).or(stopped_page);
            break;
        }
        for &page in images.keys() {
            if !page_is_cached(&cache, page as u32, None)
                && !page_failures.iter().any(|failure| failure.page == page as u32)
            {
                let failure = PageFailure {
                    page: page as u32,
                    message: status.error.clone().unwrap_or_else(|| "completion worker stopped unexpectedly".into()),
                };
                failure.checkpoint(None, &mut cache, &mut pending, &cache_path, emit)?;
                page_failures.push(failure);
            }
        }
        writer.append_ready(wanted, &cache, &page_failures)?;
    }
    flush_cache(&cache_path, &mut pending)?;
    if !cancelled {
        if let Some(total) = pdf_pages {
            emit(Progress::RenderedPage { page: total, total });
        }
    }
    page_failures.sort_by_key(|failure| wanted.iter().position(|&page| page == failure.page as usize));
    finish_import(
        ImportOutput {
            out_dir,
            md_path,
            pages: writer.completed,
            figures: 0,
            chars: writer.chars,
            partial: cancelled || !page_failures.is_empty(),
            failed_page: stopped_page,
            page_failures,
            cancelled,
            error: cancelled.then(|| "Stopped by user".to_string()),
        },
        &mut writer.file,
        emit,
    )
}

#[cfg(test)]
mod tests;
