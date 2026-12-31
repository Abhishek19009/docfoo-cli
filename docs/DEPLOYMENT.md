# Local builds and public releases

DocFoo CLI is built, tested and published **locally**, on Windows and Linux/WSL. GitHub Actions workflows and scheduled dependency-bot configuration have been removed; Actions is disabled for the source repository. No Actions environment or workflow dispatch is required.

Historical DocFoo migration/Actions evidence remains in [DEPLOYMENT-STATUS.md](DEPLOYMENT-STATUS.md).

## Repository boundaries

| Purpose | Repository |
| --- | --- |
| Private source, tests and history | `abhikuriyal-pixel/docfoo-cli-source` |
| Public documentation and binary downloads | `abhikuriyal-pixel/docfoo-cli` |

- Source `origin` must point to the private repository. Never push source refs/history to the public repository, use `--mirror`, or force-push private history publicly.
- `distribution/public/` is the reviewed public-file allowlist. `scripts/distribution.mjs check` enforces it, source/public license equality and matching installer copies.
- Public release tags point to public documentation commits, not private implementation commits. Automatic GitHub source archives therefore contain documentation/bootstraps only.
- Binaries still contain runtime code. Visibility changes do not recall previously public source or revoke its existing MIT rights. Third-party notices and redistribution terms still require review.
- Keep keys, profiles, local libraries, logs, `.agent/`, `.pi/`, `.deployment-cache/`, native models and generated packages out of source commits.

## Local prerequisites and credentials

Use Rust 1.88+ with Clippy/rustfmt, Node.js 24, Bun 1.3.11 and GitHub CLI. Windows packaging needs the MSVC runtime DLLs listed in `scripts/release.ps1`. Linux packages must be built and validated on Ubuntu 22.04 (glibc 2.35); `scripts/release.sh` rejects newer glibc build hosts. In WSL, explicitly use `wsl -d Ubuntu-22.04`. Use a fresh Linux build cache when moving from a newer distro so native objects linked against newer glibc are not reused. Other distributions are not automatically asserted compatible.

Authenticate through the local credential store, never by pasting tokens into chat or committing them:

```bash
gh auth login
gh auth setup-git
git remote -v
gh repo view --json visibility,nameWithOwner
```

Publishing needs Contents write access to the public destination; repository validation also reads private-source metadata. A public-only publishing token can use a separate private read credential via `SOURCE_READ_TOKEN`. Never echo either credential. Former `PUBLIC_RELEASE_TOKEN` environment secrets are not used by this local procedure; revoke unused fine-grained tokens through GitHub settings when no longer needed.

## Test locally before committing and building

Run the [CONTRIBUTING.md](../CONTRIBUTING.md) checks on both supported platforms. No paid-provider calls are required:

```bash
cargo fmt -p docfoo-cli -- --check
cargo test --workspace --locked
cargo clippy -p docfoo-cli --all-targets --no-deps --locked -- -D warnings
cargo +1.88.0 check --workspace --all-targets --locked
node scripts/distribution.mjs check
node --test scripts/distribution.test.mjs
cd sidecar
bun install --frozen-lockfile
bun run typecheck
bun run format:check
bun test
```

`bash scripts/acceptance.sh` adds offline build/test/CLI smoke checks after dependencies have been fetched. Leave its live-query opt-in unset unless deliberately authorizing API charges. Offline fixtures are not live model/native-download verification.

Use **separate Windows and Linux checkouts/build caches**, preferably keeping the Linux checkout in the WSL Linux filesystem. Do not share platform-specific `node_modules` or Cargo target directories between operating systems. Build both packages from the same committed source revision and retain the commit hash privately.

## New version and local packages

1. Choose an unused semantic version; check public Releases and existing source tags. Do not reuse a published version during routine publishing. The maintainer authorized the v0.1.0 series reset and its documentation refresh rebuild; both retain `deps-v1` and private source history/tags. These exceptions are recorded in the changelog.
2. Update `[workspace.package].version` in `Cargo.toml` and the CLI package entry in `Cargo.lock`; validate with `cargo check --locked`.
3. Write release notes in `distribution/release-notes.md` and `docs/releases/`. Use the version tag alone for the release title and notes heading, for example `v0.1.0`, without a product-name prefix. Update public templates/installers where appropriate. Do not auto-export private commit logs.
4. Test, commit and push privately. Record `git rev-parse HEAD` and use that exact revision in both local checkouts. A private annotated version tag is an optional audit record; never copy it to public Git.
5. Build Windows in PowerShell:

```powershell
.\scripts\release.ps1
```

6. Build Linux inside Linux/WSL:

```bash
bash scripts/release.sh
```

Both scripts build `--bin docfoo` and its matching frozen-lockfile model sidecar. Windows includes MSVC runtime DLLs. Generated packages go to `dist/`; no native dependency/model download is part of the ordinary package build.

## Stage, verify, synchronize and publish

Combine only these four files in a clean local staging directory, copying the Linux results from WSL as needed:

```text
docfoo-cli-X.Y.Z-windows-x64.zip
docfoo-cli-X.Y.Z-windows-x64.zip.sha256
docfoo-cli-X.Y.Z-linux-x64.tar.gz
docfoo-cli-X.Y.Z-linux-x64.tar.gz.sha256
```

Do not point verification at an entire build directory containing unpacked packages, logs or old versions. Review archive contents: only binaries, public installation documentation, licenses and required runtime files belong in the package.

```bash
node scripts/distribution.mjs preflight --version X.Y.Z --notes distribution/release-notes.md
node scripts/distribution.mjs verify --version X.Y.Z --artifacts /path/to/staging
node scripts/distribution.mjs sync
node scripts/distribution.mjs publish --version X.Y.Z --artifacts /path/to/staging --notes distribution/release-notes.md
```

`sync` clones only the public repository into a temporary directory, checks visibility/default branch and commits only allowlisted files. It never pushes this source checkout. `publish` uploads the exact verified files, creates a public **draft**, and verifies remote sizes/digests (or re-downloads when digests are absent). It refuses existing versions and never creates a private GitHub Release. Prerelease version strings are marked appropriately.

Before publication, inspect notes and assets/checksums, review third-party obligations, and extract/run both packages in isolated fresh workspaces. Verify version, sidecar discovery, help, read-only commands and backup/restore smoke behavior. Do not overwrite a personal installation or library while testing.

For a reviewed stable release:

```bash
gh release edit vX.Y.Z --repo abhikuriyal-pixel/docfoo-cli --draft=false --latest
```

Verify anonymous downloads and `releases/latest`, the pinned `deps-v1` model URL, and an older client's `update --check`. `deps-v1` must never be Latest. Retain local hashes, source revision and validation notes privately. Windows executables are unsigned; SHA-256 checks corruption, not publisher identity.

## Historical migration and private-release retirement

The private/public split and migrated versions are historical, not a routine publishing step. Original source tags/history and ignored `.deployment-cache/` audit/download backups remain; historical release bytes must not be rebuilt or overwritten. The shared helper's `migrate` and `retire-private` operations remain available for controlled maintenance, not ordinary local releases.

```bash
# Read-only verification of old private releases against public counterparts:
node scripts/distribution.mjs retire-private
# Only with explicit maintainer approval:
node scripts/distribution.mjs retire-private --apply
```

Retirement verifies notes/title/prerelease status, exact asset names/sizes and digests before deleting private release IDs. It does not delete source tags, public assets or source history. An empty private release inventory is a no-op. Independent public history and existing MIT grants are preserved.

## Failure handling

- Failed draft: keep unpublished, inspect local logs, fix the cause and deliberately remove an abandoned draft before retrying. Uploaded files alone are not proof of a successful release.
- Bad published binary: warn/deprecate and ship a new version, never replacement bytes under the old version.
- Wrong public docs: correct the template privately and sync again; never force-push source history publicly.
- Credential problem/leak: revoke and replace the relevant credential without echoing tokens. Removing a workflow does not itself revoke a token.
- Incomplete platform build: do not publish a Windows-only release when the version promises both Windows and Linux.
