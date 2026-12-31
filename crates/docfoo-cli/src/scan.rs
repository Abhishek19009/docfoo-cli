use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use base64::Engine as _;
use docfoo_ocr::{CompletionClient, ImageAnalysisOptions, ImportOptions, ImportOutput, Progress};

use crate::error::{CliError, Result};
use crate::sidecar::{CompletionRequest, SidecarClient, SidecarError, DEFAULT_TIMEOUT};
use crate::workspace::Workspace;

pub struct SidecarCompletionClient {
    sidecar: Arc<SidecarClient>,
    reasoning: String,
}

impl SidecarCompletionClient {
    pub fn new(sidecar: Arc<SidecarClient>) -> Self {
        Self::with_reasoning(sidecar, "off")
    }

    pub fn with_reasoning(sidecar: Arc<SidecarClient>, reasoning: &str) -> Self {
        Self {
            sidecar,
            reasoning: reasoning.to_string(),
        }
    }
}

impl CompletionClient for SidecarCompletionClient {
    fn complete_image(
        &self,
        model: &str,
        prompt: &str,
        image: &[u8],
        mime: &str,
        cancel: Option<&AtomicBool>,
    ) -> docfoo_ocr::Result<String> {
        let data = base64::engine::general_purpose::STANDARD.encode(image);
        let messages = vec![serde_json::json!({
            "role": "user",
            "content": [
                { "type": "text", "text": prompt },
                { "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{data}") } }
            ]
        })];
        let mut request = CompletionRequest::new(model, messages);
        request.max_tokens = Some(8192);
        request.allow_empty_response = true;
        request.reasoning = Some(self.reasoning.clone());
        self.sidecar
            .complete(request, cancel, None, DEFAULT_TIMEOUT)
            .map_err(bridge_failure)
    }
}

fn bridge_failure(error: SidecarError) -> docfoo_ocr::OcrError {
    match error {
        SidecarError::Cancelled => docfoo_ocr::OcrError::Cancelled,
        SidecarError::Transport(message) | SidecarError::Spawn(message) => {
            docfoo_ocr::OcrError::Transport(message)
        }
        SidecarError::Model(message) => docfoo_ocr::OcrError::provider(message),
    }
}

pub struct ScanRequest<'a> {
    pub file: &'a Path,
    pub text_model: &'a str,
    /// `None` disables figure/table analysis.
    pub figure_model: Option<&'a str>,
    /// Shared by region OCR and figure/table analysis; CLI defaults to off.
    pub reasoning: &'a str,
    pub analysis_prompt: Option<&'a str>,
    pub prompt: Option<&'a str>,
    pub concurrency: usize,
    pub no_layout: bool,
    pub destination: &'a str,
    pub pages: Option<Vec<u32>>,
    pub cancel: Arc<AtomicBool>,
}

pub fn run_scan(
    workspace: &Workspace,
    request: ScanRequest,
    sidecar: Arc<SidecarClient>,
    progress: &mut dyn FnMut(Progress),
) -> Result<ImportOutput> {
    let resources_root = workspace.resources_dir();
    let (_, output_dir) =
        crate::resources::read::resolve_rel(&resources_root, request.destination)?;
    std::fs::create_dir_all(&output_dir)?;

    let client: Arc<dyn CompletionClient> = Arc::new(SidecarCompletionClient::with_reasoning(
        sidecar,
        request.reasoning,
    ));
    let mut options = ImportOptions::new(client);
    options.ocr_model = request.text_model.to_string();
    if let Some(prompt) = request.prompt {
        if !prompt.trim().is_empty() {
            options.ocr_prompt = prompt.trim().to_string();
        }
    }
    options.analysis = request.figure_model.map(|model| ImageAnalysisOptions {
        model: model.to_string(),
        prompt: request
            .analysis_prompt
            .map(str::to_string)
            .filter(|prompt| !prompt.trim().is_empty())
            .unwrap_or_else(|| docfoo_ocr::ocr::IMAGE_ANALYSIS_PROMPT.to_string()),
    });
    options.no_layout = request.no_layout;
    options.concurrency = request.concurrency.clamp(1, 40);
    options.models_dir = workspace.models_dir.clone();
    options.output_dir = output_dir;
    options.pages = request.pages;
    options.cancel = Some(request.cancel);

    docfoo_ocr::run_import(request.file, &options, progress)
        .map_err(|error| CliError::Message(error.to_string()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn destinations_are_validated_instead_of_silently_rewritten() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let resolve = |destination| crate::resources::read::resolve_rel(root, destination);
        assert_eq!(resolve("").unwrap().1, root);
        assert_eq!(resolve("Papers/研究").unwrap().1, root.join("Papers/研究"));
        assert_eq!(resolve("Papers\\Sub").unwrap().0, "Papers/Sub");
        for path in ["../evil", "a/../../b", "weird:name", "/absolute"] {
            assert!(resolve(path).is_err());
        }
    }
}
