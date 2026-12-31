use std::ffi::OsString;
use std::process::ExitCode;

use clap::{ColorChoice, CommandFactory, FromArgMatches};

use docfoo_cli::cli::{Cli, Command};
use docfoo_cli::error::CliError;
use docfoo_cli::output::OutputFormat;
use docfoo_cli::{commands, output, terminal, workspace};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    let options = terminal::Options {
        quiet: args.iter().any(|arg| arg == "--quiet"),
        verbose: args.iter().any(|arg| arg == "--verbose"),
        no_color: args.iter().any(|arg| arg == "--no-color"),
    };
    let color = if options.no_color || terminal::colors_disabled() {
        ColorChoice::Never
    } else {
        ColorChoice::Auto
    };
    let parsed = Cli::command()
        .color(color)
        .try_get_matches_from(&args)
        .and_then(|matches| Cli::from_arg_matches(&matches));
    let cli = match parsed {
        Ok(cli) => cli,
        Err(error) => {
            terminal::configure(options);
            // Help/version are deliberately ordinary text, even with --json.
            if error.use_stderr() && wants_json(&args) {
                return failure(
                    OutputFormat::Json,
                    "cli",
                    "<unresolved>",
                    &CliError::Usage(error.to_string().trim().into()),
                );
            }
            let code = error.exit_code() as u8;
            if let Err(io_error) = error.print() {
                if io_error.kind() == std::io::ErrorKind::BrokenPipe {
                    return ExitCode::SUCCESS;
                }
                terminal::error(io_error);
                return ExitCode::FAILURE;
            }
            return ExitCode::from(code);
        }
    };
    terminal::configure(terminal::Options {
        quiet: cli.quiet,
        verbose: cli.verbose,
        no_color: cli.no_color,
    });
    let format = cli.output_format();
    let command = cli.command.name();

    // Shell scripts do not need a home directory, workspace or sidecar.
    if let Command::Completions(args) = &cli.command {
        return match commands::completions(args.shell) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(format, command, "<unresolved>", &error),
        };
    }
    let workspace =
        match workspace::resolve_from_env(cli.workspace.as_deref(), cli.profile.as_deref()) {
            Ok(workspace) => workspace,
            Err(error) => return failure(format, command, "<unresolved>", &error),
        };
    let workspace_display = workspace.root.display().to_string();
    terminal::debug(format!(
        "command={command}; workspace={workspace_display}; profile={}; platform={}-{}",
        workspace.profile,
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    match commands::dispatch(&cli, format, &workspace) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => failure(format, command, &workspace_display, &error),
    }
}

fn failure(format: OutputFormat, command: &str, workspace: &str, error: &CliError) -> ExitCode {
    if error.is_broken_pipe() {
        return ExitCode::SUCCESS;
    }
    if let Err(write_error) = output::error(format, command, workspace, error) {
        if write_error.is_broken_pipe() {
            return ExitCode::SUCCESS;
        }
        terminal::error(write_error);
    }
    ExitCode::from(error.exit_code() as u8)
}

fn wants_json(args: &[OsString]) -> bool {
    let args: Vec<_> = args.iter().take_while(|arg| *arg != "--").collect();
    args.iter()
        .any(|arg| **arg == "--json" || **arg == "--format=json")
        || args
            .windows(2)
            .any(|pair| *pair[0] == "--format" && *pair[1] == "json")
}
