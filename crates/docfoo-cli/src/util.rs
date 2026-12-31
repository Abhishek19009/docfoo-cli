use std::io::{Read, Write};
use std::path::{Component, Path};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::Digest;

use crate::error::{CliError, Result};

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)
        .map_err(|error| CliError::Io(error.error))?;
    Ok(())
}

pub fn ensure_no_symlinks(root: &Path, path: &Path) -> Result<()> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| CliError::Usage("path is outside the workspace".into()))?;
    let mut current = root.to_path_buf();
    for component in std::iter::once(None).chain(rel.components().map(Some)) {
        if let Some(component) = component {
            if !matches!(component, Component::Normal(_)) {
                return Err(CliError::Usage(
                    "path must stay inside the workspace".into(),
                ));
            }
            current.push(component);
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(CliError::Usage(format!(
                    "symbolic links are not supported in workspace data paths: {}",
                    current.display()
                )))
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub fn workspace_lock(root: &Path, operation: &str) -> Result<ExclusiveLock> {
    let path = root.join(".docfoo-write.lock");
    ensure_no_symlinks(root, &path)?;
    ExclusiveLock::acquire(&path, operation)
}

pub fn workspace_activity(root: &Path, operation: &str) -> Result<SharedWorkspaceLock> {
    let path = root.join(".docfoo-write.lock");
    ensure_no_symlinks(root, &path)?;
    let file = open_lock_file(&path)?;
    fs2::FileExt::try_lock_shared(&file).map_err(|error| {
        CliError::Message(format!(
            "could not lock {operation}; an exclusive workspace operation may be running: {error}"
        ))
    })?;
    Ok(SharedWorkspaceLock(file))
}

pub struct SharedWorkspaceLock(std::fs::File);

impl Drop for SharedWorkspaceLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

fn open_lock_file(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}

pub struct ExclusiveLock(std::fs::File);

impl ExclusiveLock {
    pub fn acquire(path: &Path, operation: &str) -> Result<Self> {
        let file = open_lock_file(path)?;
        fs2::FileExt::try_lock_exclusive(&file).map_err(|error| {
            CliError::Message(format!(
                "could not lock {operation}; another process may be using it: {error}"
            ))
        })?;
        Ok(Self(file))
    }
}

impl Drop for ExclusiveLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// Pretty-print `value` (with a trailing newline) and write it atomically.
pub fn atomic_write_json(path: &Path, value: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

/// Unix milliseconds, or 0 before the epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Non-fatal failure report (the CLI has no UI to surface these).
pub fn report(context: &str, error: impl std::fmt::Display) {
    crate::terminal::warning(format!("{context}: {error}"));
}

/// Lowercase hex SHA-256 of a file's contents.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub fn is_safe_rel(rel: &str) -> bool {
    if rel.is_empty() || rel.len() > 1024 || rel.chars().any(char::is_control) || rel.contains(':')
    {
        return false;
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return false;
    }
    if rel
        .split(['/', '\\'])
        .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return false;
    }
    let path = Path::new(rel);
    !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// Sanitize a file/folder name for a collection install.
pub fn sanitize_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let sanitized = sanitized.trim().to_string();
    if sanitized.is_empty() {
        "shared".to_string()
    } else {
        sanitized
    }
}

pub fn copy_archive_entry(
    reader: &mut impl Read,
    writer: &mut impl Write,
    declared: u64,
) -> std::io::Result<u64> {
    let copied = std::io::copy(&mut reader.take(declared.saturating_add(1)), writer)?;
    if copied != declared {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "archive entry length does not match its declared size",
        ));
    }
    Ok(copied)
}

/// Limits and running counters for archive extraction.
pub struct Quota {
    pub max_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    pub max_ratio: u64,
    pub ratio_min_bytes: u64,
}

#[derive(Default)]
pub struct QuotaState {
    pub entries: usize,
    pub bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum QuotaError {
    TooManyEntries,
    EntryTooLarge,
    TotalTooLarge,
    CompressionRatio,
}

impl Quota {
    pub fn check(
        &self,
        state: &mut QuotaState,
        declared: u64,
        compressed: u64,
    ) -> std::result::Result<(), QuotaError> {
        state.entries += 1;
        if state.entries > self.max_entries {
            return Err(QuotaError::TooManyEntries);
        }
        if declared > self.max_entry_bytes {
            return Err(QuotaError::EntryTooLarge);
        }
        if declared >= self.ratio_min_bytes
            && compressed > 0
            && declared / compressed > self.max_ratio
        {
            return Err(QuotaError::CompressionRatio);
        }
        state.bytes = state.bytes.saturating_add(declared);
        if state.bytes > self.max_total_bytes {
            return Err(QuotaError::TotalTooLarge);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_without_leaving_temporary_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        atomic_write(&path, b"old").unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn independent_workspace_activity_coexists_but_excludes_destructive_operations() {
        let temp = tempfile::tempdir().unwrap();
        let first = workspace_activity(temp.path(), "first scan").unwrap();
        let second = workspace_activity(temp.path(), "second index").unwrap();
        assert!(workspace_lock(temp.path(), "restore").is_err());
        drop(first);
        assert!(workspace_lock(temp.path(), "backup").is_err());
        drop(second);
        let exclusive = workspace_lock(temp.path(), "restore").unwrap();
        assert!(workspace_activity(temp.path(), "scan").is_err());
        drop(exclusive);
        assert!(workspace_activity(temp.path(), "scan").is_ok());
    }

    #[test]
    fn locks_exclude_a_second_writer_and_release_on_drop() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("operation.lock");
        let lock = ExclusiveLock::acquire(&path, "test").unwrap();
        assert!(ExclusiveLock::acquire(&path, "test").is_err());
        drop(lock);
        assert!(ExclusiveLock::acquire(&path, "test").is_ok());
    }

    #[test]
    fn safe_rel_rejects_escapes() {
        assert!(is_safe_rel("Book/content.md"));
        assert!(is_safe_rel("a/b/c.png"));
        assert!(!is_safe_rel(""));
        assert!(!is_safe_rel("../etc"));
        assert!(!is_safe_rel("a/../b"));
        assert!(!is_safe_rel("/abs"));
        assert!(!is_safe_rel("C:\\evil"));
        assert!(!is_safe_rel("a//b"));
    }

    #[test]
    fn archive_copy_detects_short_and_inflated_payloads_without_unbounded_reads() {
        let mut out = Vec::new();
        assert_eq!(
            copy_archive_entry(&mut &b"abc"[..], &mut out, 3).unwrap(),
            3
        );
        assert_eq!(out, b"abc");
        for (bytes, declared) in [(&b"abc"[..], 4), (&b"abcdef"[..], 1)] {
            let mut out = Vec::new();
            let mut reader = bytes;
            let error = copy_archive_entry(&mut reader, &mut out, declared).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
            assert!(out.len() as u64 <= declared + 1);
        }
    }

    #[test]
    fn quota_rejects_oversized_entries() {
        let quota = Quota {
            max_entries: 3,
            max_entry_bytes: 10,
            max_total_bytes: 15,
            max_ratio: 1000,
            ratio_min_bytes: 8,
        };
        let mut state = QuotaState::default();
        assert!(quota.check(&mut state, 5, 5).is_ok());
        assert_eq!(
            quota.check(&mut state, 11, 5),
            Err(QuotaError::EntryTooLarge)
        );
        assert_eq!(quota.check(&mut state, 5, 5), Ok(()));
        assert_eq!(
            quota.check(&mut state, 5, 5),
            Err(QuotaError::TooManyEntries)
        );
    }
}
