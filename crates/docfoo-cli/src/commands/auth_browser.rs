use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use serde_json::{json, Value};

use crate::sidecar::SidecarError;

type Result<T> = std::result::Result<T, SidecarError>;

pub(super) struct BrowserLogin {
    no_browser: bool,
    prompt: Option<Value>,
    input: String,
}

impl BrowserLogin {
    pub(super) fn new(no_browser: bool) -> Result<Self> {
        enable_raw_mode()
            .map_err(|_| SidecarError::Transport("could not prepare the login terminal".into()))?;
        Ok(Self {
            no_browser,
            prompt: None,
            input: String::new(),
        })
    }

    pub(super) fn event(&mut self, frame: &Value) -> Result<Option<Value>> {
        match frame["type"].as_str() {
            Some("auth_event") => {
                let event = &frame["event"];
                match event["type"].as_str() {
                    Some("auth_url") => {
                        self.url(event["url"].as_str().unwrap_or_default())?;
                        line(event["instructions"].as_str().unwrap_or_default())?;
                    }
                    Some("device_code") => {
                        self.url(event["verificationUri"].as_str().unwrap_or_default())?;
                        line(&format!(
                            "Device code: {}",
                            event["userCode"].as_str().unwrap_or_default()
                        ))?;
                    }
                    Some("info" | "progress") => {
                        line(event["message"].as_str().unwrap_or_default())?;
                        if let Some(links) = event["links"].as_array() {
                            for link in links {
                                self.url(link["url"].as_str().unwrap_or_default())?;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("auth_prompt") => {
                line(
                    frame["prompt"]["message"]
                        .as_str()
                        .unwrap_or("Login input:"),
                )?;
                if let Some(options) = frame["prompt"]["options"].as_array() {
                    for (index, option) in options.iter().enumerate() {
                        line(&format!(
                            "  {}. {}",
                            index + 1,
                            option["label"].as_str().unwrap_or_default()
                        ))?;
                    }
                    line("Enter a number (Enter = 1). Input is hidden; Esc/Ctrl+C cancels.")?;
                } else {
                    line("Input is hidden. Enter submits; Esc/Ctrl+C cancels. Browser callbacks finish automatically.")?;
                }
                self.prompt = Some(frame.clone());
                self.input.clear();
            }
            Some("auth_prompt_cancel")
                if self
                    .prompt
                    .as_ref()
                    .is_some_and(|p| p["promptId"] == frame["promptId"]) =>
            {
                self.prompt = None;
                self.input.clear();
            }
            _ => {}
        }
        // Poll rather than blocking: a callback can cancel a pending manual-code prompt.
        while event::poll(Duration::ZERO).map_err(input_error)? {
            let Event::Key(key) = event::read().map_err(input_error)? else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if key.code == KeyCode::Esc
                || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c'))
            {
                return Err(SidecarError::Cancelled);
            }
            let Some(prompt) = &self.prompt else {
                continue;
            };
            match key.code {
                KeyCode::Backspace => {
                    self.input.pop();
                }
                KeyCode::Char(c) if !c.is_control() && self.input.len() < 16 * 1024 => {
                    self.input.push(c)
                }
                KeyCode::Enter => {
                    let value = if prompt["prompt"]["type"] == "select" {
                        let options = prompt["prompt"]["options"].as_array().ok_or_else(|| {
                            SidecarError::Transport("invalid OAuth choices".into())
                        })?;
                        let index = if self.input.is_empty() {
                            Some(0)
                        } else {
                            self.input
                                .parse::<usize>()
                                .ok()
                                .and_then(|n| n.checked_sub(1))
                        };
                        let Some(option) = index.and_then(|i| options.get(i)) else {
                            line("Enter a valid choice number.")?;
                            self.input.clear();
                            return Ok(None);
                        };
                        option["id"].as_str().unwrap_or_default().to_string()
                    } else {
                        self.input.clone()
                    };
                    let answer = json!({"promptId":prompt["promptId"], "value":value});
                    self.prompt = None;
                    self.input.clear();
                    line("Submitted. Waiting for provider…")?;
                    return Ok(Some(answer));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    fn url(&self, url: &str) -> Result<()> {
        // Never pass arbitrary URI schemes or control characters to an OS handler.
        if !(url.starts_with("https://") || url.starts_with("http://"))
            || url.chars().any(char::is_control)
        {
            return Err(SidecarError::Transport(
                "provider returned an invalid login URL".into(),
            ));
        }
        line(&format!(
            "Open this URL in the browser/account you want to use:\r\n{url}"
        ))?;
        if !self.no_browser && open_browser(url).is_err() {
            line("Could not open the browser. Open the URL above manually.")?;
        }
        Ok(())
    }
}

impl Drop for BrowserLogin {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

fn input_error(_: std::io::Error) -> SidecarError {
    SidecarError::Transport("could not read the login terminal".into())
}

fn line(text: &str) -> Result<()> {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    write!(std::io::stderr(), "{}\r\n", clean.replace('\n', "\r\n")).map_err(input_error)
}

fn open_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = Command::new("rundll32.exe");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
