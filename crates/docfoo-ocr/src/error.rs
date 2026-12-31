/// Result alias for the crate.
pub type Result<T> = std::result::Result<T, OcrError>;

/// Pipeline errors, all user-friendly.
#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    /// The input document could not be read (bad PDF, missing file, …).
    #[error("{0}")]
    Input(String),

    #[error("{0}")]
    MissingDependency(String),

    /// Layout detection failed for a page.
    #[error("Layout detection failed on page {page}: {message}")]
    LayoutInference { page: u32, message: String },

    /// The OCR request failed for a page after all retries.
    #[error("OCR failed on page {page}: {message}")]
    OcrPage { page: u32, message: String },

    #[error("the model returned no usable text")]
    EmptyResponse,

    /// A provider failure, distinct from a successful empty completion.
    #[error("{message}")]
    Provider { message: String, retryable: bool },

    /// A network/timeout failure talking to the completion provider.
    #[error("{0}")]
    Transport(String),

    /// The user stopped an in-flight OCR request.
    #[error("OCR stopped")]
    Cancelled,

    /// The output could not be written.
    #[error("Could not save the result: {0}")]
    Output(String),

    /// Anything else, already user-friendly.
    #[error("{0}")]
    Other(String),
}

impl OcrError {
    pub fn provider(message: impl Into<String>) -> Self {
        let message = message.into();
        let lower = message.to_lowercase();
        static STATUS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let status = STATUS.get_or_init(|| regex::Regex::new(
            r"(?i)(?:^\s*|\bhttp(?:\s+status)?[\s:=-]*|\bstatus(?:\s+code)?[\s:=-]*|\bserver error\s*\()([45]\d\d)\b"
        ).expect("valid HTTP status pattern"))
            .captures(&message)
            .and_then(|found| found[1].parse::<u16>().ok());
        let permanent = [
            "unknown model", "model not found", "bad model", "no vision",
            "missing model", "missing messages", "missing requestid", "missing prompt",
            "no usable user message", "image payload is missing", "no api implementation",
            "no api key", "api key was rejected", "invalid api key", "unauthorized",
            "forbidden", "authentication", "unsupported", "does not support",
            "not supported", "invalid request", "invalid parameter", "invalid argument",
            "output token limit", "context length", "context window", "content filter",
        ].iter().any(|needle| lower.contains(needle));
        let retryable = match status {
            Some(code) => matches!(code, 408 | 409 | 425 | 429) || code >= 500,
            None => !permanent,
        };
        Self::Provider { message, retryable }
    }

    pub(crate) fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) | Self::Provider { retryable: true, .. } => true,
            // Keep third-party clients using the historical variant working.
            Self::OcrPage { message, .. } => Self::provider(message.clone()).is_retryable(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_transient_and_permanent_provider_errors() {
        for message in ["429 Too many requests", "HTTP 503 unavailable", "server error (502): down", "fetch failed — ECONNREFUSED", "provider unavailable"] {
            assert!(OcrError::provider(message).is_retryable(), "{message}");
        }
        for message in ["401 unauthorized", "403 forbidden", "400 Invalid request", "unknown model: x", "No API key for provider: x", "no API implementation for x", "the model reached its output token limit"] {
            assert!(!OcrError::provider(message).is_retryable(), "{message}");
        }
        assert!(!OcrError::EmptyResponse.is_retryable());
        assert!(!matches!(OcrError::provider("empty response after network failure"), OcrError::EmptyResponse));
    }
}
