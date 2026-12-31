use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use docfoo_kg::store::{KgStore, OpenMode};
use serde_json::Value;

use crate::kg::paths;
use crate::util::{sanitize_component, Quota, QuotaError, QuotaState};

const COLLECTION_QUOTA: Quota = Quota {
    max_entries: 4_096,
    max_entry_bytes: 512 * 1024 * 1024,
    max_total_bytes: 2 * 1024 * 1024 * 1024,
    max_ratio: 1_000,
    ratio_min_bytes: 8 * 1024 * 1024,
};
const MANIFEST_MAX_BYTES: u64 = 1024 * 1024;

fn quota_error(kind: QuotaError) -> String {
    let reason = match kind {
        QuotaError::TooManyEntries => "too many files",
        QuotaError::EntryTooLarge => "a file that is too large",
        QuotaError::TotalTooLarge => "too much expanded data",
        QuotaError::CompressionRatio => "a suspicious compression ratio",
    };
    format!("This collection contains {reason} and was not installed.")
}

fn collection_error() -> String {
    "Not a valid DocFoo collection zip.".into()
}

fn read_manifest(archive: &mut zip::ZipArchive<File>) -> Result<Value, String> {
    let entry = archive
        .by_name("manifest.json")
        .map_err(|_| collection_error())?;
    if entry.size() > MANIFEST_MAX_BYTES {
        return Err("The collection manifest is too large.".into());
    }
    let mut text = String::new();
    entry
        .take(MANIFEST_MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| collection_error())?;
    if text.len() as u64 > MANIFEST_MAX_BYTES {
        return Err("The collection manifest is too large.".into());
    }
    let manifest: Value = serde_json::from_str(&text).map_err(|_| collection_error())?;
    if manifest["app"] != "docfoo" {
        return Err(collection_error());
    }
    Ok(manifest)
}

fn validate_entries(archive: &mut zip::ZipArchive<File>, kind: &str) -> Result<(), String> {
    let mut quota = QuotaState::default();
    let mut seen = HashSet::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|_| collection_error())?;
        COLLECTION_QUOTA
            .check(&mut quota, entry.size(), entry.compressed_size())
            .map_err(quota_error)?;
        let name = entry.name();
        if !seen.insert(name.to_lowercase()) {
            return Err("Duplicate file in collection zip.".into());
        }
        let is_regular = entry
            .unix_mode()
            .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000));
        if entry.is_dir() || !is_regular || !crate::util::is_safe_rel(name) || name.contains('\\') {
            return Err("Unexpected or unsafe file in collection zip.".into());
        }
        if name == "manifest.json" {
            continue;
        }
        let allowed = match kind {
            "resource" => {
                name == "content.md"
                    || name
                        .strip_prefix("assets/")
                        .is_some_and(|asset| !asset.is_empty() && !asset.contains('/'))
            }
            "kg" => name == "graph.sqlite",
            _ => false,
        };
        if kind == "kg" && name == "graph.json" {
            return Err("This collection uses an older graph format. Ask the author to rebuild it with the current version of DocFoo.".into());
        }
        if !allowed {
            return Err("Unexpected file in collection zip.".into());
        }
    }
    let required = if kind == "resource" {
        "content.md"
    } else {
        "graph.sqlite"
    };
    if !seen.contains(required) {
        return Err(format!("Collection is missing {required}."));
    }
    Ok(())
}

pub fn extract(
    zip_path: &Path,
    workspace: &Path,
    expect_kind: &str,
    force: bool,
    name_override: Option<&str>,
) -> Result<String, String> {
    let file = File::open(zip_path).map_err(|e| format!("could not open collection zip: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| collection_error())?;
    let manifest = read_manifest(&mut archive)?;
    if manifest["kind"].as_str() != Some(expect_kind) || !matches!(expect_kind, "resource" | "kg") {
        return Err(collection_error());
    }
    if expect_kind == "kg" && name_override.is_some() {
        return Err("--name only applies to resource collections".into());
    }
    validate_entries(&mut archive, expect_kind)?;
    let _lock = crate::util::workspace_lock(workspace, "collection installation")
        .map_err(|e| e.to_string())?;

    match expect_kind {
        "resource" => {
            let requested =
                name_override.unwrap_or_else(|| manifest["name"].as_str().unwrap_or("shared"));
            if requested.trim().is_empty() {
                return Err("A resource collection name cannot be empty.".into());
            }
            let sanitized = sanitize_component(requested);
            let name = if matches!(sanitized.as_str(), "." | "..") {
                "shared".to_string()
            } else {
                sanitized
            };
            let resources = workspace.join("resources");
            crate::util::ensure_no_symlinks(workspace, &resources).map_err(|e| e.to_string())?;
            fs::create_dir_all(&resources).map_err(|e| e.to_string())?;
            let mut installed = name.clone();
            if !force {
                let mut n = 2;
                while resources.join(&installed).exists() {
                    installed = format!("{name} ({n})");
                    n += 1;
                }
            }
            let target = resources.join(&installed);
            crate::util::ensure_no_symlinks(&resources, &target).map_err(|e| e.to_string())?;
            let holder = tempfile::tempdir_in(&resources).map_err(|e| e.to_string())?;
            let staged = holder.path().join("incoming");
            fs::create_dir(&staged).map_err(|e| e.to_string())?;
            for index in 0..archive.len() {
                let mut entry = archive.by_index(index).map_err(|_| collection_error())?;
                if entry.name() == "manifest.json" {
                    continue;
                }
                let output = staged.join(entry.name());
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut out =
                    File::create(&output).map_err(|e| format!("could not stage resource: {e}"))?;
                let declared = entry.size();
                crate::util::copy_archive_entry(&mut entry, &mut out, declared)
                    .map_err(|e| format!("could not read the collection: {e}"))?;
                out.sync_all().map_err(|e| e.to_string())?;
            }
            commit(holder, &staged, &target)?;
            Ok(installed)
        }
        "kg" => {
            let scope = paths::normalize_scope(manifest["rel"].as_str().unwrap_or(""))
                .map_err(|e| e.to_string())?;
            let graphs = workspace.join("graphs");
            let target = if scope.is_empty() {
                graphs.join("top-level.sqlite")
            } else {
                graphs.join(&scope).join("graph.sqlite")
            };
            crate::util::ensure_no_symlinks(workspace, &target).map_err(|e| e.to_string())?;
            if target.exists() && !force {
                return Err(
                    "A graph is already installed for this scope; use --force to replace it."
                        .into(),
                );
            }
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut sidecar = target.as_os_str().to_os_string();
                sidecar.push(suffix);
                if Path::new(&sidecar).exists() {
                    return Err("The existing graph has SQLite sidecars. Close graph writers and checkpoint the database before replacing it; nothing was changed.".into());
                }
            }
            let parent = target.parent().ok_or_else(collection_error)?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let holder = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
            let staged = holder.path().join("incoming.sqlite");
            {
                let mut entry = archive
                    .by_name("graph.sqlite")
                    .map_err(|_| collection_error())?;
                let mut out = File::create(&staged).map_err(|e| e.to_string())?;
                let declared = entry.size();
                crate::util::copy_archive_entry(&mut entry, &mut out, declared)
                    .map_err(|e| format!("could not read the graph collection: {e}"))?;
                out.sync_all().map_err(|e| e.to_string())?;
            }
            {
                let store = KgStore::open(&staged, OpenMode::ReadOnly)
                    .map_err(|e| format!("collection graph is invalid or incompatible: {e}"))?;
                store
                    .counts()
                    .map_err(|e| format!("collection graph is invalid: {e}"))?;
                let check: String = store
                    .connection()
                    .query_row("PRAGMA quick_check", [], |row| row.get(0))
                    .map_err(|e| e.to_string())?;
                if check != "ok" {
                    return Err(format!("collection graph failed validation: {check}"));
                }
            }
            commit(holder, &staged, &target)?;
            Ok(if scope.is_empty() {
                "top-level".into()
            } else {
                scope
            })
        }
        _ => Err(collection_error()),
    }
}

fn commit(holder: tempfile::TempDir, staged: &Path, target: &Path) -> Result<(), String> {
    let previous = holder.path().join("previous");
    let replacing = target.exists();
    if replacing {
        fs::rename(target, &previous)
            .map_err(|e| format!("could not prepare replacement; nothing was changed: {e}"))?;
    }
    if let Err(error) = fs::rename(staged, target) {
        if replacing {
            if let Err(rollback) = fs::rename(&previous, target) {
                let recovery = holder.keep();
                return Err(format!("installation failed: {error}; rollback failed: {rollback}; previous data is retained at {}", recovery.display()));
            }
        }
        return Err(format!(
            "installation failed; previous data was preserved: {error}"
        ));
    }
    if let Err(error) = holder.close() {
        crate::terminal::warning(format!(
            "collection installed, but temporary cleanup failed: {error}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    fn resource_zip(path: &Path) {
        write_zip(
            path,
            &[
                (
                    "manifest.json",
                    br#"{"app":"docfoo","kind":"resource","name":"Shared"}"#,
                ),
                ("content.md", b"hello"),
                ("assets/figure_1.png", b"png"),
            ],
        );
    }

    #[test]
    fn resources_install_suffix_replace_and_rename() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("item.zip");
        resource_zip(&zip);
        let workspace = temp.path().join("ws");
        assert_eq!(
            extract(&zip, &workspace, "resource", false, None).unwrap(),
            "Shared"
        );
        assert!(workspace
            .join("resources/Shared/assets/figure_1.png")
            .is_file());
        assert_eq!(
            extract(&zip, &workspace, "resource", false, None).unwrap(),
            "Shared (2)"
        );
        assert_eq!(
            extract(&zip, &workspace, "resource", true, None).unwrap(),
            "Shared"
        );
        assert_eq!(
            extract(&zip, &workspace, "resource", false, Some("Renamed")).unwrap(),
            "Renamed"
        );
    }

    fn graph_bytes(temp: &Path) -> Vec<u8> {
        let path = temp.join("fixture.sqlite");
        KgStore::write_full(&docfoo_kg::graph::KnowledgeGraph::default(), &path).unwrap();
        fs::read(path).unwrap()
    }

    #[test]
    fn graphs_validate_and_require_force_for_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("item.zip");
        let bytes = graph_bytes(temp.path());
        write_zip(
            &zip,
            &[
                (
                    "manifest.json",
                    br#"{"app":"docfoo","kind":"kg","rel":"papers/ml"}"#,
                ),
                ("graph.sqlite", &bytes),
            ],
        );
        let workspace = temp.path().join("ws");
        assert_eq!(
            extract(&zip, &workspace, "kg", false, None).unwrap(),
            "papers/ml"
        );
        assert!(extract(&zip, &workspace, "kg", false, None)
            .unwrap_err()
            .contains("--force"));
        assert!(extract(&zip, &workspace, "kg", true, None).is_ok());
        fs::write(
            workspace.join("graphs/papers/ml/graph.sqlite-wal"),
            b"unfinished",
        )
        .unwrap();
        assert!(extract(&zip, &workspace, "kg", true, None)
            .unwrap_err()
            .contains("sidecars"));
    }

    #[test]
    fn invalid_graphs_and_scopes_never_destroy_existing_data() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("item.zip");
        let workspace = temp.path().join("ws");
        fs::create_dir_all(workspace.join("graphs")).unwrap();
        let target = workspace.join("graphs/top-level.sqlite");
        fs::write(&target, b"original").unwrap();
        for scope in ["", "../outside"] {
            let manifest = format!(r#"{{"app":"docfoo","kind":"kg","rel":"{scope}"}}"#);
            write_zip(
                &zip,
                &[
                    ("manifest.json", manifest.as_bytes()),
                    ("graph.sqlite", b"bad database"),
                ],
            );
            assert!(extract(&zip, &workspace, "kg", true, None).is_err());
            assert_eq!(fs::read(&target).unwrap(), b"original");
        }
    }

    #[test]
    fn rejects_unsafe_and_missing_entries_before_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("item.zip");
        let workspace = temp.path().join("ws");
        fs::create_dir_all(workspace.join("resources/Shared")).unwrap();
        let target = workspace.join("resources/Shared/content.md");
        fs::write(&target, b"original").unwrap();
        for name in ["../evil.md", "assets/C:evil", "assets/nested/x.png"] {
            write_zip(
                &zip,
                &[
                    (
                        "manifest.json",
                        br#"{"app":"docfoo","kind":"resource","name":"Shared"}"#,
                    ),
                    (name, b"bad"),
                ],
            );
            assert!(extract(&zip, &workspace, "resource", true, None).is_err());
            assert_eq!(fs::read(&target).unwrap(), b"original");
        }
        write_zip(
            &zip,
            &[(
                "manifest.json",
                br#"{"app":"docfoo","kind":"resource","name":"Shared"}"#,
            )],
        );
        assert!(extract(&zip, &workspace, "resource", true, None)
            .unwrap_err()
            .contains("content.md"));
    }

    #[test]
    fn retired_json_graphs_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("item.zip");
        write_zip(
            &zip,
            &[
                ("manifest.json", br#"{"app":"docfoo","kind":"kg","rel":""}"#),
                ("graph.json", b"{}"),
            ],
        );
        assert!(extract(&zip, &temp.path().join("ws"), "kg", false, None)
            .unwrap_err()
            .contains("older graph format"));
    }

    #[test]
    fn lying_uncompressed_length_is_rejected_before_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("item.zip");
        resource_zip(&zip);
        let mut bytes = fs::read(&zip).unwrap();
        let central = bytes
            .windows(4)
            .enumerate()
            .filter(|(_, value)| *value == b"PK\x01\x02")
            .find_map(|(index, _)| {
                let length = u16::from_le_bytes([bytes[index + 28], bytes[index + 29]]) as usize;
                (bytes.get(index + 46..index + 46 + length) == Some(&b"content.md"[..]))
                    .then_some(index)
            })
            .unwrap();
        bytes[central + 24..central + 28].copy_from_slice(&1u32.to_le_bytes());
        fs::write(&zip, bytes).unwrap();
        let workspace = temp.path().join("ws");
        fs::create_dir_all(workspace.join("resources/Shared")).unwrap();
        let target = workspace.join("resources/Shared/content.md");
        fs::write(&target, b"original").unwrap();
        let error = extract(&zip, &workspace, "resource", true, None).unwrap_err();
        assert!(error.contains("declared size"), "{error}");
        assert_eq!(fs::read(target).unwrap(), b"original");
    }

    #[test]
    fn crc_failure_during_staging_preserves_forced_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("item.zip");
        // Stored content allows reliable corruption without touching ZIP headers.
        let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        writer.start_file("manifest.json", options).unwrap();
        writer
            .write_all(br#"{"app":"docfoo","kind":"resource","name":"Shared"}"#)
            .unwrap();
        writer.start_file("content.md", options).unwrap();
        writer.write_all(b"unique payload").unwrap();
        writer.finish().unwrap();
        let mut bytes = fs::read(&zip).unwrap();
        let index = bytes
            .windows(b"unique payload".len())
            .position(|s| s == b"unique payload")
            .unwrap();
        bytes[index] ^= 1;
        fs::write(&zip, bytes).unwrap();
        let workspace = temp.path().join("ws");
        fs::create_dir_all(workspace.join("resources/Shared")).unwrap();
        let target = workspace.join("resources/Shared/content.md");
        fs::write(&target, b"original").unwrap();
        assert!(extract(&zip, &workspace, "resource", true, None).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"original");
    }
}
