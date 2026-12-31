use std::io::{IsTerminal, Read};

use serde_json::json;

use crate::cli::AuthArgs;
use crate::error::{CliError, Result};
use crate::output::{self, OutputFormat};
use crate::sidecar::Sidecar;
use crate::workspace::Workspace;

pub fn run(format: OutputFormat, workspace: &Workspace, args: &AuthArgs) -> Result<()> {
    let workspace_display = workspace.root.display().to_string();
    if let Some(provider) = &args.set {
        // Validate input before discovering/starting a sidecar or creating files.
        let key = match &args.key {
            Some(key) => key.clone(),
            None if args.key_stdin => read_secret(std::io::stdin().lock())?,
            None if format.is_json() || !std::io::stdin().is_terminal() => return Err(CliError::Usage("non-interactive authentication requires --key-stdin (preferred) or --key; no prompt was opened".into())),
            None => rpassword::prompt_password(format!("API key for {provider}: ")).map_err(|error| CliError::Message(format!("could not read the API key: {error}")))?,
        };
        let key = validate_secret(&key)?;
        let mut sidecar = Sidecar::locate(workspace)?;
        sidecar.client()?.auth_set(provider, key)?;
        return output::success(
            format,
            "auth",
            &workspace_display,
            json!({"provider":provider, "saved":true, "profile":workspace.profile}),
        );
    }
    if args.login.is_some()
        && (format.is_json() || !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal())
    {
        return Err(CliError::Usage("browser login requires an interactive terminal and does not support --json; use auth --set PROVIDER --key-stdin for API-key automation".into()));
    }
    let mut sidecar = Sidecar::locate(workspace)?;
    if let Some(provider) = &args.login {
        let client = sidecar.client()?;
        let cancel = crate::interrupt::install()?;
        eprintln!("Signing in to {provider} with auth profile '{}'. Choose the intended account in your browser.", workspace.profile);
        {
            let mut ui = super::auth_browser::BrowserLogin::new(args.no_browser)?;
            client.auth_login(provider, &cancel, &mut |event| ui.event(event))?;
        }
        return output::success(
            format,
            "auth",
            &workspace_display,
            json!({"provider":provider, "loggedIn":true, "profile":workspace.profile}),
        );
    }
    if args.status {
        let providers = sidecar.client()?.auth_status(args.provider.as_deref())?;
        return output::success(
            format,
            "auth",
            &workspace_display,
            json!({"providers":providers, "profile":workspace.profile, "agentDir":workspace.agent_dir.display().to_string()}),
        );
    }
    if let Some(provider) = &args.logout {
        sidecar.client()?.auth_logout(provider)?;
        return output::success(
            format,
            "auth",
            &workspace_display,
            json!({"provider":provider, "removed":true, "profile":workspace.profile}),
        );
    }
    Err(CliError::Usage(
        "auth needs --status, --set, --login or --logout".into(),
    ))
}

fn read_secret(reader: impl Read) -> Result<String> {
    const MAX_BYTES: u64 = 16 * 1024;
    let mut bytes = Vec::new();
    reader.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(CliError::Usage("API key input is too long".into()));
    }
    String::from_utf8(bytes).map_err(|_| CliError::Usage("API key input must be UTF-8".into()))
}

fn validate_secret(key: &str) -> Result<&str> {
    let key = key.trim();
    if key.is_empty() {
        return Err(CliError::Usage("no API key entered".into()));
    }
    if key.chars().any(char::is_control) {
        return Err(CliError::Usage(
            "API key must be a single line with no control characters".into(),
        ));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_input_is_bounded_and_never_in_error_text() {
        assert_eq!(read_secret(&b"secret\n"[..]).unwrap(), "secret\n");
        assert!(read_secret(vec![b'x'; 16 * 1024 + 1].as_slice()).is_err());
        assert!(validate_secret("   ").is_err());
        assert_eq!(validate_secret(" secret\n").unwrap(), "secret");
        let error = validate_secret("secret\nother").unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }
}
