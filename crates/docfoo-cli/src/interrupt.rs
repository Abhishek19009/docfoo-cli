use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::error::{CliError, Result};

pub fn install() -> Result<Arc<AtomicBool>> {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst)).map_err(|error| {
        CliError::Message(format!("could not register Ctrl-C cancellation: {error}"))
    })?;
    Ok(cancel)
}
