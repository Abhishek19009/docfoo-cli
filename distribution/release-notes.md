# v0.1.3

Checkpoint failed scan pages, continue with later pages, and retry without repeating successful work.

## What's changed

- **Continue after page failures:** rendering/layout, text OCR and enabled figure/table analysis failures are checkpointed per page. Both layout-aware and `--no-layout` scanning continue through later requested pages. A failed whole-page request no longer aborts sibling requests or later batches.
- **No silent truncation:** token-limited responses remain failures, never completed OCR or image fallbacks. Successful empty OCR responses still preserve the scanned page/region as an image.
- **Clear reporting:** Markdown keeps requested page order with explicit incomplete-page markers. Human output lists pages to retry. JSON adds `failedPages` and `failures` (objects containing `page` and `message`); `pages` counts successfully completed pages. Existing `partial`, `failedPage`, `message` and cancellation fields remain available.
- **Targeted resume:** rerun the same source, output destination and layout mode to retry unfinished pages, regions and assets. Successful work, including pages after failures, is reused. Successful retries clear failure checkpoints and replace incomplete markers.

```bash
docfoo scan paper.pdf --no-layout --parallel 4 --json
# Inspect partial, failedPages and failures; rerun the same command to retry.
```

Transient failures still have three total attempts. Invalid requests and token limits fail fast. Cancellation and output/checkpoint write errors still stop scanning. Incomplete scans do not start queued documents; documents already running retain their results. Partial results preserve the existing successful-result envelope, so automation must inspect result fields rather than only the exit code.

## OCR limitations

A provider can return an apparently successful response that omits document content without reporting a token limit. **A completed scan is not a guarantee of complete transcription.** Review tables, figures and equations. This release does not detect every model omission; use layout-aware scanning when extracted asset crops and their analysis are important.

## Downloads and upgrade

| Platform | Archive |
| --- | --- |
| Windows x64 | `docfoo-cli-0.1.3-windows-x64.zip` |
| Linux / WSL x64 (Ubuntu 22.04) | `docfoo-cli-0.1.3-linux-x64.tar.gz` |

Each archive has a matching `.sha256` file. Extract the complete archive and upgrade **both** `docfoo` and `docfoo-agent` together. Windows executables are unsigned. `docfoo update` stages Windows replacements; stop both processes before replacing the installed pair.

Validation uses offline provider fixtures for failure/continuation/retry coverage, including native PDFium PDF processing and extracted-package smoke checks on Windows and Ubuntu 22.04. No live paid-provider OCR verification is claimed for this release.

See the [installation guide](https://github.com/abhikuriyal-pixel/docfoo-cli#install) for setup and checksum instructions.
