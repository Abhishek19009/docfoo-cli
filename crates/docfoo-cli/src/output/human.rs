use serde_json::Value;

pub(super) fn field(data: &Value, key: &str) -> String {
    match &data[key] {
        Value::String(text) => text.clone(),
        Value::Null => "not set".into(),
        value => value.to_string(),
    }
}

fn array<'a>(data: &'a Value, key: &str) -> &'a [Value] {
    data[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn cell(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

pub fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(|s| cell(s)).collect())
        .collect();
    let widths: Vec<usize> = headers
        .iter()
        .enumerate()
        .map(|(col, header)| {
            rows.iter()
                .filter_map(|row| row.get(col))
                .map(|s| s.chars().count())
                .max()
                .unwrap_or(0)
                .max(header.len())
        })
        .collect();
    let row_text = |row: &[String]| {
        row.iter()
            .enumerate()
            .map(|(col, text)| {
                let padding = if col + 1 == row.len() {
                    0
                } else {
                    widths[col].saturating_sub(text.chars().count()) + 2
                };
                format!("{text}{}", " ".repeat(padding))
            })
            .collect::<String>()
    };
    let mut out = row_text(&headers.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    out.push('\n');
    for row in &rows {
        out.push_str(&row_text(row));
        out.push('\n');
    }
    out
}

pub fn bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn render(command: &str, data: &Value) -> String {
    match command {
        "scan" => scan(data),
        "setup" => setup(data),
        "doctor" => doctor(data),
        "providers" => super::catalog::providers(data),
        "models" => super::catalog::models(data),
        "model" => models(data),
        "auth" => auth(data),
        "notes.list" => notes(data),
        "notes.read" => note(data),
        "collections.list" => collections(data),
        "collections.info" => collection(&data["item"]),
        "kg.status" => graph_status(data),
        "backup" => format!(
            "Backup written to {}\n  size: {}\n  resources: {}  sessions: {}  notes: {}\n",
            field(data, "file"), bytes(data["bytes"].as_u64().unwrap_or(0)),
            field(data, "resources"), field(data, "sessions"), field(data, "notes")
        ),
        "restore" => format!(
            "Restore complete: {}\n  resources: {}  sessions: {}  notes: {}\n\nRebuild affected graphs with `docfoo kg --index [--scope DIR]` after restoring documents.\n",
            field(data, "file"), field(data, "resources"), field(data, "sessions"), field(data, "notes")
        ),
        _ => data
            .get("message")
            .or_else(|| data.get("text"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| serde_json::to_string_pretty(data).unwrap_or_default()),
    }
}

fn scan(data: &Value) -> String {
    if let Some(results) = data["results"].as_array() {
        let mut out = format!("{}\n\n", field(data, "message"));
        for result in results {
            out.push_str(&format!("{}\n{}\n", field(result, "file"), scan(result)));
        }
        return out;
    }
    if data["ok"] == false {
        return format!("  failed: {}\n", field(data, "message"));
    }
    let state = if data["cancelled"] == true {
        "Cancelled"
    } else if data["partial"] == true {
        "Incomplete"
    } else {
        "Scan complete"
    };
    let mut out = format!(
        "{state}\n  resource: {}\n  markdown: {}\n  pages: {}  figures: {}  characters: {}\n",
        field(data, "rel"),
        field(data, "md"),
        field(data, "pages"),
        field(data, "figures"),
        field(data, "chars")
    );
    if let Some(message) = data["message"].as_str().filter(|s| !s.is_empty()) {
        out.push_str(&format!("  detail: {message}\n"));
    }
    for failure in array(data, "failures") {
        out.push_str(&format!(
            "  retry page {}: {}\n",
            field(failure, "page"),
            field(failure, "message")
        ));
    }
    if data["partial"] == true || data["cancelled"] == true {
        out.push_str("  Rerun the same source, destination and layout mode to resume saved progress and retry failed pages.\n");
    }
    out
}

fn setup(data: &Value) -> String {
    let mut out = format!(
        "{}\n  models directory: {}\n",
        field(data, "message"),
        field(data, "modelsDir")
    );
    for (label, key) in [
        ("Layout model", "layoutModel"),
        ("ONNX Runtime", "ortLibrary"),
        ("PDFium", "pdfiumLibrary"),
    ] {
        let path = data[key].as_str().unwrap_or("missing");
        out.push_str(&format!("  {label}: {path}\n"));
    }
    if data["ready"] != true {
        out.push_str("\nRun `docfoo setup` to provision missing scan dependencies.\n");
    }
    out
}

fn doctor(data: &Value) -> String {
    let rows: Vec<_> = array(data, "checks")
        .iter()
        .map(|check| {
            vec![
                field(check, "status"),
                field(check, "name"),
                field(check, "detail"),
            ]
        })
        .collect();
    let mut out = format!(
        "DocFoo health check\n  workspace: {}\n\n{}",
        field(data, "workspace"),
        table(&["STATUS", "CHECK", "DETAIL"], &rows)
    );
    for check in array(data, "checks") {
        if let Some(hint) = check["hint"].as_str() {
            out.push_str(&format!("\n{}: {hint}\n", field(check, "name")));
        }
    }
    out.push_str(
        "\nLocal inspection only; no credentials displayed, network requests or model calls.\n",
    );
    out
}

pub(super) fn provider_status(provider: &Value) -> String {
    if provider["configured"] == true {
        match provider["source"].as_str() {
            Some(source) => format!("configured ({source})"),
            None => "configured".into(),
        }
    } else {
        "not configured".into()
    }
}

fn auth(data: &Value) -> String {
    let context = data["profile"]
        .as_str()
        .map(|profile| format!(" (profile: {profile})"))
        .unwrap_or_default();
    if data["loggedIn"] == true {
        return format!("signed in to {}{context}", field(data, "provider"));
    }
    if data["saved"] == true {
        return format!("stored key for {}{context}", field(data, "provider"));
    }
    if data["removed"] == true {
        return format!(
            "removed credential for {}{context}",
            field(data, "provider")
        );
    }
    let providers = array(data, "providers");
    if providers.is_empty() {
        return "no providers matched".into();
    }
    let rows = providers
        .iter()
        .map(|p| {
            let methods = array(p, "loginMethods")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            vec![
                field(p, "id"),
                field(p, "name"),
                provider_status(p),
                methods,
            ]
        })
        .collect::<Vec<_>>();
    format!(
        "Auth profile: {}\nAgent directory: {}\n\n{}",
        field(data, "profile"),
        field(data, "agentDir"),
        table(
            &["PROVIDER", "NAME", "AUTHENTICATION", "LOGIN METHODS"],
            &rows
        )
    )
}

fn models(data: &Value) -> String {
    if data["slot"].is_string() {
        return format!(
            "{} = {}",
            field(data, "slot"),
            data["key"].as_str().unwrap_or("(not set)")
        );
    }
    let providers = array(data, "providers");
    if providers.is_empty() {
        return "no providers matched".into();
    }
    let mut out = String::new();
    for provider in providers {
        out.push_str(&format!(
            "{} ({}) | {}\n",
            field(provider, "id"),
            field(provider, "name"),
            provider_status(provider)
        ));
        let rows = array(provider, "models")
            .iter()
            .map(|model| {
                vec![
                    format!("{}/{}", field(provider, "id"), field(model, "id")),
                    model["name"]
                        .as_str()
                        .unwrap_or_else(|| model["id"].as_str().unwrap_or(""))
                        .into(),
                ]
            })
            .collect::<Vec<_>>();
        out.push_str(&table(&["MODEL KEY", "NAME"], &rows));
        out.push('\n');
    }
    out
}

fn notes(data: &Value) -> String {
    let notes = array(data, "notes");
    if notes.is_empty() {
        return "no notes found".into();
    }
    table(
        &["ID", "RESOURCE", "PREVIEW"],
        &notes
            .iter()
            .map(|n| {
                vec![
                    field(n, "id"),
                    field(n, "resource"),
                    n["text"].as_str().unwrap_or("").chars().take(80).collect(),
                ]
            })
            .collect::<Vec<_>>(),
    )
}

fn note(data: &Value) -> String {
    let note = &data["note"];
    let mut out = format!(
        "id: {}\nresource: {}\n",
        field(note, "id"),
        field(data, "resource")
    );
    if note["sourceLine"].is_number() {
        out.push_str(&format!("line: {}\n", field(note, "sourceLine")));
    }
    if let Some(quote) = note["originalText"].as_str().filter(|s| !s.is_empty()) {
        out.push_str(&format!("quote: {quote}\n"));
    }
    for image in array(note, "images") {
        if let Some(path) = image["path"].as_str() {
            out.push_str(&format!("image: {path}\n"));
        }
    }
    out.push_str(&format!("\n{}", note["text"].as_str().unwrap_or("")));
    out
}

fn collections(data: &Value) -> String {
    let items = array(data, "items");
    if items.is_empty() {
        return "no collections available".into();
    }
    table(
        &["ID", "TYPE", "NAME", "SIZE", "DOWNLOADS"],
        &items
            .iter()
            .map(|item| {
                vec![
                    field(item, "id"),
                    field(item, "type"),
                    field(item, "name"),
                    bytes(item["size"].as_u64().unwrap_or(0)),
                    field(item, "downloads"),
                ]
            })
            .collect::<Vec<_>>(),
    )
}

fn collection(item: &Value) -> String {
    let mut out = format!(
        "{}\n  id: {}\n  type: {}\n  size: {}\n  files: {}\n  downloads: {}\n",
        field(item, "name"),
        field(item, "id"),
        field(item, "type"),
        bytes(item["size"].as_u64().unwrap_or(0)),
        field(item, "files"),
        field(item, "downloads")
    );
    if let Some(rel) = item["rel"].as_str().filter(|s| !s.is_empty()) {
        out.push_str(&format!("  scope: {rel}\n"));
    }
    if let Some(description) = item["description"].as_str().filter(|s| !s.is_empty()) {
        out.push_str(&format!("\n{description}\n"));
    }
    out
}

fn graph_status(data: &Value) -> String {
    let mut out = format!(
        "{}\n  graph: {}\n",
        field(data, "message"),
        field(data, "graphPath")
    );
    let built = array(data, "built");
    if !built.is_empty() {
        out.push_str("\nBuilt scopes:\n");
        for scope in built {
            out.push_str(&format!(
                "  {}\n",
                scope
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(whole library)")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn completed_scans_do_not_fall_back_to_json_or_lose_details() {
        let text = render(
            "scan",
            &json!({"rel":"Book", "md":"Book/content.md", "pages":2, "figures":1, "chars":30, "partial":false, "cancelled":false, "message":null}),
        );
        assert!(text.contains("Scan complete"));
        assert!(text.contains("Book/content.md"));
        assert!(!text.contains("\"pages\""));
    }

    #[test]
    fn partial_scans_show_error_and_resume_hint() {
        let text = render(
            "scan",
            &json!({"partial":true, "message":"provider failed", "failedPages":[2,4], "failures":[{"page":2,"message":"token limit"},{"page":4,"message":"provider failed"}]}),
        );
        assert!(text.contains("Incomplete"));
        assert!(text.contains("provider failed"));
        assert!(text.contains("resume"));
        assert!(text.contains("retry page 2: token limit"));
        assert!(text.contains("retry page 4: provider failed"));
    }

    #[test]
    fn table_cells_cannot_emit_control_sequences() {
        let text = table(&["NAME"], &[vec!["\x1b[31mbook\nother".into()]]);
        assert!(!text.contains('\x1b'));
        assert!(text.contains("book other"));
    }

    #[test]
    fn byte_units_are_binary_and_handle_large_files() {
        assert_eq!(bytes(1024), "1.0 KiB");
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1024u64.pow(4)), "1.0 TiB");
    }
}
