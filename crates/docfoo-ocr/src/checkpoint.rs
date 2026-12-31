use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{OcrError, Result};

const IDENTITY_FILE: &str = ".scan_identity.json";
const LEASE_FILE: &str = ".scan_lease";
// Ephemeral compatibility marker used by resource/app directory guards.
const MARKER_FILE: &str = ".scan_lock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ScanIdentity {
    version: u32,
    source_sha256: String,
    pdf: bool,
    dpi: u32,
    max_side: u32,
    // Missing in older layout-aware checkpoints; keep those resumable.
    #[serde(default)]
    no_layout: bool,
}

impl ScanIdentity {
    pub fn read(input: &Path, dpi: u32, max_side: u32) -> Result<Self> {
        let mut file = File::open(input)
            .map_err(|e| OcrError::Input(format!("Could not read the file: {e}")))?;
        let mut hash = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let len = file
                .read(&mut buf)
                .map_err(|e| OcrError::Input(format!("Could not read the file: {e}")))?;
            if len == 0 {
                break;
            }
            hash.update(&buf[..len]);
        }
        let pdf = input
            .extension()
            .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("pdf"));
        Ok(Self {
            version: 1,
            source_sha256: format!("{:x}", hash.finalize()),
            pdf,
            dpi,
            max_side,
            no_layout: false,
        })
    }

    pub fn with_no_layout(mut self, no_layout: bool) -> Self {
        self.no_layout = no_layout;
        self
    }
}

pub(crate) struct ScanDirLock {
    pub dir: PathBuf,
    _lease: File,
}

impl Drop for ScanDirLock {
    fn drop(&mut self) {
        // Remove the UI marker while still holding the stable advisory lease.
        let _ = std::fs::remove_file(self.dir.join(MARKER_FILE));
    }
}

fn has_scan_data(dir: &Path) -> bool {
    std::fs::read_dir(dir).map_or(true, |entries| {
        entries.flatten().any(|entry| {
            !matches!(
                entry.file_name().to_str(),
                Some(LEASE_FILE | MARKER_FILE | ".scan_identity.tmp")
            )
        })
    })
}

pub(crate) fn reserve_scan_dir(
    root: &Path,
    stem: &str,
    identity: &ScanIdentity,
) -> Result<ScanDirLock> {
    std::fs::create_dir_all(root)
        .map_err(|e| OcrError::Output(format!("could not create {root:?}: {e}")))?;
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(root)
        .map_err(|e| OcrError::Output(format!("could not inspect {root:?}: {e}")))?
        .flatten()
    {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let ordinal = if name == stem {
            Some(1)
        } else {
            name.strip_prefix(&format!("{stem}-"))
                .and_then(|suffix| suffix.parse::<usize>().ok())
                .filter(|n| *n >= 2)
        };
        if let Some(ordinal) = ordinal {
            candidates.push((ordinal, entry.path()));
        }
    }
    candidates.sort_by_key(|(ordinal, _)| *ordinal);
    for (_, dir) in candidates {
        let stored = std::fs::read(dir.join(IDENTITY_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ScanIdentity>(&bytes).ok());
        if stored.as_ref() != Some(identity) {
            continue;
        }
        if let Some(lock) = try_reserve(dir, identity)? {
            return Ok(lock);
        }
    }
    for ordinal in 1.. {
        let dir = root.join(if ordinal == 1 {
            stem.to_string()
        } else {
            format!("{stem}-{ordinal}")
        });
        match std::fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // A crash before identity creation may leave only lease files.
                if has_scan_data(&dir)
                    || (dir.join(MARKER_FILE).exists() && !dir.join(LEASE_FILE).exists())
                {
                    continue;
                }
            }
            Err(e) => return Err(OcrError::Output(format!("could not create {dir:?}: {e}"))),
        }
        if let Some(lock) = try_reserve(dir, identity)? {
            return Ok(lock);
        }
    }
    unreachable!("unbounded directory ordinals")
}

fn try_reserve(dir: PathBuf, identity: &ScanIdentity) -> Result<Option<ScanDirLock>> {
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LEASE_FILE))
        .map_err(|e| OcrError::Output(format!("could not reserve {dir:?}: {e}")))?;
    match lease.try_lock_exclusive() {
        Ok(()) => {}
        Err(e)
            if e.kind() == std::io::ErrorKind::WouldBlock
                || e.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
        {
            return Ok(None)
        }
        Err(e) => return Err(OcrError::Output(format!("could not lock {dir:?}: {e}"))),
    }
    let identity_path = dir.join(IDENTITY_FILE);
    if identity_path.exists() {
        let stored = std::fs::read(&identity_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ScanIdentity>(&bytes).ok());
        if stored.as_ref() != Some(identity) {
            return Ok(None);
        }
    } else {
        if has_scan_data(&dir) {
            return Ok(None);
        }
        let bytes = serde_json::to_vec(identity).map_err(|e| OcrError::Output(e.to_string()))?;
        let temp = dir.join(".scan_identity.tmp");
        let mut file = File::create(&temp).map_err(|e| OcrError::Output(e.to_string()))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| OcrError::Output(e.to_string()))?;
        drop(file);
        std::fs::rename(temp, identity_path).map_err(|e| OcrError::Output(e.to_string()))?;
    }
    let lock = ScanDirLock { dir, _lease: lease };
    std::fs::write(lock.dir.join(MARKER_FILE), std::process::id().to_string())
        .map_err(|e| OcrError::Output(format!("could not mark scan ownership: {e}")))?;
    Ok(Some(lock))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_sources_and_resumes_suffixed_scan_after_stale_marker() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("test.png");
        let root = temp.path().join("resources");
        std::fs::write(&source, b"source a").unwrap();
        let a = ScanIdentity::read(&source, 300, 2048).unwrap();
        let first = reserve_scan_dir(&root, "test", &a).unwrap();
        let busy = reserve_scan_dir(&root, "test", &a).unwrap();
        assert_ne!(first.dir, busy.dir);
        let second_dir = busy.dir.clone();
        drop(busy);
        std::fs::write(second_dir.join(MARKER_FILE), "stale").unwrap();
        let resumed = reserve_scan_dir(&root, "test", &a).unwrap();
        assert_eq!(resumed.dir, second_dir);
        drop(resumed);
        drop(first);
        std::fs::write(&source, b"source b").unwrap();
        let b = ScanIdentity::read(&source, 300, 2048).unwrap();
        let other = reserve_scan_dir(&root, "test", &b).unwrap();
        assert_eq!(other.dir.file_name().unwrap(), "test-3");
        assert_ne!(a, b);
        assert_ne!(b, ScanIdentity::read(&source, 300, 1024).unwrap());
    }

    #[test]
    fn layout_mode_isolates_checkpoints_and_missing_mode_preserves_legacy_identity() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("test.png");
        let root = temp.path().join("resources");
        std::fs::write(&source, b"source").unwrap();
        let layout = ScanIdentity::read(&source, 300, 2048).unwrap();
        let mut legacy = serde_json::to_value(&layout).unwrap();
        legacy.as_object_mut().unwrap().remove("no_layout");
        assert_eq!(
            serde_json::from_value::<ScanIdentity>(legacy).unwrap(),
            layout
        );
        let full_page = layout.clone().with_no_layout(true);
        let first = reserve_scan_dir(&root, "test", &layout).unwrap();
        let original = first.dir.clone();
        drop(first);
        let second = reserve_scan_dir(&root, "test", &full_page).unwrap();
        let whole_page_dir = second.dir.clone();
        assert_ne!(original, whole_page_dir);
        drop(second);
        assert_eq!(
            reserve_scan_dir(&root, "test", &layout).unwrap().dir,
            original
        );
        assert_eq!(
            reserve_scan_dir(&root, "test", &full_page).unwrap().dir,
            whole_page_dir
        );
    }

    #[test]
    fn process_termination_releases_lease_and_resumes_the_same_directory() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("test.png");
        let root = temp.path().join("resources");
        std::fs::write(&source, b"source").unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "checkpoint::tests::hold_lease_child",
                "--ignored",
                "--nocapture",
            ])
            .env("DOCFOO_TEST_LEASE_ROOT", temp.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ready = temp.path().join("ready");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !ready.exists() && std::time::Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !ready.exists() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("lease child did not become ready");
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(root.join("test").join(MARKER_FILE).is_file());
        let identity = ScanIdentity::read(&source, 300, 2048).unwrap();
        let resumed = reserve_scan_dir(&root, "test", &identity).unwrap();
        assert_eq!(resumed.dir, root.join("test"));
        assert!(!root.join("test-2").exists());
    }

    #[test]
    #[ignore = "helper process for the process-termination test"]
    fn hold_lease_child() {
        let root =
            PathBuf::from(std::env::var_os("DOCFOO_TEST_LEASE_ROOT").expect("test child root"));
        let identity = ScanIdentity::read(&root.join("test.png"), 300, 2048).unwrap();
        let _lock = reserve_scan_dir(&root.join("resources"), "test", &identity).unwrap();
        std::fs::write(root.join("ready"), b"ready").unwrap();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }

    #[test]
    fn never_reuses_unverified_legacy_output() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("test.png");
        let root = temp.path().join("resources");
        let legacy = root.join("test");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("ocr_cache.jsonl"), b"legacy").unwrap();
        std::fs::write(&source, b"source").unwrap();
        let identity = ScanIdentity::read(&source, 300, 2048).unwrap();
        let lock = reserve_scan_dir(&root, "test", &identity).unwrap();
        assert_eq!(lock.dir.file_name().unwrap(), "test-2");
        assert_eq!(
            std::fs::read(legacy.join("ocr_cache.jsonl")).unwrap(),
            b"legacy"
        );
    }
}
