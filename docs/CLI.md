# Command reference

This reference describes the current source checkout. See [the changelog](../CHANGELOG.md)
for release changes and [CONTRIBUTING.md](../CONTRIBUTING.md) for building,
tests and sidecar development. Older binary releases may lack newer options.

## Command families

| Workflow | Commands |
| --- | --- |
| Document library | `scan`, `resources`, `notes` |
| Knowledge graph | `kg` (index, query, status) |
| Data management | `backup`, `restore`, `collections` |
| Configuration and health | `providers`, `models`, `model`, `auth`, `setup`, `doctor` |
| Application | `version`, `update`, `completions` |

Action flags are retained: use `docfoo resources --list`, not `resources list`.
Each `--help` groups actions, options and examples. Options for a different
operation are rejected rather than ignored; positive counts and page numbers
are validated before any model work starts. The discovery commands `providers`
and `models` list directly, without requiring an action flag.

## Configuration and health

```bash
docfoo doctor [--json]                         # local, read-only; no network
docfoo setup --check [--json]                  # dependency file availability
```

Doctor checks workspace paths, sidecar discovery, native file availability,
model selection and pending restore recovery. `data.ready` summarizes these
local checks; diagnostic reports exit successfully even when warnings are
present. It does not validate provider credentials, native library loading or
network access. Use `auth --status` for provider configuration. Neither doctor
nor `setup --check` provisions files or performs recovery.

`setup` downloads pinned native scan dependencies into `<workspace>/models`.
It does **not** install the model sidecar: keep the matching `docfoo-agent`
next to `docfoo`. On Linux/WSL, an optional persistent sidecar uses
`<workspace>/.agent/sidecar.sock`; see [Hermes integration](HERMES.md).

### Models and credentials

```bash
docfoo version [--verbose] [--json]
docfoo providers [--search TEXT] [--configured] [--refresh] [--json]
docfoo models [--provider PROVIDER] [--search TEXT] [--configured] [--vision] [--refresh] [--json]
docfoo model --list [--provider PROVIDER] [--refresh] [--json]  # retained for compatibility
docfoo model --get [SLOT]                 # SLOT: chat | scan | scan-analysis | kg
docfoo model --set SLOT provider/model
docfoo auth --status [--provider PROVIDER] [--json]  # includes available loginMethods
# ChatGPT Plus/Pro subscriptions use openai-codex, not the openai API-key provider:
docfoo auth --login openai-codex
# Any provider advertising oauth in auth --status supports --login:
docfoo auth --login PROVIDER [--no-browser]
docfoo auth --set PROVIDER               # hidden prompt on an interactive terminal
secret-command | docfoo auth --set PROVIDER --key-stdin
# Legacy --key KEY remains supported, but exposes secrets in process arguments/history
docfoo auth --logout PROVIDER
```

API-key authentication in JSON/non-interactive mode requires `--key-stdin`
(preferred) or `--key`; it never opens a hidden interactive prompt. Keys must be
nonempty, single-line UTF-8. Provider status and verbose diagnostics do not print keys.

Browser/device OAuth login requires interactive stdin and stderr and rejects
`--json` before starting a sidecar. It prints the login URL on stderr and opens
the default browser. `--no-browser` prints the URL without launching anything:
open it in another browser profile/private window to choose a different account.
Provider choices, device codes and hidden manual callback/code entry are supported;
a localhost callback completes automatically without requiring Enter. Esc/Ctrl+C
cancels; login times out after ten minutes. Login URLs/device codes are sensitive:
do not share the terminal transcript. Pi stores and refreshes tokens; DocFoo does
not print access/refresh tokens or pasted authorization codes. Subscription access
and usage limits depend on the provider/account; signing in does not convert a
ChatGPT subscription into OpenAI API credits.
Malformed/unreadable model-selection.json is an error, not an empty configuration;
repair it before changing models. Unknown settings keys are preserved.

#### Discover providers and supported models

Start with `docfoo providers` for a compact table of **all known providers**,
including unconfigured ones. It shows provider IDs/names, known chat-model counts,
current-profile authentication status and available login methods. Browser/device
login and API-key setup are called out separately. ChatGPT subscriptions use
`openai-codex`; `openai` uses API credentials, not ChatGPT Plus/Pro login.

```bash
docfoo providers --search openai
docfoo --profile plus-one providers --configured
docfoo --profile plus-one models --provider openai-codex
docfoo models --search gemini --vision
docfoo models --provider openai-codex --refresh --json
```

`models` groups rows by provider, with copyable `provider/model` keys, display
names, input modalities, reasoning support, context window and maximum output
(tokens). Search is case-insensitive over provider/model IDs and display names;
`providers --search` searches provider IDs/names only. Filters combine. An exact
unknown `--provider` is a usage error with a discovery hint; no search matches
returns a successful empty result with filter guidance.

`--configured` means credentials are present for the selected auth profile or
its environment/configuration. It does **not** validate the login or prove account
entitlement to every catalog model. `--vision` includes only models explicitly
advertising **image input**; this is useful for OCR/figure analysis, not a claim of
native PDF input, image generation, or OCR quality. Missing capability metadata
is shown as `unknown`, never guessed as `no`; unknown image support is excluded
by `--vision`. This browser lists the chat/completion models used by DocFoo's
scan/index/query pipeline, not classifier-only or image-generation models.

Empty catalogs still appear in the provider overview; an explicitly requested
provider stays visible in `models`, with login/refresh hints even when no models
are known. Zero counts can mean missing discovery/authentication or a provider
that only serves other model types. Catalog browsing never changes credentials
or saved model slots. Custom catalogs/auth are resolved from the selected profile;
reuse the same `--workspace`/`--profile` when following displayed commands.

`--refresh` on `providers`/`models` (or legacy `model --list --refresh`) re-fetches
Pi's model catalogs over the network before listing. Catalog discovery may need
a provider login; it makes no model completions. Cached/bundled metadata can
include models unavailable to your account.

JSON keeps the `docfoo.cli/1` envelope with command `providers` or `models`.
`data.profile`/`agentDir` identify the active auth store. `providerCount` and
`modelCount` describe the displayed result; `totalProviderCount` and
`totalModelCount` describe the unfiltered known chat catalog. A provider's own
`modelCount` is its full known count even when its returned `models` array is
filtered. The provider overview omits model arrays. Model rows add optional
`input` and `reasoning` alongside existing token limits; absent fields mean
unknown. Existing `model` command identifiers and payloads remain compatible.

### Multiple accounts in different terminals

Use a named auth profile per account; this does not switch the document library:

```bash
# One-time login, sequentially (browser callbacks can share a localhost port):
docfoo --profile plus-one auth --login openai-codex
docfoo --profile plus-two auth --login openai-codex --no-browser
# Open the second URL in a different browser profile/private window.
docfoo --profile plus-one models --provider openai-codex
```

Choose an actual model key from that catalog, then pin each terminal's profile:

```powershell
# PowerShell terminal 1
$env:DOCFOO_PROFILE = 'plus-one'
docfoo scan a.pdf --text-model openai-codex/MODEL_ID --output batch-one
docfoo kg --index --scope batch-one --model openai-codex/MODEL_ID

# PowerShell terminal 2
$env:DOCFOO_PROFILE = 'plus-two'
docfoo scan b.pdf --text-model openai-codex/MODEL_ID --output batch-two
docfoo kg --index --scope batch-two --model openai-codex/MODEL_ID
```

Bash/zsh: `export DOCFOO_PROFILE=plus-one` (or `plus-two` in the other terminal).
An explicit global `--profile NAME` overrides the environment, before or after
any subcommand. There is no saved global active profile to race between shells.
`auth --status` reports `profile`, `agentDir` and provider `loginMethods` without
credential values; `version --verbose` also shows the resolved profile/path.
`auth --set`, `--login` and `--logout` affect only the selected profile. Logout
removes the stored credential, not environment variables or browser sessions,
and does not revoke the account's authorization at the provider.

Separate scans and indexes of different graph scopes can run concurrently in
one workspace. Per-document leases prevent scans from sharing an output directory;
two scans of the same source may create suffixed directories rather than share
work. Indexing refuses a document while its scan is actively writing it; retry
after that scan finishes. Two indexes of the same graph are rejected. Backup,
restore, collection replacement and other exclusive workspace operations remain
blocked while scans/indexes run. Close the desktop app before concurrent writers:
it does not honor CLI locks. Separate workspaces remain available when full
library/settings isolation is desired.

### Knowledge graph

```bash
# Build or refresh the whole-library graph (progress on stderr)
docfoo kg --index

# Scope a build to one resources folder
docfoo kg --index --scope papers/ml

# Show built graphs and counts
docfoo kg --status [--scope DIR] [--json]

# Ask a question: one-shot final answer, no agent loop
docfoo kg --query "How are the National Education Policy 2020 and the NCF connected?"

# Machine-readable envelope (answer + citations + figures + sources)
docfoo kg --query "What is axial cross-attention?" --scope single_column_test --json

# Slack-ready output: `$…$` math -> Unicode, [doc.md:75-89] citations ->
# inline-code chips, figures -> MEDIA: lines; compact Sources unless
# --no-sources; --hermes-final adds the [[hermes:final]] sentinel
docfoo kg --query "..." --format slack --hermes-final [--no-sources] [--plain-tables]

# Persist the turn to an app-compatible kg-chats/ entry
docfoo kg --query "..." --save
```

Indexing uses the same visible Markdown discovery as resource browsing, skips
hidden cache directories and symbolic links, and preserves raw source hashes.
After restoring/changing documents, rebuild the affected scopes; backup/restore
does not replace graphs.

Query flags: `--scope DIR`, `--model provider/model`, `--reasoning off|minimal|…|max`,
`--snapshot` (JSON-only bounded graph/query replay), `--progress` (content-free live stages), `--stream` (synthesis deltas to stderr), `--save`, `--hermes-final`,
`--plain-tables`, `--no-sources`, `--quote-sources`, `--max-chars N`.
Local figure/media directives and quoted sources are confined to resources/;
model-generated paths cannot upload/read arbitrary local files. Only supported
local image files become MEDIA directives. Their paths are kept out of text/math
conversion, including Windows separators and dollar/underscore characters.

#### Request-local decision model

`kg --query` also accepts `--decision-provider openrouter|opencode|typesafe`,
`--decision-model ID`, and `--no-decision-routing`. These flags apply only to
this query and never rewrite `kg-settings.json`. They require `--query`;
empty/whitespace model IDs and unknown providers are rejected before retrieval.
The decision model is independent of the generative writer (`--model`).

A model/provider override enables routing and clears the workspace API-key
override for this request: credentials come from the chosen provider's environment
variable (`OPENROUTER_API_KEY`, `OPENCODE_API_KEY`, or `TYPESAFE_API_KEY`).
`--no-decision-routing` wins over these overrides and keeps the existing retrieval
fallback, useful when a hosting application has no resolved decision credentials.
Decision errors remain non-fatal; another decision model is never substituted.
Without these flags, the existing standalone workspace configuration/defaults apply.

```bash
docfoo kg --query "What changed?" --decision-provider openrouter --decision-model typesafe/jev-1.13
```

`kg --status --json` advertises `kg.decision-model/1`. Integrations should check
this before passing the flags to an installed release. Credentials belong in
environment variables, never these flags or saved query metadata.

#### Live query status

`docfoo kg --query "..." --json --progress` emits newline-delimited stderr
records prefixed with `DOCFOO_QUERY_PROGRESS `:

```text
DOCFOO_QUERY_PROGRESS {"schema":"docfoo.kg.query-progress/1","seq":1,"phase":"starting"}
```

`kg --status --json` advertises `kg.query.progress.v1`. Check this capability
before passing `--progress` to older versions. Phases are `starting`,
`searching`, `routing`, `selecting`, `traversing`, `preparing`, `waiting`,
`writing`, and `finalizing`. Not every query visits every phase. They reflect
real pipeline events; `writing` is emitted only on the first synthesis text
delta, not a timer. Duplicate phases are coalesced and records are flushed
immediately. Frames contain no query, evidence, answer, reasoning or error
text. Stdout remains the ordinary final answer/JSON envelope. `--quiet`
suppresses these records, and `--progress` cannot be combined with `--stream`.
Progress is not an extra model call and does not enable token streaming in a
consumer's UI. Unknown future phases should be ignored.

#### Query replay snapshots

`docfoo kg --query "..." --json --snapshot` adds `data.replay` with schema
`docfoo.kg.replay/1`: `scope`, `buildUid`, `nodes` (`id,name,type,degree`),
`edges` (`source,target,rel`), evidence `sections` (`title,ids`), and authentic
`frames` (`type:"stage",pass,seq,step,data`). Ordinary query output is unchanged.
`kg --status --json` advertises `kg.query.snapshot.v1` in `data.capabilities`.
Consumers must check that capability before passing the new flag.

Small graphs are complete. Large graphs prioritize recorded entities, evidence
and one-hop context, limited to **1,000 nodes / 4,000 edges / 500 frames** (plus
an overflow marker). `totalNodes/totalEdges`, `omittedNodes/omittedEdges`,
`traceTruncated` and `eventListCap:64` describe these bounds. Stage lists are
already bounded by retrieval; replay is not a log of every internal BFS node.
One SQLite read transaction pins the queried graph through export, without
hydrating the whole graph. Payloads over 4 MB, or export failures, return
`replayError` without invalidating the answer. No HTTP visualizer is started.
Snapshots are returned, not saved by CLI `--save`; client applications own
snapshot history and backup retention.

### Resources and notes

```bash
# One level of the library (folders summarized: files, md, figures, size)
docfoo resources --list [--rel DIR] [--figures] [--json]

# Full recursive tree with children and figure paths
docfoo resources --list --tree [--rel DIR] [--json]

# Read a line window (numbered by default, like the agent tools)
docfoo resources --read card/content.md [--offset N] [--limit N] [--plain] [--json]

# Only the ready-to-paste figure markdown lines
docfoo resources --read card/content.md --figures

# Headings with line numbers and per-section figure/table counts
docfoo resources --outline card/content.md [--json]

# Case-insensitive substring search with optional context
docfoo resources --search "query" [--rel DIR|FILE] [--context 0-5] [--limit N] [--json]

# Notes (read-only)
docfoo notes --list [--resource card/content.md] [--json]
docfoo notes --read NOTE_ID [--json]
```

The resource commands are read-only and never change files. Paths must stay
relative to resources/; absolute, drive-relative, dot-segment and symbolic-link
paths are rejected. Recursive walkers skip links instead of following cycles.
`--plain` emits only the bounded text window: no header, figures appendix or
paging footer. The JSON text and numberedText windows share the read budget.

`--read` output is line-numbered (`NNNNN | text`) so citations stay exact; the
JSON envelope also carries `text` (plain), `nextOffset`, and the window's
figures. Nothing in this stage writes to the workspace.

### Backup, restore and collections

```bash
# Create a docfoo-backup v1 zip (app-compatible)
docfoo backup [--out FILE] [--json]

# Restore a backup (interactive confirmation; JSON/piped use requires --yes)
docfoo restore FILE [--yes] [--json]

# Community collections
docfoo collections --list [--json]
docfoo collections --info ID|NAME [--type resource|kg] [--json]
docfoo collections --download ID|NAME [--type resource|kg] [--name NAME] [--force] [--json]
```

The backup format remains compatible with the desktop app. It includes resources,
notes, read state and supported sessions/chats metadata, **not** model settings,
credentials, native models, graphs or kg-chats. Backups are not encrypted.
Keep output outside resources/, chats/ and agent sessions/; it cannot include
itself or replace backed-up JSON data. Archive creation publishes a completed
temporary file, so failure does not truncate an existing backup.

Restore validates and stages entries, snapshots live data, and swaps paths on
their respective filesystem. This is a journaled multi-path operation, not one
atomic whole-workspace swap. The next confirmed restore recovers an interrupted
operation first. New journals require a durable completion marker; an empty
stage is not assumed to prove success. Rollback phases and original inventory
make interrupted rollback retryable, including empty-backup restores.
Recovery failures retain the journal and only-copy snapshots;
do not delete tmp/restore-* or tmp/pre-restore-* when troubleshooting. Close the
desktop app and other workspace writers before restoring. CLI writers share an
OS-held lock; the desktop app does not honor it. An agent directory on another
filesystem may cause restore to fail safely instead of crossing volumes.

Collections are fully read and staged before installation. Forced resource
replacement rolls back on an installation error. Existing graph replacement
requires `--force`, a valid compatible SQLite graph, and no SQLite sidecars.
Stop graph writers/checkpoint the database before replacing it. Collection
replacement is failure-safe but not a power-loss transaction; retained recovery
paths are reported if rollback cannot finish.

### Scan and setup

```bash
# Provision scan's native dependencies into <workspace>/models.
# Pinned + checksummed downloads (Windows and Linux): ONNX Runtime 1.28.0,
# PDFium 151.0.7881.0 and the PP-DocLayoutV3 layout model. Valid files are
# skipped; progress goes to stderr and a JSON envelope to stdout.
# `--from DIR` copies the model from a local DocFoo models/ folder instead.
docfoo setup [--check] [--from DIR] [--layout-model-url URL] [--force] [--json]

# OCR one or more PDFs/images into resources/<destination>/<stem>/
# --jobs N scans up to N documents at once (default 1, sequential);
# --parallel N tunes region OCR requests inside each document,
# or whole-page OCR requests with --no-layout (1-40, default 4).
docfoo scan FILE... [--jobs N] [--parallel N] [--text-model KEY]
                [--figure-model KEY] [--reasoning LEVEL] [--output DEST] [--pages 1,2,3]
                [--prompt TEXT] [--analysis-prompt TEXT] [--no-figures] [--no-layout] [--json]

# Skip layout detection; OCR up to four complete pages at once.
docfoo scan paper.pdf --no-layout --parallel 4
```

`--no-layout` never loads the layout model or ONNX Runtime. Each selected page
is rendered/downscaled normally, then sent as a single image to the text OCR
model using the same prompt/reasoning settings. `--parallel N` processes up to
N pages per document concurrently in bounded batches; Markdown stays in the
requested page order, regardless of response order. `--jobs` still controls
concurrent documents (so `--jobs 2 --parallel 4` allows up to eight OCR requests).

This mode does not detect/extract figure or table crops, and makes no separate
asset-analysis requests. `--figure-model` and `--analysis-prompt` are rejected
with `--no-layout`; `--no-figures` is allowed but redundant. A successful empty
OCR reply preserves the full scanned page as an image instead. PDFs require
only PDFium; images need no native scan dependencies. `setup --check` still
reports readiness for the complete, layout-aware dependency set. Its JSON
`data.capabilities` includes `scan.no-layout/1` to advertise this flag.

### Scan failures and resume

Transient network/provider failures get **three total attempts** (two retries)
with cancellation-aware backoff. Invalid credentials/models/requests fail fast.
A page that fails rendering/layout, text OCR **or enabled figure/table analysis**
is checkpointed as failed, then scanning continues with later requested pages.
Cancellation still stops the scan. Incomplete scans do not start queued documents;
parallel documents already running keep their own results. A successful response with no usable text instead keeps
the crop as an image (or generic asset alt text), and counts as completed work.
Token-limited/truncated replies are failures, never completed OCR or fallbacks.

Completed pages remain in `content.md` in requested order, including pages after
failures. Failed pages get explicit incomplete-page markers, never truncated OCR
or a completion checkpoint. Successful region OCR, asset descriptions and page
failures are journaled as they are collected. Output/checkpoint write errors remain
fatal rather than being silently ignored.

Partial JSON results include `failedPages` (all failed 1-based page numbers) and
`failures` (objects with `page` and `message`), alongside `partial: true` and the
count of **successfully completed** pages. Human output lists pages to retry.
The legacy `message` and `failedPage` retain the first failure, or the stopping
page/message on cancellation; cancelled/unstarted pages are not page failures.

Rerun the **same source, output destination and layout mode** to resume automatically.
Source SHA-256, render settings and layout mode identify checkpoints, including suffixed directories;
OS locks recover after process termination without taking over a live scan.
Changing the OCR model/prompt reuses completed text and affects unfinished work.
Changed source bytes/render settings/layout mode, or unverified legacy output,
get a separate folder rather than stale OCR. Both modes reuse successful later
pages and retry only unfinished pages/regions/assets. Successful retries clear the
failure checkpoints and replace incomplete markers when rebuilding Markdown.
Keep the checkpoint files and `assets/` together.
Build both the Rust CLI and the sidecar when updating this behavior.

`--text-model` and `--figure-model` are the preferred spellings; the historical
`--text_model` and `--figure_model` aliases are still accepted. `--figure-model`
defaults to `--text-model`; `--no-figures` disables figure and
table analysis (asset crops are still saved). The effective native paths honor
`DOCFOO_LAYOUT_MODEL`, `DOCFOO_ORT_DLL` and `DOCFOO_PDFIUM_DLL`, and
`DOCFOO_MODELS_DIR` overrides the models directory (default `<workspace>/models`).

Scan `--reasoning` defaults to **off** and applies to region or whole-page OCR and
figure/table analysis, including parallel documents. Levels are `off`,
`minimal`, `low`, `medium`, `high`, `xhigh`, and `max`; `default` lets the model
decide. No workspace setting or environment variable changes the scan default.
`setup --check --json` (and `setup --json`) advertises `scan.reasoning/1` in
`data.capabilities`; integrations should check this before passing the flag.
KG queries and indexing continue to use their independent `kg --reasoning` flag.

Global flags: `--workspace DIR`, `--json`, `--format markdown|slack|json`,
`--quiet`, `--verbose`, `--no-color`. Flags work before or after a command.
Quiet suppresses progress (including setup/downloads and query streams), not
results, errors or safety warnings. Verbose adds context on stderr and makes
`version` include paths. Colors are automatic on a terminal; `--no-color` or
`NO_COLOR` disables them, including help and usage errors. Slack rendering flags
require `--format slack`.

## Workspace

The workspace resolves in this order:

1. `--workspace DIR`
2. `$DOCFOO_WORKSPACE`
3. `~/.docfoo` (`%USERPROFILE%\.docfoo` on Windows)

Native scan dependencies live in `<workspace>/models` (`~/.docfoo/models` by
default); `DOCFOO_AGENT_DIR` and `DOCFOO_MODELS_DIR` override the derived
agent and models directories. The layout matches the desktop app's `db/`
folder, so you can point `--workspace` at an existing DocFoo library. Model slots, provider
credentials and KG settings are shared with the app (`model-selection.json`,
Pi `auth.json`, `kg-settings.json`) when using the default auth profile.

Auth profile resolution: `--profile NAME`, then `DOCFOO_PROFILE`, then `default`.
The default profile keeps the existing agent directory unchanged. Named profiles
use `<agent-base>/profiles/NAME`, where agent-base is `DOCFOO_AGENT_DIR` or
`<workspace>/.agent`. Names are 1–64 lowercase letters, digits, `-` or `_`, start
with a letter, and cannot be Windows reserved device names. Merely resolving a
profile does not create it. Each profile has its own `auth.json`, `models.json`,
`models-store.json` and default sidecar socket. Existing credentials/custom model
configuration are **not** copied into a new profile. Workspace documents, graphs,
native dependencies, saved model slots, KG settings and desktop session/chat
metadata stay shared; backups/restores still use the agent base for sessions.
Use per-call
`--text-model`/`--figure-model`/`--model` to avoid changing shared choices.

Profiles isolate stored credentials, not the process environment or ambient cloud
credentials. Provider environment variables still apply when no stored credential
is available. Custom `models.json` configuration belongs in the selected agent
directory. On Unix, a reused sidecar socket must identify the same agent directory;
a mismatched or old daemon is rejected before using its credentials. If you set
`DOCFOO_SIDECAR_SOCKET`, point it at a daemon started with that profile's
`DOCFOO_AGENT_DIR`, or unset it to use a profile-local socket/spawned sidecar.
Build/install the matching CLI **and** sidecar when upgrading.

## Output contract

Data commands emit a `docfoo.cli/1` JSON envelope with `--json` (which takes
precedence over `--format`). Help, the built-in `--version`, and shell completion
scripts intentionally remain ordinary text. Human summaries are not a parsing
API; use JSON for scripts. Example:

```json
{
  "ok": true,
  "schema": "docfoo.cli/1",
  "command": "kg.query",
  "workspace": "/home/abhishek/.docfoo",
  "data": {
    "answer_markdown": "…[card/content.md:75-89]…",
    "citations": [{ "file": "card/content.md", "line_start": 75, "line_end": 89 }],
    "figures": [{ "path": "card/assets/f.png", "abs_path": "/…/f.png" }],
    "sources": [{ "doc": "card/content.md", "start_line": 75, "end_line": 89 }]
  }
}
```

Errors use the same envelope with `"ok": false` and an `error` object carrying a
stable `code` (`usage`, `not_found`, `not_implemented`, `io`, `json`, `error`).
Human mode writes errors to stderr. Exit codes: `0` success, `1` runtime error,
`2` usage error. Argument-parser errors in JSON mode use command `cli` and
workspace `<unresolved>`; runtime command identifiers are unchanged. A closed
stdout pipe exits cleanly instead of panicking. Multi-file and partial scans
retain their historical success envelope: consumers must check each result's
`ok`, `partial`, and `cancelled` fields, not only the process status.

## Install and update

```bash
# Linux/WSL: install the latest release (and scan deps) into ~/.local/bin
curl -fsSL https://raw.githubusercontent.com/abhikuriyal-pixel/docfoo-cli/main/install.sh | bash

# Windows (PowerShell): install to %USERPROFILE%\.docfoo\bin, add it to PATH,
# then provision scan dependencies with `docfoo setup`
irm https://raw.githubusercontent.com/abhikuriyal-pixel/docfoo-cli/main/install.ps1 | iex

# From a checkout instead: ./install.sh --local

# Check for or download a newer release
docfoo update --check
docfoo update

# Shell completions
docfoo completions bash        # bash | zsh | fish | powershell | elvish
```

Release artifacts are `docfoo-cli-<version>-linux-x64.tar.gz` and
`docfoo-cli-<version>-windows-x64.zip` plus `.sha256` sidecars; `scripts/release.sh`
and `scripts/release.ps1` build them locally, and they are published to the public
`abhikuriyal-pixel/docfoo-cli` repo. The `install.sh`/`install.ps1` bootstraps
and `docfoo update` read `DOCFOO_REPO` if you mirror releases elsewhere.
Updates require the matching binary pair and a valid SHA-256 sidecar. On Windows,
`update` stages `docfoo.exe.new` and `docfoo-agent.exe.new`; installation is
pending until you stop both processes and replace the old pair. JSON reports
`pendingManualInstall: true`. On Unix, prepared binaries replace the pair with
rollback on installation failure (not a power-loss transaction). GitHub tokens
are never attached to an arbitrary `DOCFOO_UPDATE_API_URL`.

## Providers and models

Model slots live in `<workspace>/model-selection.json` and are shared with the
desktop app. Credentials go through Pi in the selected auth profile's `auth.json`
(default `<workspace>/.agent/auth.json`), using `auth --set` or `auth --login`;
custom OpenAI-compatible providers can be declared in that profile's `models.json` with an environment key
(`"apiKey": "$MY_API_KEY"`). The sidecar also bundles Inception and InferX as
local provider modules compiled into `docfoo-agent` (no `models.json` entry
needed; their catalogs refresh from `/v1/models`). On Linux/WSL the systemd
sidecar reads key overrides
from `~/.config/systemd/user/docfoo-sidecar.env`. See `docs/HERMES.md`
("Custom providers") for a worked example.

## Hermes (Slack)

See [`HERMES.md`](HERMES.md) for the full guide. Install the
`docfoo_plugin` Hermes plugin once so a `--hermes-final` tool result becomes
the final Slack answer with no second model pass:

```bash
python3 hermes/install.py      # Linux/WSL
python hermes\install.py       # Windows
```

The plugin lives outside the Hermes repo (`~/.hermes/plugins/docfoo_plugin/`),
so `hermes update` never wipes it. See [`hermes/README.md`](../hermes/README.md).
