use clap::CommandFactory;
use clap_complete::{generate, Shell};

use crate::error::Result;

pub fn run(shell: Shell) -> Result<()> {
    let mut command = crate::cli::Cli::command();
    let mut bytes = Vec::new();
    generate(shell, &mut command, "docfoo", &mut bytes);
    crate::output::write(&String::from_utf8_lossy(&bytes))
}
