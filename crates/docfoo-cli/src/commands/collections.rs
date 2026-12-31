use serde_json::json;

use crate::cli::{CollectionKind, CollectionsArgs};
use crate::collections::{client, zip_util, CollectionItem};
use crate::error::{CliError, Result};
use crate::output::{self, OutputFormat};
use crate::workspace::Workspace;

pub fn run(format: OutputFormat, workspace: &Workspace, args: &CollectionsArgs) -> Result<()> {
    let workspace_display = workspace.root.display().to_string();
    let base = crate::collections::server_url();
    let items = client::list(&base)?;
    if args.list {
        return output::success(
            format,
            "collections.list",
            &workspace_display,
            json!({"total":items.len(), "items":items}),
        );
    }
    if let Some(needle) = &args.info {
        let item = find_item(&items, needle, args.kind)?;
        return output::success(
            format,
            "collections.info",
            &workspace_display,
            json!({"item":item}),
        );
    }
    if let Some(needle) = &args.download {
        let item = find_item(&items, needle, args.kind)?;
        if args.name.is_some() && item.kind != "resource" {
            return Err(CliError::Usage(
                "--name only applies to resource collections".into(),
            ));
        }
        crate::util::ensure_no_symlinks(&workspace.root, &workspace.tmp_dir())?;
        std::fs::create_dir_all(workspace.tmp_dir())?;
        let dest = tempfile::Builder::new()
            .prefix("collection-")
            .suffix(".zip")
            .tempfile_in(workspace.tmp_dir())?
            .into_temp_path();
        let mut last_reported = 0u64;
        client::download(&base, &item.id, &dest, &mut |received, total| {
            if received.saturating_sub(last_reported) >= 8 * 1024 * 1024 || received == total {
                last_reported = received;
                crate::terminal::progress(if total > 0 {
                    format!("downloading {received}/{total} bytes")
                } else {
                    format!("downloading {received} bytes")
                });
            }
        })?;
        let installed = zip_util::extract(
            &dest,
            &workspace.root,
            &item.kind,
            args.force,
            args.name.as_deref(),
        )
        .map_err(CliError::Message)?;
        output::success(
            format,
            "collections.download",
            &workspace_display,
            json!({"id":item.id, "kind":item.kind, "name":installed, "message":format!("installed {} collection \"{}\"", item.kind, installed)}),
        )
    } else {
        Err(CliError::Usage(
            "collections needs --list, --info or --download".into(),
        ))
    }
}

fn find_item(
    items: &[CollectionItem],
    needle: &str,
    kind: Option<CollectionKind>,
) -> Result<CollectionItem> {
    let mut candidates: Vec<_> = items
        .iter()
        .filter(|item| item.id == needle || item.name.eq_ignore_ascii_case(needle))
        .collect();
    if let Some(kind) = kind {
        let wanted = match kind {
            CollectionKind::Resource => "resource",
            CollectionKind::Kg => "kg",
        };
        candidates.retain(|item| item.kind == wanted);
    }
    match candidates.len() {
        0 => Err(CliError::NotFound(format!(
            "no collection matches \"{needle}\""
        ))),
        1 => Ok(candidates[0].clone()),
        _ => Err(CliError::Message(format!(
            "\"{needle}\" matches {} collections. Use the collection id",
            candidates.len()
        ))),
    }
}
