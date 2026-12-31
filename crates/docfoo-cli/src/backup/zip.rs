use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{BackupStats, BACKUP_FORMAT, BACKUP_VERSION};
use crate::util::{atomic_write_json, is_safe_rel, now_ms, report, Quota, QuotaError, QuotaState};

const RESTORE_QUOTA: Quota = Quota {
    max_entries: 500_000,
    max_entry_bytes: 4 * 1024 * 1024 * 1024,
    max_total_bytes: 16 * 1024 * 1024 * 1024,
    max_ratio: 1_000,
    ratio_min_bytes: 16 * 1024 * 1024,
};

fn restore_quota_error(kind: QuotaError) -> String {
    match kind {
        QuotaError::TooManyEntries => {
            "The backup contains too many files and was not restored.".to_string()
        }
        QuotaError::EntryTooLarge => {
            "The backup contains a file that is too large and was not restored.".to_string()
        }
        QuotaError::TotalTooLarge => {
            "The backup expands to more data than restore allows and was not restored.".to_string()
        }
        QuotaError::CompressionRatio => {
            "The backup looks like a zip bomb and was not restored.".to_string()
        }
    }
}

fn collect_files(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let read =
        fs::read_dir(dir).map_err(|error| format!("could not read {}: {error}", dir.display()))?;
    for entry in read {
        let entry = entry.map_err(|error| format!("could not read {}: {error}", dir.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("could not inspect {}: {error}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if (file_type.is_file() || file_type.is_dir()) && !is_safe_rel(&rel) {
            return Err(format!(
                "cannot back up an unsafe or non-portable path: {rel}"
            ));
        }
        if file_type.is_dir() {
            collect_files(&path, &rel, out)?;
        } else if file_type.is_file() {
            out.push((rel, path));
        }
    }
    Ok(())
}

pub fn create_backup_zip(
    workspace: &Path,
    agent_dir: &Path,
    out_path: &Path,
) -> std::result::Result<BackupStats, String> {
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create the backup folder: {e}"))?;
    }
    let parent = out_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let out_absolute = parent.canonicalize().map_err(|e| e.to_string())?.join(
        out_path
            .file_name()
            .ok_or("backup output must be a file path")?,
    );
    for source in [
        workspace.join("resources"),
        workspace.join("chats"),
        agent_dir.join("sessions"),
    ] {
        if source
            .canonicalize()
            .is_ok_and(|source| out_absolute.starts_with(source))
        {
            return Err("Keep the backup output outside resources/, chats/ and agent sessions/; a backup cannot include itself.".into());
        }
    }
    for source in [
        workspace.join("notes.json"),
        workspace.join("read-state.json"),
        agent_dir.join("current-chat.json"),
        agent_dir.join("chat-dirs.json"),
    ] {
        if source
            .canonicalize()
            .is_ok_and(|source| source == out_absolute)
        {
            return Err("The backup output cannot replace workspace data.".into());
        }
    }

    let resources_root = workspace.join("resources");
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    if resources_root.is_dir() {
        crate::util::ensure_no_symlinks(&resources_root, &resources_root)
            .map_err(|e| e.to_string())?;
        collect_files(&resources_root, "resources", &mut files)?;
    }
    let sessions_root = agent_dir.join("sessions");
    if sessions_root.is_dir() {
        crate::util::ensure_no_symlinks(&sessions_root, &sessions_root)
            .map_err(|e| e.to_string())?;
        collect_files(&sessions_root, "sessions", &mut files)?;
    }
    let chats_root = workspace.join("chats");
    if chats_root.is_dir() {
        crate::util::ensure_no_symlinks(&chats_root, &chats_root).map_err(|e| e.to_string())?;
        collect_files(&chats_root, "chats", &mut files)?;
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let json_files: [(&str, PathBuf); 4] = [
        ("notes.json", workspace.join("notes.json")),
        ("read-state.json", workspace.join("read-state.json")),
        ("current-chat.json", agent_dir.join("current-chat.json")),
        ("chat-dirs.json", agent_dir.join("chat-dirs.json")),
    ];
    let stats = BackupStats {
        resources: files
            .iter()
            .filter(|(rel, _)| rel.starts_with("resources/"))
            .count(),
        notes: usize::from(json_files[0].1.is_file()),
        chat_dirs: usize::from(json_files[3].1.is_file()),
        sessions: files
            .iter()
            .filter(|(rel, _)| rel.starts_with("sessions/") && rel.ends_with(".jsonl"))
            .count(),
    };
    let read_state = usize::from(json_files[1].1.is_file());

    let pending = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("could not create the backup file: {e}"))?;
    let file = pending.reopen().map_err(|e| e.to_string())?;
    let mut zip = ::zip::ZipWriter::new(file);
    let options = ::zip::write::SimpleFileOptions::default()
        .compression_method(::zip::CompressionMethod::Deflated);
    let add_file =
        |zip: &mut ::zip::ZipWriter<fs::File>, zip_name: &str, abs: &Path| -> Result<(), String> {
            let mut input = fs::File::open(abs)
                .map_err(|e| format!("could not read {}: {e}", abs.display()))?;
            zip.start_file(zip_name, options)
                .map_err(|e| format!("could not write the backup: {e}"))?;
            std::io::copy(&mut input, zip)
                .map_err(|e| format!("could not write the backup: {e}"))?;
            Ok(())
        };

    let manifest = json!({
        "format": BACKUP_FORMAT,
        "version": BACKUP_VERSION,
        "createdAt": now_ms(),
        "platform": "desktop",
        "workspace": workspace.to_string_lossy(),
        "resources": stats.resources,
        "notes": stats.notes,
        "readState": read_state,
        "chatDirs": stats.chat_dirs,
        "sessions": stats.sessions,
    });
    let manifest_text = serde_json::to_string(&manifest).map_err(|e| e.to_string())?;
    zip.start_file("manifest.json", options)
        .map_err(|e| format!("could not write the backup: {e}"))?;
    zip.write_all(manifest_text.as_bytes())
        .map_err(|e| format!("could not write the backup: {e}"))?;

    for (rel, abs) in &files {
        add_file(&mut zip, rel, abs)?;
    }
    for (name, path) in json_files {
        if path.is_file() {
            crate::util::ensure_no_symlinks(path.parent().unwrap(), &path)
                .map_err(|e| e.to_string())?;
            add_file(&mut zip, name, &path)?;
        }
    }
    let file = zip
        .finish()
        .map_err(|e| format!("could not finish the backup file: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("could not flush the backup file: {e}"))?;
    drop(file);
    pending
        .persist(out_path)
        .map_err(|e| format!("could not publish the backup: {e}"))?;
    Ok(stats)
}

fn safe_zip_rel(name: &str, prefix: &str) -> Option<String> {
    let normalized = name.replace('\\', "/");
    let rel = normalized.strip_prefix(&format!("{prefix}/"))?;
    is_safe_rel(rel).then(|| rel.to_string())
}

fn norm_root(path: &str) -> String {
    path.trim_end_matches(['/', '\\']).to_string()
}

fn rewrite_paths(value: &mut Value, from: &str, to: &str) {
    let from_fwd: String = from.replace('\\', "/");
    let rebase = |text: &mut String| {
        if from.is_empty() {
            return;
        }
        let rest = text
            .strip_prefix(from)
            .or_else(|| text.strip_prefix(from_fwd.as_str()));
        if let Some(rest) = rest.filter(|rest| rest.is_empty() || rest.starts_with(['/', '\\'])) {
            *text = format!("{to}{rest}");
        }
    };
    match value {
        Value::String(text) => rebase(text),
        Value::Array(array) => {
            for item in array.iter_mut() {
                rewrite_paths(item, from, to);
            }
        }
        Value::Object(object) => {
            let keys: Vec<String> = object.keys().cloned().collect();
            for key in keys {
                if let Some(mut val) = object.remove(&key) {
                    rewrite_paths(&mut val, from, to);
                    let mut new_key = key;
                    rebase(&mut new_key);
                    object.insert(new_key, val);
                }
            }
        }
        _ => {}
    }
}

fn rewrite_session_file(path: &Path, from: &str, to: &str) -> Result<(), String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(mut value) => {
                let before = serde_json::to_string(&value).unwrap_or_default();
                rewrite_paths(&mut value, from, to);
                let after = serde_json::to_string(&value).map_err(|e| e.to_string())?;
                if after != before {
                    changed = true;
                }
                out.push_str(&after);
            }
            Err(_) => out.push_str(line),
        }
        out.push('\n');
    }
    if changed {
        fs::write(path, out).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    }
    Ok(())
}

fn rewrite_meta_file(path: &Path, from: &str, to: &str) -> Result<(), String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut value: Value =
        serde_json::from_str(&text).map_err(|e| format!("{} is corrupt: {e}", path.display()))?;
    rewrite_paths(&mut value, from, to);
    fs::write(
        path,
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("could not write {}: {e}", path.display()))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RestoreJournal {
    phase: String,
    stage: String,
    snapshot: String,
    #[serde(default)]
    has_calendar: bool,
    #[serde(default)]
    originals: Option<Vec<String>>,
}

const RESTORE_DIRS: [&str; 3] = ["resources", "sessions", "chats"];
const RESTORE_JSON: [&str; 4] = [
    "notes.json",
    "read-state.json",
    "current-chat.json",
    "chat-dirs.json",
];

fn journal_path(workspace: &Path) -> PathBuf {
    workspace.join("tmp").join("restore-journal.json")
}

fn write_journal(workspace: &Path, journal: &RestoreJournal) -> Result<(), String> {
    let path = journal_path(workspace);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not prepare the restore: {e}"))?;
    }
    atomic_write_json(
        &path,
        &serde_json::to_value(journal).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("could not prepare the restore: {e}"))
}

fn remove_journal(workspace: &Path) {
    let _ = fs::remove_file(journal_path(workspace));
}

fn copy_entry(entry: &mut impl Read, dest: &Path, declared: u64) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not create a folder: {e}"))?;
    }
    let mut out =
        fs::File::create(dest).map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    crate::util::copy_archive_entry(entry, &mut out, declared)
        .map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    Ok(())
}

fn extract_staged(
    archive: &mut ::zip::ZipArchive<fs::File>,
    stage: &Path,
    rewrite: &Option<(String, String)>,
) -> Result<BackupStats, String> {
    let mut extracted = BackupStats::default();
    let mut quota = QuotaState::default();
    let mut seen = std::collections::HashSet::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|e| format!("the backup is corrupt: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().to_string();
        let normalized = raw_name.replace('\\', "/");
        let target_name = normalized
            .strip_prefix("sessions/.trash/")
            .map(|rel| format!("sessions/{rel}"))
            .unwrap_or_else(|| normalized.clone());
        if !seen.insert(target_name.to_lowercase()) {
            return Err("The backup contains duplicate file paths and was not restored.".into());
        }
        if raw_name == "manifest.json" {
            continue;
        }
        if let Err(kind) = RESTORE_QUOTA.check(&mut quota, entry.size(), entry.compressed_size()) {
            return Err(restore_quota_error(kind));
        }
        let declared = entry.size();
        if let Some(rel) = safe_zip_rel(&raw_name, "resources") {
            copy_entry(
                &mut entry,
                &stage
                    .join("resources")
                    .join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)),
                declared,
            )?;
            extracted.resources += 1;
        } else if let Some(rel) = safe_zip_rel(&raw_name, "sessions") {
            let target_rel = rel.strip_prefix(".trash/").unwrap_or(&rel);
            let dest = stage
                .join("sessions")
                .join(target_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            copy_entry(&mut entry, &dest, declared)?;
            if rel.ends_with(".jsonl") {
                extracted.sessions += 1;
                if let Some((from, to)) = rewrite {
                    rewrite_session_file(&dest, from, to)?;
                }
            }
        } else if let Some(rel) = safe_zip_rel(&raw_name, "chats") {
            copy_entry(
                &mut entry,
                &stage
                    .join("chats")
                    .join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)),
                declared,
            )?;
        } else if normalized == "notes.json" {
            copy_entry(&mut entry, &stage.join("notes.json"), declared)?;
            extracted.notes += 1;
        } else if normalized == "read-state.json" {
            copy_entry(&mut entry, &stage.join("read-state.json"), declared)?;
        } else if normalized == "current-chat.json" || normalized == "chat-dirs.json" {
            let dest = stage.join(&normalized);
            copy_entry(&mut entry, &dest, declared)?;
            if let Some((from, to)) = rewrite {
                rewrite_meta_file(&dest, from, to)?;
            }
            if normalized == "chat-dirs.json" {
                extracted.chat_dirs += 1;
            }
        } else if normalized.starts_with("resources/")
            || normalized.starts_with("sessions/")
            || normalized.starts_with("chats/")
        {
            return Err(
                "The backup contains an unsafe file path and was not restored.".to_string(),
            );
        }
        // Unknown top-level names are ignored (forward compatibility).
    }
    Ok(extracted)
}

fn live_dir(workspace: &Path, agent_dir: &Path, name: &str) -> PathBuf {
    match name {
        "sessions" => agent_dir.join(name),
        _ => workspace.join(name),
    }
}

fn live_json(workspace: &Path, agent_dir: &Path, name: &str) -> PathBuf {
    match name {
        "current-chat.json" | "chat-dirs.json" => agent_dir.join(name),
        _ => workspace.join(name),
    }
}

fn move_path(from: &Path, to: &Path) -> Result<(), String> {
    match fs::symlink_metadata(from) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("could not inspect {}: {error}", from.display())),
    }
    if to.exists() {
        if to.is_dir() {
            fs::remove_dir_all(to)
                .map_err(|e| format!("could not replace {}: {e}", to.display()))?;
        } else {
            fs::remove_file(to).map_err(|e| format!("could not replace {}: {e}", to.display()))?;
        }
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not create a folder: {e}"))?;
    }
    fs::rename(from, to).map_err(|e| format!("could not move {}: {e}", from.display()))
}

fn snapshot_live(
    workspace: &Path,
    agent_dir: &Path,
    snapshot: &Path,
    has_calendar: bool,
) -> Result<(), String> {
    fs::create_dir_all(snapshot).map_err(|e| format!("could not prepare the restore: {e}"))?;
    for name in RESTORE_DIRS {
        move_path(&live_dir(workspace, agent_dir, name), &snapshot.join(name))?;
    }
    for name in RESTORE_JSON {
        move_path(&live_json(workspace, agent_dir, name), &snapshot.join(name))?;
    }
    if has_calendar {
        move_path(
            &workspace.join("calendar.json"),
            &snapshot.join("calendar.json"),
        )?;
    }
    Ok(())
}

fn swap_in(
    stage: &Path,
    workspace: &Path,
    agent_dir: &Path,
    has_calendar: bool,
) -> Result<(), String> {
    for name in RESTORE_DIRS {
        let staged = stage.join(name);
        let live = live_dir(workspace, agent_dir, name);
        if staged.exists() {
            move_path(&staged, &live)?;
        } else {
            fs::create_dir_all(&live)
                .map_err(|e| format!("could not create {}: {e}", live.display()))?;
        }
    }
    for name in RESTORE_JSON {
        let staged = stage.join(name);
        if staged.exists() {
            move_path(&staged, &live_json(workspace, agent_dir, name))?;
        }
    }
    if has_calendar {
        let staged = stage.join("calendar.json");
        if staged.exists() {
            move_path(&staged, &workspace.join("calendar.json"))?;
        }
    }
    Ok(())
}

fn rollback_item(
    snapshot_item: &Path,
    live: &Path,
    remove_live_when_missing: bool,
) -> Result<(), String> {
    if snapshot_item.exists() {
        if live.exists() {
            if live.is_dir() {
                fs::remove_dir_all(live).map_err(|e| format!("could not undo the restore: {e}"))?;
            } else {
                fs::remove_file(live).map_err(|e| format!("could not undo the restore: {e}"))?;
            }
        }
        if let Some(parent) = live.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("could not undo the restore: {e}"))?;
        }
        fs::rename(snapshot_item, live).map_err(|e| format!("could not undo the restore: {e}"))?;
    } else if remove_live_when_missing && live.exists() {
        if live.is_dir() {
            fs::remove_dir_all(live).map_err(|e| format!("could not undo the restore: {e}"))?;
        } else {
            fs::remove_file(live).map_err(|e| format!("could not undo the restore: {e}"))?;
        }
    }
    Ok(())
}

fn rollback_restore(
    workspace: &Path,
    agent_dir: &Path,
    snapshot: &Path,
    remove_created: bool,
    has_calendar: bool,
    originals: Option<&[String]>,
) -> Result<(), String> {
    let remove_new = |name: &str| {
        remove_created && originals.is_some_and(|items| !items.iter().any(|item| item == name))
    };
    for name in RESTORE_DIRS {
        rollback_item(
            &snapshot.join(name),
            &live_dir(workspace, agent_dir, name),
            remove_new(name),
        )?;
    }
    for name in RESTORE_JSON {
        rollback_item(
            &snapshot.join(name),
            &live_json(workspace, agent_dir, name),
            remove_new(name),
        )?;
    }
    if has_calendar {
        rollback_item(
            &snapshot.join("calendar.json"),
            &workspace.join("calendar.json"),
            remove_new("calendar.json"),
        )?;
    }
    Ok(())
}

pub fn recover_interrupted_restore(workspace: &Path, agent_dir: &Path) -> Result<(), String> {
    if !journal_path(workspace)
        .try_exists()
        .map_err(|e| format!("could not inspect restore journal: {e}"))?
    {
        return Ok(());
    }
    let _lock = restore_lock(workspace)?;
    recover_locked(workspace, agent_dir)
}

fn restore_lock(workspace: &Path) -> Result<crate::util::ExclusiveLock, String> {
    crate::util::ensure_no_symlinks(workspace, &journal_path(workspace))
        .map_err(|e| e.to_string())?;
    crate::util::workspace_lock(workspace, "workspace restore").map_err(|e| e.to_string())
}

fn validate_journal(workspace: &Path, journal: &RestoreJournal) -> Result<(), String> {
    if !matches!(
        journal.phase.as_str(),
        "extracting" | "snapshot" | "swapping" | "rollback-snapshot" | "rollback-swapping" | "done"
    ) {
        return Err(
            "The restore journal has an unknown phase; recovery files were retained.".into(),
        );
    }
    let tmp = workspace.join("tmp");
    for (value, prefix) in [
        (&journal.stage, "restore-"),
        (&journal.snapshot, "pre-restore-"),
    ] {
        let path = Path::new(value);
        if path.parent() != Some(tmp.as_path())
            || !path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(prefix))
        {
            return Err(
                "The restore journal contains an unsafe path; recovery files were retained.".into(),
            );
        }
        crate::util::ensure_no_symlinks(&tmp, path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn recover_locked(workspace: &Path, agent_dir: &Path) -> Result<(), String> {
    let path = journal_path(workspace);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Could not read the restore journal: {error}; recovery files were retained."
            ))
        }
    };
    let mut journal: RestoreJournal = serde_json::from_str(&text).map_err(|error| {
        format!("The restore journal is corrupt: {error}; recovery files were retained.")
    })?;
    validate_journal(workspace, &journal)?;
    let stage = Path::new(&journal.stage);
    let snapshot = Path::new(&journal.snapshot);
    let swap_finished =
        journal.phase == "swapping" && journal.originals.is_none() && stage_is_empty(stage)?;
    if journal.phase != "done" && !swap_finished {
        let remove_created = matches!(journal.phase.as_str(), "swapping" | "rollback-swapping");
        journal.phase = if remove_created {
            "rollback-swapping"
        } else {
            "rollback-snapshot"
        }
        .into();
        write_journal(workspace, &journal)?;
        rollback_restore(workspace, agent_dir, snapshot, remove_created, journal.has_calendar, journal.originals.as_deref())
            .map_err(|error| format!("{error} Recovery journal and snapshots were retained; resolve the filesystem error before retrying."))?;
    }
    cleanup_restore(workspace, &journal)
}

fn cleanup_restore(workspace: &Path, journal: &RestoreJournal) -> Result<(), String> {
    for path in [&journal.stage, &journal.snapshot] {
        match fs::remove_dir_all(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "could not clean up restore data at {path}: {error}; journal retained"
                ))
            }
        }
    }
    fs::remove_file(journal_path(workspace))
        .map_err(|error| format!("could not remove the restore journal: {error}"))
}

fn stage_is_empty(stage: &Path) -> Result<bool, String> {
    match fs::read_dir(stage) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            "could not inspect restore staging: {error}; snapshot retained"
        )),
    }
}

fn abort_restore(
    workspace: &Path,
    agent_dir: &Path,
    journal: &RestoreJournal,
    error: String,
) -> String {
    let remove_created = journal.phase == "swapping";
    let rollback_journal = RestoreJournal {
        phase: if remove_created {
            "rollback-swapping"
        } else {
            "rollback-snapshot"
        }
        .into(),
        stage: journal.stage.clone(),
        snapshot: journal.snapshot.clone(),
        has_calendar: journal.has_calendar,
        originals: journal.originals.clone(),
    };
    if let Err(marker) = write_journal(workspace, &rollback_journal) {
        return format!("{error} Could not start rollback: {marker}. Journal and snapshots were retained; resolve the filesystem error before retrying.");
    }
    match rollback_restore(workspace, agent_dir, Path::new(&journal.snapshot), remove_created, journal.has_calendar, journal.originals.as_deref()) {
        Ok(()) => match cleanup_restore(workspace, &rollback_journal) {
            Ok(()) => format!("{error} The previous data was restored."),
            Err(cleanup) => format!("{error} The previous data was restored. {cleanup}"),
        },
        Err(rollback) => format!("{error} Rollback failed: {rollback}. Journal and snapshots were retained; resolve the filesystem error before retrying."),
    }
}

pub fn restore_from_zip(
    zip_path: &Path,
    workspace: &Path,
    agent_dir: &Path,
) -> Result<BackupStats, String> {
    // A second restore must not recover a journal belonging to a live process.
    let _lock = restore_lock(workspace)?;
    for name in RESTORE_DIRS {
        let root = if name == "sessions" {
            agent_dir
        } else {
            workspace
        };
        crate::util::ensure_no_symlinks(root, &live_dir(workspace, agent_dir, name))
            .map_err(|e| e.to_string())?;
    }
    for name in RESTORE_JSON {
        let root = if matches!(name, "current-chat.json" | "chat-dirs.json") {
            agent_dir
        } else {
            workspace
        };
        crate::util::ensure_no_symlinks(root, &live_json(workspace, agent_dir, name))
            .map_err(|e| e.to_string())?;
    }
    recover_locked(workspace, agent_dir)?;

    let file =
        fs::File::open(zip_path).map_err(|e| format!("could not open the backup file: {e}"))?;
    let mut archive =
        ::zip::ZipArchive::new(file).map_err(|e| format!("this is not a valid zip file: {e}"))?;
    let mut manifest_text = String::new();
    {
        let manifest_entry = archive
            .by_name("manifest.json")
            .map_err(|_| "This file is not a DocFoo backup (no manifest inside).".to_string())?;
        if manifest_entry.size() > 1024 * 1024 {
            return Err("The backup manifest is too large.".into());
        }
        manifest_entry
            .take(1024 * 1024 + 1)
            .read_to_string(&mut manifest_text)
            .map_err(|e| format!("the backup manifest could not be read: {e}"))?;
    }
    if manifest_text.len() > 1024 * 1024 {
        return Err("The backup manifest is too large.".into());
    }
    let manifest: Value = serde_json::from_str(&manifest_text)
        .map_err(|_| "the backup manifest is corrupt.".to_string())?;
    if manifest["format"].as_str() != Some(BACKUP_FORMAT)
        || manifest["version"].as_u64() != Some(BACKUP_VERSION as u64)
    {
        return Err("This backup is from an incompatible version of DocFoo and cannot be restored. Nothing was changed.".to_string());
    }
    let rewrite: Option<(String, String)> = match manifest["workspace"].as_str() {
        Some(from) if norm_root(from) != norm_root(&workspace.to_string_lossy()) => {
            Some((norm_root(from), norm_root(&workspace.to_string_lossy())))
        }
        _ => None,
    };

    let tmp_root = workspace.join("tmp");
    fs::create_dir_all(&tmp_root).map_err(|e| format!("could not prepare the restore: {e}"))?;
    let stamp = format!("{}-{}", now_ms(), std::process::id());
    let stage = tmp_root.join(format!("restore-{stamp}"));
    let snapshot = tmp_root.join(format!("pre-restore-{stamp}"));
    let mut originals = Vec::new();
    let live_paths = RESTORE_DIRS
        .iter()
        .map(|name| (*name, live_dir(workspace, agent_dir, name)))
        .chain(
            RESTORE_JSON
                .iter()
                .map(|name| (*name, live_json(workspace, agent_dir, name))),
        );
    for (name, path) in live_paths {
        match fs::symlink_metadata(&path) {
            Ok(_) => originals.push(name.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "could not inspect {} before restore: {error}",
                    path.display()
                ))
            }
        }
    }
    fs::create_dir(&stage).map_err(|e| format!("could not prepare the restore: {e}"))?;
    let mut journal = RestoreJournal {
        phase: "extracting".to_string(),
        stage: stage.to_string_lossy().to_string(),
        snapshot: snapshot.to_string_lossy().to_string(),
        has_calendar: false,
        originals: Some(originals),
    };
    if let Err(error) = write_journal(workspace, &journal) {
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }

    // Stage 1: extract + validate everything without touching live data.
    let extracted = match extract_staged(&mut archive, &stage, &rewrite) {
        Ok(stats) => stats,
        Err(error) => {
            let _ = fs::remove_dir_all(&stage);
            remove_journal(workspace);
            return Err(format!("{error} Nothing was changed."));
        }
    };

    // Stage 2: snapshot the live data using same-volume renames.
    journal.phase = "snapshot".to_string();
    if let Err(error) = write_journal(workspace, &journal) {
        let _ = fs::remove_dir_all(&stage);
        remove_journal(workspace);
        return Err(error);
    }
    if let Err(error) = snapshot_live(workspace, agent_dir, &snapshot, journal.has_calendar) {
        return Err(abort_restore(workspace, agent_dir, &journal, error));
    }

    // Stage 3: swap the staged data in.
    journal.phase = "swapping".to_string();
    if let Err(error) = write_journal(workspace, &journal) {
        return Err(abort_restore(workspace, agent_dir, &journal, error));
    }
    if let Err(error) = swap_in(&stage, workspace, agent_dir, journal.has_calendar) {
        return Err(abort_restore(workspace, agent_dir, &journal, error));
    }

    // Success: mark done first (crash recovery then only cleans up), then GC.
    journal.phase = "done".to_string();
    if let Err(error) = write_journal(workspace, &journal) {
        journal.phase = "swapping".into();
        return Err(abort_restore(workspace, agent_dir, &journal, error));
    }
    if let Err(error) = cleanup_restore(workspace, &journal) {
        report("Restore completed; cleanup is pending", error);
    }
    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_requires_a_whole_path_prefix() {
        let mut value = json!(["/old/resources/a", "/older/resources/a", "unrelated"]);
        rewrite_paths(&mut value, "/old", "/new");
        assert_eq!(
            value,
            json!(["/new/resources/a", "/older/resources/a", "unrelated"])
        );
        rewrite_paths(&mut value, "", "/wrong");
        assert_eq!(value[2], "unrelated");
    }

    #[test]
    fn rollback_failure_preserves_journal_and_is_retryable() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("ws");
        let agent = temp.path().join("agent");
        let stage = workspace.join("tmp/restore-test");
        let snapshot = workspace.join("tmp/pre-restore-test");
        // Even an empty stage must not make a failed rollback look committed.
        fs::create_dir_all(&stage).unwrap();
        fs::create_dir_all(snapshot.join("resources")).unwrap();
        fs::create_dir_all(snapshot.join("sessions")).unwrap();
        fs::write(snapshot.join("resources/old.md"), b"old").unwrap();
        fs::write(snapshot.join("sessions/session.jsonl"), b"old session").unwrap();
        fs::write(&agent, b"blocked parent").unwrap();
        let journal = RestoreJournal {
            phase: "swapping".into(),
            stage: stage.display().to_string(),
            snapshot: snapshot.display().to_string(),
            has_calendar: false,
            originals: Some(vec!["resources".into(), "sessions".into()]),
        };
        write_journal(&workspace, &journal).unwrap();
        let error = abort_restore(&workspace, &agent, &journal, "injected swap failure".into());
        assert!(error.contains("Rollback failed"));
        let marker: Value =
            serde_json::from_slice(&fs::read(journal_path(&workspace)).unwrap()).unwrap();
        assert_eq!(marker["phase"], "rollback-swapping");
        assert!(journal_path(&workspace).is_file());
        assert!(stage.is_dir());
        assert!(snapshot.join("sessions").is_dir());
        assert_eq!(
            fs::read(workspace.join("resources/old.md")).unwrap(),
            b"old"
        );
        fs::remove_file(&agent).unwrap();
        recover_interrupted_restore(&workspace, &agent).unwrap();
        assert_eq!(
            fs::read(workspace.join("resources/old.md")).unwrap(),
            b"old"
        );
        assert_eq!(
            fs::read(agent.join("sessions/session.jsonl")).unwrap(),
            b"old session"
        );
        assert!(!journal_path(&workspace).exists());
    }

    #[test]
    fn corrupt_or_unsafe_journals_are_retained_without_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("ws");
        let agent = temp.path().join("agent");
        fs::create_dir_all(workspace.join("tmp")).unwrap();
        fs::write(journal_path(&workspace), b"broken json").unwrap();
        assert!(recover_interrupted_restore(&workspace, &agent).is_err());
        assert_eq!(fs::read(journal_path(&workspace)).unwrap(), b"broken json");
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("kept"), b"private").unwrap();
        let journal = RestoreJournal {
            phase: "done".into(),
            stage: outside.display().to_string(),
            snapshot: workspace.join("tmp/pre-restore-test").display().to_string(),
            has_calendar: false,
            originals: None,
        };
        write_journal(&workspace, &journal).unwrap();
        assert!(recover_interrupted_restore(&workspace, &agent).is_err());
        assert_eq!(fs::read(outside.join("kept")).unwrap(), b"private");
        assert!(journal_path(&workspace).is_file());
    }

    #[test]
    fn inventory_journals_require_a_durable_done_marker_even_with_empty_stage() {
        for phase in ["swapping", "done"] {
            let temp = tempfile::tempdir().unwrap();
            let workspace = temp.path().join("ws");
            let agent = temp.path().join("agent");
            let stage = workspace.join("tmp/restore-test");
            let snapshot = workspace.join("tmp/pre-restore-test");
            fs::create_dir_all(&stage).unwrap();
            fs::create_dir_all(snapshot.join("resources")).unwrap();
            fs::create_dir_all(workspace.join("resources")).unwrap();
            fs::write(snapshot.join("resources/old.md"), b"old").unwrap();
            fs::write(workspace.join("resources/new.md"), b"new").unwrap();
            let journal = RestoreJournal {
                phase: phase.into(),
                stage: stage.display().to_string(),
                snapshot: snapshot.display().to_string(),
                has_calendar: false,
                originals: Some(vec!["resources".into()]),
            };
            write_journal(&workspace, &journal).unwrap();
            recover_interrupted_restore(&workspace, &agent).unwrap();
            assert_eq!(
                workspace.join("resources/old.md").exists(),
                phase == "swapping"
            );
            assert_eq!(workspace.join("resources/new.md").exists(), phase == "done");
            assert!(!journal_path(&workspace).exists());
            assert!(!snapshot.exists());
        }
    }

    #[test]
    fn recovery_keeps_a_completed_swap() {
        let root = std::env::temp_dir().join(format!("docfoo-recover-done-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let workspace = root.join("ws");
        let agent = root.join("agent");
        fs::create_dir_all(workspace.join("resources")).unwrap();
        fs::write(workspace.join("resources/kept.md"), b"restored").unwrap();
        let stage = workspace.join("tmp/restore-x");
        fs::create_dir_all(&stage).unwrap();
        let snapshot = workspace.join("tmp/pre-restore-x");
        fs::create_dir_all(snapshot.join("resources")).unwrap();
        fs::write(snapshot.join("resources/old.md"), b"old").unwrap();
        let journal = RestoreJournal {
            phase: "swapping".to_string(),
            stage: stage.to_string_lossy().to_string(),
            snapshot: snapshot.to_string_lossy().to_string(),
            has_calendar: false,
            originals: None,
        };
        write_journal(&workspace, &journal).unwrap();
        recover_interrupted_restore(&workspace, &agent).unwrap();
        assert!(
            workspace.join("resources/kept.md").is_file(),
            "a completed swap must not be rolled back"
        );
        assert!(!snapshot.exists());
        assert!(!stage.exists());
        assert!(!journal_path(&workspace).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn recovery_rolls_back_an_unfinished_swap() {
        let root =
            std::env::temp_dir().join(format!("docfoo-recover-partial-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let workspace = root.join("ws");
        let agent = root.join("agent");
        fs::create_dir_all(workspace.join("resources")).unwrap();
        fs::write(workspace.join("resources/new.md"), b"new").unwrap();
        let stage = workspace.join("tmp/restore-x");
        fs::create_dir_all(stage.join("resources")).unwrap();
        fs::write(stage.join("resources/pending.md"), b"pending").unwrap();
        let snapshot = workspace.join("tmp/pre-restore-x");
        fs::create_dir_all(snapshot.join("resources")).unwrap();
        fs::write(snapshot.join("resources/old.md"), b"old").unwrap();
        let journal = RestoreJournal {
            phase: "swapping".to_string(),
            stage: stage.to_string_lossy().to_string(),
            snapshot: snapshot.to_string_lossy().to_string(),
            has_calendar: false,
            originals: None,
        };
        write_journal(&workspace, &journal).unwrap();
        recover_interrupted_restore(&workspace, &agent).unwrap();
        assert!(
            workspace.join("resources/old.md").is_file(),
            "a partial swap must be rolled back"
        );
        assert!(!workspace.join("resources/new.md").exists());
        assert!(!snapshot.exists());
        assert!(!stage.exists());
        assert!(!journal_path(&workspace).exists());
        let _ = fs::remove_dir_all(&root);
    }
}
