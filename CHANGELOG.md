# Changelog

## Unreleased

## 0.1.3 (2026-10-24)

- Checkpoint failed scan pages and continue with later pages in both layout-aware and whole-page modes. Preserve ordered Markdown with explicit failure gaps, report all retry pages/reasons in human output and JSON (`failedPages`, `failures`), and reuse successful pages/regions/assets on rerun. Token-limited OCR remains a failure, never a completion checkpoint or image fallback; cancellation and output/checkpoint errors still stop scanning.

- Publish v0.1.3 in the reset public release series at the maintainer's request. Preserve the historical private `v0.1.3` tag and archive its earlier notes under `docs/releases/historical/`.

## 0.1.2 (2026-10-23)

- Add `scan --no-layout` for whole-page OCR without the layout model, ONNX Runtime or separate figure/table analysis. In this mode, `--parallel` controls concurrent pages with bounded memory, ordered Markdown, cancellation/failure checkpoints and mode-isolated resume. Images need no native dependencies; PDFs require only PDFium. Advertise `scan.no-layout/1` in setup capabilities.
- Verify a live four-page whole-page scan with four overlapping OCR requests and cached resume. Document the observed omission of dense table data by the OCR model; successful scanning is not a guarantee of complete transcription.
- Publish v0.1.2 in the reset public release series at the maintainer's request; preserve the historical private source tag.

## 0.1.1 (2026-10-23)

- Explicitly embed Pi's OAuth flows in standalone Bun sidecars so browser login and stored Codex OAuth credentials work after compilation. Add an offline release-flagged executable regression for auth derivation.

- Add `docfoo providers` and `docfoo models` for profile-aware discovery of providers, login methods and known chat-model catalogs, with provider/search/configured/image-input filters, copyable model keys and capability/token-limit metadata. Preserve legacy model-selection/list commands and distinguish unknown metadata from unsupported capabilities.

- Add terminal-local named auth profiles via global `--profile` / `DOCFOO_PROFILE`; preserve existing default credentials while isolating named profiles' Pi credential stores, catalogs and sidecar sockets.
- Expose interactive browser/device OAuth for Pi-supported providers through `auth --login PROVIDER`, including `openai-codex` for ChatGPT subscriptions, with `--no-browser`, cancellable hidden prompts, and login methods/profile paths in auth status.
- Allow separate scans and different KG graph scopes to run concurrently in one workspace; retain per-output/graph leases, reject reads of actively scanned documents and preserve exclusive backup/restore/replacement protection. Verify daemon identity before reusing credentials across profile selections.

- Publish v0.1.1 in the reset public release series at the maintainer's request; historical private source tags remain unchanged.

### Earlier unreleased maintenance

- Use version-only release titles and notes headings, such as `v0.1.0`.
- Rewrite the public README, support page, and security reporting instructions in plain language.
- Simplify terminal messages and replace em dashes in user-facing text.
- Include support and security pages in both download archives, and use the configured Git author for local documentation publishing.
- Rebuild public v0.1.0 at the maintainer's request. Windows packages remain unsigned; `deps-v1` and private source history are unchanged.

## 0.1.0 (2026-10-14) · public release reset

- Reset the public app release series to v0.1.0 at the maintainer's request; retain the separate `deps-v1` setup-model release and private source history. Earlier entries below are historical development records, not currently available public downloads.
- Build and verify Linux packages in Ubuntu 22.04 WSL, and reject newer glibc build hosts in the Linux release script to preserve the supported baseline.
- Include document scanning, knowledge-graph indexing/queries with request-scoped decision-model options, structured JSON, local health checks, credential management, backup/restore, collections and application integrations.
- Upgrade the model sidecar from Pi 0.86.1 to exactly pinned Pi 1.1.0; pin transitive Pi packages to the same version to prevent mixed runtime copies.
- Add offline real-runtime regression tests for bundled provider registration, credential operations, model listing, completion/streaming, image input and request options using a loopback HTTP fixture.
- Azure users must replace the upstream provider ID `azure-openai-responses` with `azure` in credentials, custom model configuration and saved model references; `AZURE_OPENAI_*` environment variables are unchanged.
- Preserve the CLI/sidecar protocol and existing `docfoo.cli/1` and `kg.decision-model/1` contracts. Live provider completions and native OCR are not asserted by offline validation.

## 0.2.2 (2026-10-14)

- Add request-local KG decision-provider/model selection and explicit routing disable, advertised as `kg.decision-model/1`; preserve standalone settings, non-fatal retrieval fallback and the `docfoo.cli/1` envelope.
- Remove GitHub Actions CI, release and public-document synchronization workflows, and scheduled dependency-bot configuration. Future builds, tests and verified releases run locally on Windows and Linux/WSL.
- Make the documentation self-contained for DocFoo; remove unrelated product/repository references.

## 0.2.1 (2026-10-09)

### Interface and organization

- Group top-level help by workflow and command options by action, filters and purpose; add runnable examples without replacing existing action flags.
- Add an offline, read-only `doctor` report, separate from native dependency provisioning and credential operations.
- Introduce dedicated human renderers, aligned provider/note/collection tables, explicit scan summaries and consistent terminal diagnostics. Preserve JSON envelopes, raw Markdown/citations and Slack integration output.
- Honor global verbose/color policy, quiet downloads/setup/query streams, and handle closed stdout pipes without panics.
- Organize the command manual, architecture notes and contribution guide under clear ownership; archive the original plan and move the fake sidecar under test support.

### Safety and correctness

- Reject irrelevant flags and invalid counts/pages/reasoning levels before work starts. Prefer `--text-model`/`--figure-model`; retain underscore aliases.
- Return JSON usage envelopes for parser errors (`command: cli`). Existing runtime command identifiers and scan partial-success semantics remain unchanged.
- Add bounded `auth --key-stdin`; never open authentication or destructive restore prompts in JSON/non-interactive mode. Restore now requires `--yes` in those modes.
- Refuse to silently replace malformed/unreadable model settings. Settings writes use unique atomic replacements without deleting the old Windows destination first.
- Prevent backup self-inclusion, source-data overwrite, incomplete archive publication, and resource/session namespace collisions. Rebase restored paths only at a real directory boundary.
- Serialize CLI workspace writers. Restore recovery retains corrupt/failed journals and snapshots, rejects unsafe journal paths, and can retry a partially completed rollback. New journals require a durable done marker, even when staging is empty.
- Bound actual archive-member copies as well as declared quotas; reject mismatched uncompressed lengths (ZIP CRC alone does not check them).
- Stage collections before replacement, bound manifests, reject ambiguous/unsafe entries and validate graph imports. Existing graph replacement now requires `--force`; SQLite sidecars are retained, not discarded.
- Reject resource path escapes and links; skip recursive links/cycles. Keep plain/JSON read windows bounded, and make `--plain` genuinely free of headers/appendices. Indexing uses confined visible Markdown discovery instead of following links/hidden caches.
- Confine model-generated media and quoted sources to the resource library; reject non-image/linked local uploads and preserve media paths during prose/math formatting. Inline figures produce proper standalone media directives.
- Stop queued scans after a hard worker failure as well as partial/cancelled results; retain existing result envelopes.
- Restrict update tokens to GitHub hosts, select exact current/legacy assets and their matching checksum, bound downloads/extraction, and require the full binary pair. Windows update reports pending manual installation rather than falsely claiming success.
- Preserve existing native dependencies when a forced replacement download fails verification.

### Engineering hygiene

- Correct the declared Rust minimum to 1.88, matching locked OCR/image dependencies.
- Add owned-code formatting, all-target CLI Clippy and strict sidecar TypeScript/Prettier checks to CI/release validation; add an MSRV compile job.
- Add line-ending/editor conventions, credential/cache ignores and scheduled Cargo/Actions dependency updates.
- Expand offline regression coverage for interface contracts, secrets, pipelines, filesystem failure/recovery, archive handling and updates. These offline checks do not constitute live paid-provider verification.

Historical published release notes remain in [docs/releases/](docs/releases/); existing release bytes and versions are unchanged.
