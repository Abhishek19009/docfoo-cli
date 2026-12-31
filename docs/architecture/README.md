# Architecture and ownership

## Runtime boundaries

```text
CLI arguments / help (cli.rs)
          |
process policy (main.rs, terminal.rs)
          |
command adapters (commands/)
          |
domain services (resources, notes, kg, scan, backup, collections, setup, update)
          |                                  |
vendored KG / OCR engines             model sidecar (JSONL / Unix socket)
          |
stable result data --> JSON envelope or human renderer (output/)
```

The binary owns parsing, workspace resolution and exit codes. Commands assemble domain calls and result data. Human rendering is separate from JSON serialization; raw document reads and final KG answers retain their exact content contracts. Terminal policy controls stderr diagnostics and progress. Shell completions do not require a workspace or home directory.

`doctor` is inspection, `setup` is provisioning, and `auth` is credential management. They are separate operations: checking health must not download files, call models, mutate settings or recover user data.

The sidecar is a completion service, not an agent loop. It delegates provider/model/auth operations to Pi 1.1.0's pinned ModelRuntime; sidecar dependency overrides keep transitive Pi packages on the same version. Rust graph/OCR pipelines talk to it through a request-tagged protocol. Provider modules and their cache plumbing live in `sidecar/`; offline tests use a Rust fixture under `tests/support/` or stub completion models.

## Storage and safety

Workspace paths remain desktop-compatible. See [the command reference](../CLI.md#workspace) for precedence, files and environment overrides.

- Read-only operations never scaffold the workspace. Resource paths reject escapes/links; recursive walkers and indexing skip links/hidden caches. Untrusted answer media and quoted sources stay inside the resource library; media paths are not interpreted as prose/LaTeX.
- Settings replacement uses a unique, flushed temporary sibling and atomic file replacement on Windows and Unix. Malformed settings are not silently discarded.
- CLI writers share an OS-held workspace lock. It releases on process termination; its file is intentionally retained to avoid inode races. The desktop app and external tools do not honor this lock.
- Backup creation gathers qualified source paths before writing, refuses self-inclusion, and publishes only a finished archive. It is an app-compatible subset export, not a full copy of every workspace file.
- Restore stages entries, journals phases and original inventory, snapshots live paths and swaps them. A durable done marker distinguishes completed new restores from empty or rolling-back stages. Rollback is retryable; failures retain the journal and only-copy snapshots. There is no single atomic swap for a whole workspace or across filesystems.
- Archive members are streaming-bounded and their actual lengths checked against quota-validated headers, not merely CRCs or declared-size totals.
- Collection installation validates and stages before live replacement; failed promotion rolls back. Graph imports validate schema/counts/SQLite integrity and do not discard active SQLite sidecars. Power-loss-safe collection transactions are not claimed.
- Self-update selects exact release assets, verifies checksums and requires both binaries. Unix pair replacement rolls back on install failure; Windows reports staged `.new` files as pending manual installation. These are not a single atomic power-loss transaction, and checksums do not authenticate publishers.

## Repository boundaries

The CLI is owned here; KG/OCR engines are vendored. Local formatting and Clippy checks target owned code to avoid gratuitous vendor churn. Engine tests still run with the complete workspace. Preserve the OCR-local resume/failure fixes when syncing upstream.

User guidance belongs in [CLI.md](../CLI.md), development rules in [CONTRIBUTING.md](../../CONTRIBUTING.md), and integration/release instructions in their focused guides. [The initial implementation plan](initial-plan.md) is archived history, not a current command contract or test-count claim.
