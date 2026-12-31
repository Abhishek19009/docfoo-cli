# DocFoo deployment record

## Current policy · 2026-10-09

DocFoo builds, tests and publishing run locally on Windows and Linux/WSL. The CI, release and public-document synchronization workflow files and scheduled dependency-bot configuration were removed. GitHub Actions is disabled for `docfoo-cli-source`; historical runs remain as audit evidence, not active release requirements.

Source and public repositories remain separate:

| Purpose | Repository |
| --- | --- |
| Private source/history | [docfoo-cli-source](https://github.com/abhikuriyal-pixel/docfoo-cli-source) |
| Public documentation/downloads | [docfoo-cli](https://github.com/abhikuriyal-pixel/docfoo-cli) |

Both default branches are `main`. Public tracked files are only `README.md`, `LICENSE`, `SECURITY.md`, `SUPPORT.md`, `install.sh` and `install.ps1`. Source refs/history are never pushed publicly; release tags point to independent public documentation commits.

## v0.2.1 verification

- Implementation/source release commit: `b0fe74767bab028164413b078e6549c55455034c`; the private annotated `v0.2.1` tag preserves binary-build provenance.
- Final hosted source verification passed Windows, Ubuntu 22.04 and the Rust 1.88 minimum: [historical CI run](https://github.com/abhikuriyal-pixel/docfoo-cli-source/actions/runs/37864333475).
- Both Windows/Linux build/test/package jobs and draft upload verification passed in the final Actions build: [historical release run](https://github.com/abhikuriyal-pixel/docfoo-cli-source/actions/runs/37864946431). No future release depends on Actions.
- Local Windows checks passed 325 Rust tests with 1 helper ignored, 6 sidecar tests, 12 distribution tests, formatting, strict Clippy, TypeScript/Prettier, offline smoke checks and Rust 1.88 compilation.
- Extracted packages passed local fresh-workspace smoke checks on Windows and WSL Ubuntu 24.04: version/help, sidecar discovery, read-only commands, library reads, backup/restore and compiled-sidecar ping. No model completions or paid-provider calls were requested; fresh native dependency download/setup was not exercised.
- Package READMEs were updated locally before publication to make DocFoo documentation self-contained. Binary/runtime bytes are unchanged from the verified build; archives and SHA-256 sidecars were regenerated and reverified after documentation cleanup.
- [v0.2.1](https://github.com/abhikuriyal-pixel/docfoo-cli/releases/tag/v0.2.1) was published manually on 2026-10-09 and marked Latest with both platform archives and SHA-256 sidecars. Anonymous download URLs returned HTTP 200; remote sizes/digests matched local verified packages. The pinned setup model remained available, and the existing v0.1.5 updater detected v0.2.1 correctly.

## Historical private/public migration · 2026-10-07

Source history and Git tags were retained privately. The public repository was created with independent documentation-only history; no implementation commits were mirrored. No `master` compatibility branch was created. Previously public source and existing MIT grants cannot be recalled.

Seven DocFoo releases (`v0.1.0` through `v0.1.5`, plus `deps-v1`) and their 19 assets were migrated without rebuilding or overwriting bytes. Original titles/notes/prerelease status were retained with explicit migration context. Original publication dates are recorded in ignored migration metadata; new release IDs/timestamps and documentation tag targets were intentional. At migration completion, Latest remained `v0.1.5`; `deps-v1` was not Latest.

After counterpart verification and maintainer approval, the seven private Releases and 19 assets were retired. Private GitHub Releases became empty; source tags/history, verified public Releases and ignored `.deployment-cache/` audit/download backups remained. Existing published versioned bytes are immutable.

Historical verification included anonymous public APIs/downloads, the native Windows v0.1.5 version/updater check, 284 Rust tests with 1 helper ignored, 6 sidecar tests, 12 distribution-helper tests and successful public-doc synchronization. Provider completions and fresh native dependency provisioning were not claimed.

The former `public-release` environment used a destination-scoped `PUBLIC_RELEASE_TOKEN`, stored through GitHub settings without entering token values in chat or source. That environment secret is not used by the current local procedure. Removing workflows does not revoke a token; unused fine-grained publishing tokens should be revoked intentionally through GitHub settings.

See [DEPLOYMENT.md](DEPLOYMENT.md) for local build/test/package/publishing commands, repository boundaries, credential handling, verification and failure recovery.
