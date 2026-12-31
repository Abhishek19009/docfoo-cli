use crate::resources::{read, tree};

use super::human::bytes;

const EMPTY: &str =
    "No resources found. Scan a document with `docfoo scan FILE`, or install a collection.\n";

pub fn listing(listing: &read::Listing) -> String {
    if listing.entries.is_empty() {
        return EMPTY.into();
    }
    let mut out = String::new();
    for entry in &listing.entries {
        let detail = if entry.kind == "dir" {
            format!(
                "{}/  dir  {} files, {} md, {} figures, {}",
                entry.rel,
                entry.files.unwrap_or(0),
                entry.md.unwrap_or(0),
                entry.figures.unwrap_or(0),
                bytes(entry.size)
            )
        } else {
            let lines = entry
                .lines
                .map(|count| format!(", {count} lines"))
                .unwrap_or_default();
            format!(
                "{}  {}  {}{lines}",
                entry.rel,
                entry.kind,
                bytes(entry.size)
            )
        };
        out.push_str(&detail);
        out.push('\n');
        for figure in &entry.figure_paths {
            out.push_str(&format!("  figure: {figure}\n"));
        }
    }
    if listing.truncated {
        out.push_str(&format!(
            "[showing {} of {} entries; use --rel to narrow the listing]\n",
            listing.entries.len(),
            listing.total
        ));
    }
    out
}

pub fn tree(entries: &[tree::ResourceEntry], figures: bool) -> String {
    fn walk(entries: &[tree::ResourceEntry], depth: usize, figures: bool, out: &mut String) {
        let indent = "  ".repeat(depth);
        for entry in entries {
            if entry.kind == "dir" {
                out.push_str(&format!(
                    "{indent}{}/  dir  {} files, {} figures, {}\n",
                    entry.name,
                    entry.files,
                    entry.figures.len(),
                    bytes(entry.size)
                ));
                if figures {
                    for figure in &entry.figures {
                        out.push_str(&format!("{indent}  figure: {figure}\n"));
                    }
                }
            } else {
                out.push_str(&format!(
                    "{indent}{}  {}  {}\n",
                    entry.name,
                    entry.kind,
                    bytes(entry.size)
                ));
            }
            walk(&entry.children, depth + 1, figures, out);
        }
    }
    if entries.is_empty() {
        return EMPTY.into();
    }
    let mut out = String::new();
    walk(entries, 0, figures, &mut out);
    out
}
