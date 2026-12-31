use std::io::{IsTerminal, Write};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub quiet: bool,
    pub verbose: bool,
    pub no_color: bool,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();

pub fn configure(options: Options) {
    let _ = OPTIONS.set(options);
}

fn options() -> Options {
    OPTIONS.get().copied().unwrap_or_default()
}

pub fn colors_disabled() -> bool {
    options().no_color
        || std::env::var_os("NO_COLOR").is_some()
        || std::env::var("TERM").as_deref() == Ok("dumb")
}

/// Progress is opt-out, including downloads and setup, not just model work.
pub fn progress(message: impl std::fmt::Display) {
    if !options().quiet {
        diagnostic("", message);
    }
}

pub fn debug(message: impl std::fmt::Display) {
    if options().verbose {
        diagnostic("debug", message);
    }
}

/// Warnings are not progress: --quiet must not hide safety information.
pub fn warning(message: impl std::fmt::Display) {
    diagnostic("warning", message);
}

pub fn error(message: impl std::fmt::Display) {
    diagnostic("error", message);
}

fn diagnostic(label: &str, message: impl std::fmt::Display) {
    let stderr = std::io::stderr();
    let color = !colors_disabled() && stderr.is_terminal();
    let mut writer = stderr.lock();
    if label.is_empty() {
        let _ = writeln!(writer, "{message}");
    } else if color {
        let code = if label == "error" {
            31
        } else if label == "warning" {
            33
        } else {
            36
        };
        let _ = writeln!(writer, "\x1b[{code};1m{label}:\x1b[0m {message}");
    } else {
        let _ = writeln!(writer, "{label}: {message}");
    }
}

/// Streaming is diagnostic output; a closed stderr must not panic the process.
pub fn stream(text: &str) {
    if !options().quiet {
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(text.as_bytes());
        let _ = stderr.flush();
    }
}
