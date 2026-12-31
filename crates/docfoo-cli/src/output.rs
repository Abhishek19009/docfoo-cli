use std::io::Write;

use serde::Serialize;
use serde_json::Value;

use crate::error::{CliError, Result};

mod catalog;
pub mod human;
pub mod resources;

pub const SCHEMA: &str = "docfoo.cli/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Markdown,
    Slack,
    Json,
}

impl OutputFormat {
    pub fn is_json(self) -> bool {
        matches!(self, Self::Json)
    }
}

#[derive(Serialize)]
pub struct Envelope<'a> {
    pub ok: bool,
    pub schema: &'static str,
    pub command: &'a str,
    pub workspace: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorInfo>,
}

#[derive(Serialize)]
pub struct ErrorInfo {
    pub code: &'static str,
    pub message: String,
}

/// Write exactly the supplied text; propagate closed pipes instead of panicking.
pub fn write(text: &str) -> Result<()> {
    std::io::stdout().lock().write_all(text.as_bytes())?;
    Ok(())
}

/// Write text with exactly one terminating newline if it does not already have one.
pub fn text(text: &str) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        stdout.write_all(b"\n")?;
    }
    Ok(())
}

pub fn success(format: OutputFormat, command: &str, workspace: &str, data: Value) -> Result<()> {
    if format.is_json() {
        let envelope = Envelope {
            ok: true,
            schema: SCHEMA,
            command,
            workspace,
            data: Some(data),
            error: None,
        };
        text(&serde_json::to_string_pretty(&envelope)?)
    } else {
        text(&human::render(command, &data))
    }
}

pub fn error(format: OutputFormat, command: &str, workspace: &str, err: &CliError) -> Result<()> {
    if format.is_json() {
        let envelope = Envelope {
            ok: false,
            schema: SCHEMA,
            command,
            workspace,
            data: None,
            error: Some(ErrorInfo {
                code: err.code(),
                message: err.to_string(),
            }),
        };
        text(&serde_json::to_string_pretty(&envelope)?)
    } else {
        crate::terminal::error(err);
        Ok(())
    }
}
