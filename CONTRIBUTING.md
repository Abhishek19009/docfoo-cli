# Contributing

## Prerequisites

- Rust **1.88 or newer**, including `rustfmt` and Clippy. The locked image/ONNX dependencies require 1.88; declaring 1.80 was inaccurate.
- Node.js **24** and Bun **1.3.11** for sidecar/distribution work.
- Windows x64 or Linux x64 for supported releases. Unit tests do not need real provider keys or paid model calls.

## Build

From the repository root:

```bash
cargo build --bin docfoo --locked
cd sidecar
bun install --frozen-lockfile
bun run typecheck
bun run build
```

The product binary is `target/debug/docfoo` (`.exe` on Windows). Keep the compiled `docfoo-agent` beside it, or set a development override:

```bash
export DOCFOO_SIDECAR_BIN=/absolute/path/to/sidecar/docfoo-agent
# Or, with Bun on PATH:
export DOCFOO_SIDECAR_TS=/absolute/path/to/sidecar/main.ts
```

PowerShell: `$env:DOCFOO_SIDECAR_TS = (Resolve-Path sidecar/main.ts).Path`.
Use an isolated `--workspace DIR`; do not test destructive commands against a personal library. `docfoo setup` is needed for real scanning, not ordinary offline tests.

## Validate before submitting

```bash
cargo fmt -p docfoo-cli -- --check
cargo clippy -p docfoo-cli --all-targets --no-deps --locked -- -D warnings
cargo test --workspace --locked
node scripts/distribution.mjs check
node --test scripts/distribution.test.mjs
cd sidecar
bun install --frozen-lockfile
bun run typecheck
bun run format:check
bun test
```

The sidecar suite also compiles and executes a temporary standalone binary with
release bundling flags to check OAuth auth derivation. It uses a synthetic,
unexpired credential and no provider endpoints or real account credentials.

Format owned code with `cargo fmt -p docfoo-cli` and `cd sidecar && bun run format`.
Rust formatting intentionally targets the CLI crate, not the vendored KG/OCR sources. Build and test locally on Windows and Linux/WSL; GitHub Actions workflows and scheduled dependency bots are removed. Check the declared Rust minimum locally with `cargo +1.88.0 check --workspace --all-targets --locked`. Keep separate Windows and Linux checkouts/build caches so native dependencies and node_modules do not get mixed.

`bash scripts/acceptance.sh` adds offline build/tests and CLI smoke checks after dependencies have been fetched. Its optional live query requires explicit environment opt-in and may spend API credits. Do not claim a real OCR/provider/network integration was tested when only fixtures were used.

## Where changes belong

| Path | Responsibility |
| --- | --- |
| `crates/docfoo-cli/src/cli.rs` | Arguments, help, validation and compatibility aliases |
| `src/commands/` | Thin adapters between parsed arguments and domain modules |
| `src/output/`, `src/output.rs`, `src/terminal.rs` | Human presentation, JSON envelopes and diagnostics |
| `src/backup/`, `src/collections/`, `src/kg/`, `src/resources/` | Domain operations and storage rules |
| `crates/docfoo-cli/tests/` | Process-boundary and integration regressions |
| `crates/docfoo-cli/tests/support/fake-sidecar.rs` | Offline test fixture; never ship in a product archive |
| `crates/docfoo-kg/`, `crates/docfoo-ocr/` | Vendored graph/OCR engines |
| `sidecar/` | Completion/provider service, strict TypeScript checks and stub tests |
| `hermes/` | Hermes plugin and installer |
| `docs/` | Command, integration, architecture and deployment guides |
| `distribution/public/` | Reviewed public documentation/installer allowlist |
| `scripts/`, `.github/` | Local validation/release tooling and the PR checklist |

`src/` entries above are relative to `crates/docfoo-cli/`. See [architecture](docs/architecture/README.md).

## Change rules

- Keep command handlers small. Domain code does not choose stdout presentation; renderers do not perform filesystem/network operations.
- Preserve `docfoo.cli/1` and existing command identifiers. Add a regression test for new flags, aliases, stdout/stderr changes or exit behavior. Reject irrelevant flag combinations instead of silently ignoring them.
- Keep raw Markdown, citations, Slack output and plain reads distinct from human summaries. Never add banners or progress to machine stdout. Use fallible output helpers rather than `println!`.
- Never log credentials or put test credentials in repository files. Prefer hidden prompts/`--key-stdin`; redact reproductions. Backups contain private, unencrypted data.
- Validate archives before mutation. Use bounded manifests, isolated temporary files, staged writes, locks and retained rollback state. Add failure-path tests, not just happy paths.
- Update [the command reference](docs/CLI.md) and [unreleased changelog](CHANGELOG.md) when behavior changes. Root README is an orientation/quick-start, not a second full manual.
- Commit lockfiles with dependency changes. Runtime Pi dependencies stay exactly pinned, with `sidecar/package.json` overrides keeping transitive Pi packages on the same version and a single Pi AI copy; review sidecar and Rust bridge compatibility together. Dependency updates are changes to test, not automatic production upgrades.
- Do not commit binaries, native models, local libraries, environment files, caches or editor state. `.editorconfig` and `.gitattributes` define consistent whitespace and line endings.

## Vendored engines

`scripts/sync-crates.sh` copies from `DOCFOO_UPSTREAM` (default `../DocFoo`); `--check` reports drift. The OCR crate has intentional CLI-local failure/resume fixes. Never run a blanket sync or formatter over the vendor copies without reviewing that diff and preserving these fixes. Current synchronization differences are not automatically regressions.

## Releases and public files

See [the deployment runbook](docs/DEPLOYMENT.md). Public files are curated, not a mirror of this source repository. Source/public installers must remain identical where distribution tooling requires it. Run `scripts/release.ps1` on Windows and `scripts/release.sh` on Linux/WSL from the same committed source revision. Combine the two archives and SHA-256 sidecars in a clean staging directory, verify with `scripts/distribution.mjs verify`, then publish a reviewed draft using the local deployment runbook. Packaging selects `--bin docfoo`, not the fixture binary. Do not overwrite immutable historical archives or claim unreleased features exist in older binaries. Review license/privacy and platform implications in each PR.

Report vulnerabilities privately via [SECURITY.md](SECURITY.md), not in public issues.
