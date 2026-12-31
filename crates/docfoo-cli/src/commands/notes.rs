use serde_json::json;

use crate::cli::NotesArgs;
use crate::error::{CliError, Result};
use crate::notes;
use crate::output::{self, OutputFormat};
use crate::workspace::Workspace;

pub fn run(format: OutputFormat, workspace: &Workspace, args: &NotesArgs) -> Result<()> {
    let workspace_display = workspace.root.display().to_string();
    if args.list {
        let entries = notes::list(workspace, args.resource.as_deref())?;
        let notes: Vec<_> = entries
            .iter()
            .map(|entry| {
                let mut value = entry.note.clone();
                if let Some(object) = value.as_object_mut() {
                    object.insert("resource".into(), json!(entry.resource));
                }
                value
            })
            .collect();
        return output::success(
            format,
            "notes.list",
            &workspace_display,
            json!({"total":notes.len(), "notes":notes}),
        );
    }
    if let Some(id) = &args.read {
        let entry = notes::find(workspace, id)?;
        return output::success(
            format,
            "notes.read",
            &workspace_display,
            json!({"resource":entry.resource, "note":entry.note}),
        );
    }
    Err(CliError::Usage("notes needs --list or --read".into()))
}
