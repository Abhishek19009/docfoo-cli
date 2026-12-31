use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use docfoo_kg::build::{self, IndexOptions, IndexStats, Progress};
use docfoo_kg::llm::{ChatClient, Reasoning};

use crate::error::{CliError, Result};
use crate::sidecar::SidecarClient;
use crate::workspace::Workspace;

use super::bridge::AgentChatClient;
use super::{paths, settings};

fn load_documents(root: &std::path::Path) -> Result<Vec<build::InputDoc>> {
    let mut files = Vec::new();
    for (rel, _) in crate::resources::read::markdown_targets(root, "") {
        let (_, path) = crate::resources::read::resolve_rel(root, &rel)?;
        let lease_path = path.parent().expect("document parent").join(".scan_lease");
        crate::util::ensure_no_symlinks(root, &lease_path)?;
        let _scan_lease = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lease_path)
        {
            Ok(file) => {
                fs2::FileExt::try_lock_shared(&file).map_err(|_| CliError::Message(
                    "a document in this scope is still being scanned; retry indexing after its scan finishes".into()))?;
                Some(file)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let markdown = crate::resources::read::read_text(&path)?;
        files.push((rel, markdown));
    }
    let tags =
        docfoo_kg::corpus::tags_for(&files.iter().map(|(rel, _)| rel.clone()).collect::<Vec<_>>());
    Ok(files
        .into_iter()
        .zip(tags)
        .map(|((name, markdown), tag)| build::InputDoc {
            source_hash: docfoo_kg::corpus::hash_bytes(markdown.as_bytes()),
            name,
            tag,
            markdown,
        })
        .collect())
}

pub struct IndexReport {
    pub stats: IndexStats,
    pub graph_path: PathBuf,
    pub scope: String,
    pub docs: usize,
    pub fresh: bool,
    pub vocab_changed: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn run_index(
    workspace: &Workspace,
    scope: &str,
    model_key: &str,
    reasoning: Reasoning,
    fresh: bool,
    sidecar: Arc<SidecarClient>,
    cancel: &AtomicBool,
    progress: impl FnMut(Progress) + Send,
) -> Result<IndexReport> {
    let scope = paths::normalize_scope(scope)?;
    let resources = workspace.resources_dir();
    let (_, corpus_root) = crate::resources::read::resolve_rel(&resources, &scope)?;
    let docs = load_documents(&corpus_root)?;
    if docs.is_empty() {
        return Err(CliError::Message(
            "nothing to index. Scan a document or add files to resources/ first".to_string(),
        ));
    }

    let settings = settings::load_settings(workspace);
    let graph_path = paths::graph_path(workspace, &scope);
    crate::util::ensure_no_symlinks(&workspace.graphs_dir(), &graph_path)?;
    let current_fingerprint = settings::vocab_fingerprint(&settings.index);
    let vocab_changed = !settings.index.vocab_fingerprint.is_empty()
        && settings.index.vocab_fingerprint != current_fingerprint
        && graph_path.exists();
    let fresh = fresh || vocab_changed;
    if let Some(parent) = graph_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let llm: Arc<dyn ChatClient> = Arc::new(AgentChatClient::new(sidecar, model_key, reasoning));
    let opts = IndexOptions {
        llm,
        workers: docfoo_kg::config::BUILD_CONCURRENCY,
        fresh,
        graph_path: graph_path.clone(),
        settings: settings.index,
    };
    let docs_len = docs.len();
    let stats = build::run(&docs, &opts, progress, cancel).map_err(|error| match error {
        docfoo_kg::KgError::Cancelled => {
            CliError::Message("indexing cancelled. Completed work was saved".to_string())
        }
        other => CliError::Message(other.to_string()),
    })?;
    settings::save_vocab_fingerprint(workspace, &current_fingerprint);

    Ok(IndexReport {
        stats,
        graph_path,
        scope,
        docs: docs_len,
        fresh,
        vocab_changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexing_never_snapshots_an_actively_scanned_document() {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("book");
        std::fs::create_dir(&card).unwrap();
        std::fs::write(card.join("content.md"), "unfinished scan").unwrap();
        let scan = crate::util::ExclusiveLock::acquire(&card.join(".scan_lease"), "scan").unwrap();
        let error = load_documents(temp.path())
            .err()
            .expect("active scan must not be read");
        assert!(error.to_string().contains("still being scanned"));
        drop(scan);
        assert_eq!(load_documents(temp.path()).unwrap().len(), 1);
    }

    #[test]
    fn corpus_discovery_matches_visible_resource_files_and_keeps_hashes() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("Book")).unwrap();
        std::fs::create_dir_all(temp.path().join(".cache")).unwrap();
        std::fs::write(temp.path().join("Book/content.md"), b"raw\r\nbytes").unwrap();
        std::fs::write(temp.path().join("root.markdown"), b"visible").unwrap();
        std::fs::write(temp.path().join(".cache/page.md"), b"hidden cache").unwrap();
        let docs = load_documents(temp.path()).unwrap();
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].name, "Book/content.md");
        assert_eq!(docs[0].tag, "BOOK");
        assert_eq!(
            docs[0].source_hash,
            docfoo_kg::corpus::hash_bytes(b"raw\r\nbytes")
        );
    }

    #[cfg(unix)]
    #[test]
    fn indexing_cannot_follow_linked_private_files_or_cycles() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("resources");
        std::fs::create_dir(&root).unwrap();
        let secret = temp.path().join("secret.md");
        std::fs::write(&secret, b"private").unwrap();
        std::os::unix::fs::symlink(secret, root.join("linked.md")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("cycle")).unwrap();
        assert!(load_documents(&root).unwrap().is_empty());
    }
}
