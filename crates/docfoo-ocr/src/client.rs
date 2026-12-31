use std::sync::atomic::AtomicBool;

use crate::error::Result;

pub trait CompletionClient: Send + Sync {
    fn complete_image(
        &self,
        model: &str,
        prompt: &str,
        image: &[u8],
        mime: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<String>;
}

#[must_use]
pub fn image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else {
        "image/jpeg"
    }
}

pub struct HttpCompletionClient {
    endpoint: String,
    api_key: String,
    headers: Vec<(String, String)>,
    agent: ureq::Agent,
}

impl HttpCompletionClient {
    #[must_use]
    pub fn new(endpoint: impl Into<String>, api_key: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            api_key: api_key.into(),
            headers: Vec::new(),
            agent: crate::ocr::ocr_agent(),
        }
    }

    #[must_use]
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Self {
        self.headers = headers;
        self
    }
}

impl CompletionClient for HttpCompletionClient {
    fn complete_image(
        &self,
        model: &str,
        prompt: &str,
        image: &[u8],
        _mime: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<String> {
        crate::ocr::ocr_region_attempt(
            &self.agent,
            image,
            &self.api_key,
            &self.endpoint,
            model,
            prompt,
            &self.headers,
            cancel,
        )
    }
}
