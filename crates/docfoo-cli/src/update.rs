use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::error::{CliError, Result};
use crate::util::sha256_file;

const DEFAULT_REPO: &str = "abhikuriyal-pixel/docfoo-cli";
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;
const EXTRACT_QUOTA: crate::util::Quota = crate::util::Quota {
    max_entries: 4096,
    max_entry_bytes: MAX_BINARY_BYTES,
    max_total_bytes: 1024 * 1024 * 1024,
    max_ratio: 1000,
    ratio_min_bytes: 8 * 1024 * 1024,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksum_url: Option<String>,
}

impl ReleaseInfo {
    pub fn is_newer_than(&self, current: &str) -> bool {
        match (
            semver::Version::parse(&self.version),
            semver::Version::parse(current),
        ) {
            (Ok(latest), Ok(current)) => latest > current,
            _ => false,
        }
    }
}

pub fn repo() -> String {
    std::env::var("DOCFOO_REPO")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.into())
}

pub fn platform_tag() -> &'static str {
    if cfg!(windows) {
        "windows-x64"
    } else if cfg!(target_arch = "aarch64") {
        "linux-arm64"
    } else {
        "linux-x64"
    }
}

fn archive_suffix() -> &'static str {
    if cfg!(windows) {
        ".zip"
    } else {
        ".tar.gz"
    }
}

fn agent(timeout_secs: u64) -> ureq::Agent {
    ureq::config::Config::builder()
        .timeout_per_call(Some(Duration::from_secs(timeout_secs)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

fn user_agent() -> String {
    format!("DocFoo-CLI/{}", env!("CARGO_PKG_VERSION"))
}

fn github_token() -> Option<String> {
    ["DOCFOO_UPDATE_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"]
        .iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .map(|token| token.trim().to_string())
                .filter(|token| !token.is_empty())
        })
}

fn is_github_host(url: &str) -> bool {
    url.starts_with("https://github.com/")
        || url.starts_with("https://api.github.com/")
        || url.starts_with("https://objects.githubusercontent.com/")
}

pub fn parse_release(body: &Value) -> Option<ReleaseInfo> {
    let tag = body.get("tag_name")?.as_str()?.to_string();
    let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
    semver::Version::parse(&version).ok()?;
    let assets = body.get("assets")?.as_array()?;
    let candidates = [
        format!(
            "docfoo-cli-{version}-{}{}",
            platform_tag(),
            archive_suffix()
        ),
        format!("docfoo-{version}-{}{}", platform_tag(), archive_suffix()),
    ];
    let asset = candidates
        .iter()
        .find_map(|wanted| assets.iter().find(|asset| asset_name(asset) == wanted))?;
    let name = asset_name(asset).to_string();
    let url = asset_url(asset);
    if url.is_empty() {
        return None;
    }
    let checksum_url = assets
        .iter()
        .find(|asset| asset_name(asset) == format!("{name}.sha256"))
        .map(asset_url)
        .filter(|url| !url.is_empty());
    Some(ReleaseInfo {
        tag,
        version,
        asset_name: name,
        asset_url: url,
        checksum_url,
    })
}

fn asset_name(asset: &Value) -> &str {
    asset
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
}
fn asset_url(asset: &Value) -> String {
    asset
        .get("browser_download_url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .into()
}

pub fn check() -> Result<Option<ReleaseInfo>> {
    let api = std::env::var("DOCFOO_UPDATE_API_URL")
        .unwrap_or_else(|_| format!("https://api.github.com/repos/{}/releases/latest", repo()));
    let mut request = agent(60)
        .get(&api)
        .header("User-Agent", &user_agent())
        .header("Accept", "application/vnd.github+json");
    if is_github_host(&api) {
        if let Some(token) = github_token() {
            request = request.header("Authorization", &format!("Bearer {token}"));
        }
    }
    let mut response = request
        .call()
        .map_err(|error| CliError::Message(format!("update check failed: {error}")))?;
    let status = response.status().as_u16();
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(CliError::Message(format!(
            "update check failed: GitHub returned {status}"
        )));
    }
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|error| CliError::Message(format!("update check failed: {error}")))?;
    let body: Value = serde_json::from_str(&text)
        .map_err(|error| CliError::Message(format!("update check failed: {error}")))?;
    let release = parse_release(&body).ok_or_else(|| CliError::Message(format!("the latest release has no valid {} archive; use a release with matching platform assets", platform_tag())))?;
    Ok(Some(release))
}

fn download(url: &str, destination: &Path) -> Result<()> {
    let mut request = agent(900).get(url).header("User-Agent", &user_agent());
    if is_github_host(url) {
        if let Some(token) = github_token() {
            request = request.header("Authorization", &format!("Bearer {token}"));
        }
    }
    let response = request
        .call()
        .map_err(|error| CliError::Message(format!("download failed: {error}")))?;
    if response.status().as_u16() != 200 {
        return Err(CliError::Message(format!(
            "download failed: server error {}",
            response.status()
        )));
    }
    let mut reader = response
        .into_body()
        .into_reader()
        .take(MAX_ARCHIVE_BYTES + 1);
    let mut file = std::fs::File::create(destination)?;
    let size = std::io::copy(&mut reader, &mut file)
        .map_err(|error| CliError::Message(format!("download failed: {error}")))?;
    if size > MAX_ARCHIVE_BYTES {
        return Err(CliError::Message("update archive is too large".into()));
    }
    file.sync_all()?;
    Ok(())
}

fn read_checksum(url: &str) -> Result<String> {
    let mut request = agent(60).get(url).header("User-Agent", &user_agent());
    if is_github_host(url) {
        if let Some(token) = github_token() {
            request = request.header("Authorization", &format!("Bearer {token}"));
        }
    }
    let mut response = request
        .call()
        .map_err(|error| CliError::Message(format!("checksum download failed: {error}")))?;
    if response.status().as_u16() != 200 {
        return Err(CliError::Message(format!(
            "checksum download failed: server error {}",
            response.status()
        )));
    }
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|error| CliError::Message(format!("checksum download failed: {error}")))?;
    let checksum = text.split_whitespace().next().unwrap_or("");
    if checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CliError::Message(
            "the release checksum must contain a 64-character SHA-256 digest".into(),
        ));
    }
    Ok(checksum.into())
}

fn binary_names() -> [String; 2] {
    ["docfoo", "docfoo-agent"].map(|name| {
        if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.into()
        }
    })
}

fn extract(archive: &Path, destination: &Path) -> Result<()> {
    std::fs::create_dir_all(destination)?;
    let mut seen = std::collections::HashSet::new();
    let mut quota = crate::util::QuotaState::default();
    let names = binary_names();
    let mut write_binary =
        |path: &Path, regular: bool, declared: u64, reader: &mut dyn Read| -> Result<()> {
            let Some(name) = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| names.iter().any(|wanted| wanted == name))
            else {
                return Ok(());
            };
            if !regular || !seen.insert(name.to_string()) {
                return Err(CliError::Message(
                    "update archive contains a duplicate or non-regular binary".into(),
                ));
            }
            let mut file = std::fs::File::create(destination.join(name))?;
            let size = std::io::copy(&mut reader.take(declared.saturating_add(1)), &mut file)?;
            if size != declared {
                return Err(CliError::Message(
                    "update member length does not match its declared size".into(),
                ));
            }
            if size == 0 || size > MAX_BINARY_BYTES {
                return Err(CliError::Message(
                    "update binary is empty or too large".into(),
                ));
            }
            file.sync_all()?;
            Ok(())
        };
    if archive.extension().and_then(|ext| ext.to_str()) == Some("zip") {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)
            .map_err(|e| CliError::Message(format!("could not open the update archive: {e}")))?;
        if zip.len() > 4096 {
            return Err(CliError::Message(
                "update archive has too many entries".into(),
            ));
        }
        for index in 0..zip.len() {
            let mut entry = zip
                .by_index(index)
                .map_err(|e| CliError::Message(e.to_string()))?;
            EXTRACT_QUOTA
                .check(&mut quota, entry.size(), entry.compressed_size())
                .map_err(|_| {
                    CliError::Message("update archive exceeds extraction safety limits".into())
                })?;
            let path = PathBuf::from(entry.name().replace('\\', "/"));
            let regular = !entry.is_dir()
                && entry
                    .unix_mode()
                    .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000));
            let declared = entry.size();
            write_binary(&path, regular, declared, &mut entry)?;
        }
    } else {
        let decoder = flate2::read::GzDecoder::new(std::fs::File::open(archive)?);
        let mut tar = tar::Archive::new(decoder);
        for (index, entry) in tar.entries()?.enumerate() {
            if index >= 4096 {
                return Err(CliError::Message(
                    "update archive has too many entries".into(),
                ));
            }
            let mut entry = entry?;
            let size = entry.header().size()?;
            EXTRACT_QUOTA.check(&mut quota, size, size).map_err(|_| {
                CliError::Message("update archive exceeds extraction safety limits".into())
            })?;
            let path = entry.path()?.into_owned();
            let regular = entry.header().entry_type().is_file();
            write_binary(&path, regular, size, &mut entry)?;
        }
    }
    if names.iter().any(|name| !seen.contains(name)) {
        return Err(CliError::Message("the update archive must contain both docfoo and the matching docfoo-agent; nothing was installed".into()));
    }
    Ok(())
}

fn install_pair(extracted: &Path, install_dir: &Path) -> Result<()> {
    let mut prepared = Vec::new();
    for name in binary_names() {
        let source = extracted.join(&name);
        if !source.is_file() {
            return Err(CliError::Message(
                "the update archive must contain both matching binaries; nothing was installed"
                    .into(),
            ));
        }
        let target = install_dir.join(if cfg!(windows) {
            format!("{name}.new")
        } else {
            name
        });
        crate::util::ensure_no_symlinks(install_dir, &target)?;
        let backup = if target.exists() {
            let mut backup = tempfile::NamedTempFile::new_in(install_dir)?;
            std::io::copy(&mut std::fs::File::open(&target)?, &mut backup)?;
            backup
                .as_file()
                .set_permissions(std::fs::metadata(&target)?.permissions())?;
            backup.as_file().sync_all()?;
            Some(backup)
        } else {
            None
        };
        let mut pending = tempfile::NamedTempFile::new_in(install_dir)?;
        std::io::copy(&mut std::fs::File::open(source)?, &mut pending)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            pending
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o755))?;
        }
        pending.as_file().sync_all()?;
        prepared.push((target, pending, backup));
    }
    let mut installed: Vec<(PathBuf, Option<tempfile::NamedTempFile>)> = Vec::new();
    for (target, pending, backup) in prepared {
        if let Err(error) = pending.persist(&target) {
            let mut failures = Vec::new();
            for (target, backup) in installed.into_iter().rev() {
                if let Some(backup) = backup {
                    if let Err(error) = backup.persist(&target) {
                        let path = error.file.path().display().to_string();
                        let _ = error.file.keep();
                        failures.push(format!("previous binary retained at {path}"));
                    }
                } else if let Err(error) = std::fs::remove_file(&target) {
                    failures.push(error.to_string());
                }
            }
            return Err(CliError::Message(format!(
                "could not install the binary pair: {}; rollback details: {}",
                error.error,
                if failures.is_empty() {
                    "previous files restored".into()
                } else {
                    failures.join("; ")
                }
            )));
        }
        installed.push((target, backup));
    }
    Ok(())
}

pub fn self_update(release: &ReleaseInfo) -> Result<PathBuf> {
    let checksum_url = release.checksum_url.as_deref().ok_or_else(|| {
        CliError::Message("the release is missing its .sha256 file. Update cancelled".into())
    })?;
    if semver::Version::parse(&release.version).is_err()
        || !crate::util::is_safe_rel(&release.asset_name)
        || release.asset_name.contains(['/', '\\'])
        || !release.asset_name.ends_with(archive_suffix())
    {
        return Err(CliError::Message(
            "invalid release metadata; refusing to self-update".into(),
        ));
    }
    let exe = std::env::current_exe()?;
    let install_dir = exe
        .parent()
        .ok_or_else(|| CliError::Message("could not locate the install directory".into()))?
        .to_path_buf();
    let _lock = crate::util::ExclusiveLock::acquire(
        &install_dir.join(".docfoo-update.lock"),
        "binary update",
    )?;
    let temp = tempfile::tempdir_in(&install_dir)?;
    let archive = temp.path().join(&release.asset_name);
    crate::terminal::progress(format!("downloading {}…", release.asset_name));
    let expected = read_checksum(checksum_url)?;
    download(&release.asset_url, &archive)?;
    let actual = sha256_file(&archive)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(CliError::Message(format!(
            "checksum mismatch: expected {expected}, got {actual}"
        )));
    }
    let extracted = temp.path().join("extracted");
    extract(&archive, &extracted)?;
    install_pair(&extracted, &install_dir)?;
    Ok(install_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release_body(tag: &str, asset_name: &str) -> Value {
        json!({"tag_name":tag, "assets":[{"name":asset_name,"browser_download_url":"https://example.com/a"},{"name":format!("{asset_name}.sha256"),"browser_download_url":"https://example.com/a.sha256"}]})
    }

    #[test]
    fn exact_current_and_legacy_assets_use_their_own_checksum() {
        for prefix in ["docfoo-cli", "docfoo"] {
            let name = format!("{prefix}-0.2.0-{}{}", platform_tag(), archive_suffix());
            let release = parse_release(&release_body("v0.2.0", &name)).unwrap();
            assert_eq!(release.asset_name, name);
            assert_eq!(release.version, "0.2.0");
            assert_eq!(
                release.checksum_url.as_deref(),
                Some("https://example.com/a.sha256")
            );
        }
    }

    #[test]
    fn unrelated_checksums_and_unsafe_versions_are_never_archives() {
        assert!(parse_release(&release_body("v0.2.0", "docfoo-cli-0.2.0-solaris.tgz")).is_none());
        let name = format!(
            "docfoo-cli-0.2.0-{}{}.sha256",
            platform_tag(),
            archive_suffix()
        );
        assert!(parse_release(&release_body("v0.2.0", &name)).is_none());
        assert!(parse_release(&release_body("v../../outside", &name)).is_none());
    }

    #[test]
    fn tokens_are_restricted_to_exact_github_hosts() {
        for url in [
            "https://api.github.com/repos/a/b/releases/latest",
            "https://github.com/a/b/releases/download/v1/x.tar.gz",
        ] {
            assert!(is_github_host(url));
        }
        for url in [
            "http://api.github.com/a",
            "https://github.com.evil.test/a",
            "https://github.com@evil.test/a",
            "https://example.com/a",
        ] {
            assert!(!is_github_host(url));
        }
    }

    #[test]
    fn version_comparison_uses_semver() {
        let mut release = ReleaseInfo {
            tag: "v0.2.0".into(),
            version: "0.2.0".into(),
            asset_name: "a".into(),
            asset_url: "u".into(),
            checksum_url: None,
        };
        assert!(release.is_newer_than("0.1.0"));
        assert!(!release.is_newer_than("0.2.0"));
        assert!(!release.is_newer_than("0.3.0"));
        release.version = "invalid".into();
        assert!(!release.is_newer_than("0.1.0"));
    }

    #[test]
    fn archives_require_a_full_regular_binary_pair() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("release.zip");
        let names = binary_names();
        for symlink in [false, true] {
            let mut writer = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            if symlink {
                writer.add_symlink(&names[0], "outside", options).unwrap();
            } else {
                writer.start_file(&names[0], options).unwrap();
                writer.write_all(b"new").unwrap();
            }
            writer.start_file(&names[1], options).unwrap();
            writer.write_all(b"new agent").unwrap();
            writer.finish().unwrap();
            let destination = temp.path().join(if symlink { "bad" } else { "good" });
            let result = extract(&path, &destination);
            if symlink {
                assert!(result.is_err());
            } else {
                assert!(result.is_ok());
            }
        }
    }

    #[test]
    fn a_missing_pair_never_changes_either_destination() {
        let temp = tempfile::tempdir().unwrap();
        let extracted = temp.path().join("extracted");
        let installed = temp.path().join("installed");
        std::fs::create_dir_all(&extracted).unwrap();
        std::fs::create_dir_all(&installed).unwrap();
        let names = binary_names();
        std::fs::write(extracted.join(&names[0]), b"new").unwrap();
        for name in &names {
            std::fs::write(installed.join(name), b"original").unwrap();
        }
        assert!(install_pair(&extracted, &installed).is_err());
        for name in &names {
            assert_eq!(std::fs::read(installed.join(name)).unwrap(), b"original");
        }
    }

    #[test]
    fn the_full_pair_is_installed_or_staged_together() {
        let temp = tempfile::tempdir().unwrap();
        let extracted = temp.path().join("extracted");
        let installed = temp.path().join("installed");
        std::fs::create_dir_all(&extracted).unwrap();
        std::fs::create_dir_all(&installed).unwrap();
        for name in binary_names() {
            std::fs::write(extracted.join(name), b"new").unwrap();
        }
        install_pair(&extracted, &installed).unwrap();
        for name in binary_names() {
            let target = if cfg!(windows) {
                format!("{name}.new")
            } else {
                name
            };
            assert_eq!(std::fs::read(installed.join(target)).unwrap(), b"new");
        }
    }
}
