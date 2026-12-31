use std::sync::atomic::AtomicBool;
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;

use crate::error::{OcrError, Result};

pub const ENDPOINT: &str = "https://opencode.ai/zen/go/v1/chat/completions";
pub const MODEL: &str = "mimo-v2.5";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

pub const REGION_PROMPT: &str = "Transcribe the text content of this image exactly as printed. \
If it contains a mathematical formula, output it in LaTeX. \
Output ONLY the transcription, with no preamble, commentary, or markdown code fences.";

pub const IMAGE_ANALYSIS_PROMPT: &str = "Describe all visible content in this image accurately and in detail. For figures, charts, and other visual assets, include the asset type, axes, legends, labels, values and trends, spatial relationships, and notable details. For tables, include headers, row and column structure, and all visible cell values. Do not add a preamble. Do not infer unsupported facts. Output plain text only, suitable directly as Markdown image alt metadata.";

#[derive(Debug, Deserialize)]
struct Choice {
    message: Message,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Message {
    content: serde_json::Value,
    #[serde(default)]
    refusal: Option<String>,
}

/// Accept both ordinary OpenAI and api.cline.bot's data-wrapped responses.
#[derive(Debug, Deserialize)]
struct ChatResponse {
    #[serde(flatten)]
    payload: ChoicePayload,
    #[serde(default)]
    success: Option<bool>,
    #[serde(default)]
    error: Option<ErrorBody>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ChoicePayload {
    Flat { choices: Vec<Choice> },
    Enveloped { data: InnerEnvelope },
}

#[derive(Debug, Deserialize)]
struct InnerEnvelope {
    choices: Vec<Choice>,
}

#[derive(Debug, Deserialize)]
struct ErrorEnvelope {
    error: Option<ErrorBody>,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    message: Option<String>,
}

#[must_use]
pub fn ocr_agent() -> ureq::Agent {
    ureq::config::Config::builder()
        .timeout_per_call(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

/// Complete one crop, using a throwaway connection. Prefer a shared agent.
pub fn ocr_region(
    png_bytes: &[u8],
    api_key: &str,
    endpoint: &str,
    model: &str,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    ocr_region_with(&ocr_agent(), png_bytes, api_key, endpoint, model, cancel)
}

pub fn ocr_region_with(
    agent: &ureq::Agent,
    png_bytes: &[u8],
    api_key: &str,
    endpoint: &str,
    model: &str,
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    ocr_region_with_prompt(
        agent,
        png_bytes,
        api_key,
        endpoint,
        model,
        REGION_PROMPT,
        &[],
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn ocr_region_with_prompt(
    agent: &ureq::Agent,
    image_bytes: &[u8],
    api_key: &str,
    endpoint: &str,
    model: &str,
    prompt: &str,
    headers: &[(String, String)],
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    crate::completion::retry_completion(
        || {
            ocr_region_attempt(
                agent,
                image_bytes,
                api_key,
                endpoint,
                model,
                prompt,
                headers,
                cancel,
            )
        },
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ocr_region_attempt(
    agent: &ureq::Agent,
    image_bytes: &[u8],
    api_key: &str,
    endpoint: &str,
    model: &str,
    prompt: &str,
    headers: &[(String, String)],
    cancel: Option<&AtomicBool>,
) -> Result<String> {
    if crate::completion::flag_set(cancel) {
        return Err(OcrError::Cancelled);
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(image_bytes);
    let mime = crate::client::image_mime(image_bytes);
    let body = serde_json::json!({
        "model": model, "temperature": 0.0, "max_tokens": 4096,
        "thinking": { "type": "disabled" },
        "messages": [{ "role": "user", "content": [
            { "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{b64}") } },
            { "type": "text", "text": prompt }
        ] }]
    });
    let mut request = agent
        .post(endpoint)
        .header("Content-Type", "application/json");
    if !api_key.is_empty() {
        request = request.header("Authorization", &format!("Bearer {api_key}"));
    }
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let mut response = request
        .send(body.to_string())
        .map_err(|e| OcrError::Transport(format!("request failed: {e}")))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| OcrError::Transport(format!("response read failed: {e}")))?;
    if status != 200 {
        let message = serde_json::from_str::<ErrorEnvelope>(&text)
            .ok()
            .and_then(|body| body.error)
            .and_then(|body| body.message)
            .unwrap_or_else(|| text.chars().take(160).collect());
        return Err(OcrError::Provider {
            message: format!("server error ({status}): {message}"),
            retryable: matches!(status, 408 | 409 | 425 | 429) || status >= 500,
        });
    }
    decode_response(&text)
}

fn decode_response(body: &str) -> Result<String> {
    let response: ChatResponse = serde_json::from_str(body).map_err(|e| OcrError::Provider {
        message: format!("invalid completion response JSON: {e}"),
        retryable: true,
    })?;
    if response.success == Some(false) || response.error.is_some() {
        return Err(OcrError::provider(response.error.and_then(|error| error.message)
            .unwrap_or_else(|| "the completion provider reported a failure".to_string())));
    }
    let choices = match response.payload {
        ChoicePayload::Flat { choices } => choices,
        ChoicePayload::Enveloped { data } => data.choices,
    };
    let choice = choices
        .into_iter()
        .next()
        .ok_or_else(|| OcrError::Provider {
            message: "invalid completion response: no assistant choice".to_string(),
            retryable: true,
        })?;
    if choice.finish_reason.as_deref() == Some("error") {
        return Err(OcrError::provider("the completion provider reported a failure"));
    }
    if choice.finish_reason.as_deref() == Some("length") {
        return Err(OcrError::Provider { message: "the model reached its output token limit; choose a model/prompt that can complete the crop".to_string(), retryable: false });
    }
    if choice.finish_reason.as_deref() == Some("content_filter")
        || choice
            .message
            .refusal
            .as_ref()
            .is_some_and(|text| !text.trim().is_empty())
    {
        return Err(OcrError::Provider {
            message: "the provider refused the completion (content filter)".to_string(),
            retryable: false,
        });
    }
    let text = match choice.message.content {
        serde_json::Value::String(text) => text,
        serde_json::Value::Null => String::new(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("type").and_then(|value| value.as_str()) == Some("text"))
            .filter_map(|part| part.get("text").and_then(|value| value.as_str()))
            .collect::<String>(),
        _ => {
            return Err(OcrError::Provider {
                message: "invalid assistant text content".to_string(),
                retryable: true,
            })
        }
    };
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flat_openai_envelope() {
        assert_eq!(
            decode_response(r#"{"choices":[{"message":{"content":"hello world"}}]}"#).unwrap(),
            "hello world"
        );
    }

    #[test]
    fn parses_cline_enveloped_response() {
        assert_eq!(
            decode_response(
                r#"{"data":{"choices":[{"message":{"content":"hello cline"}}]},"success":true}"#
            )
            .unwrap(),
            "hello cline"
        );
    }

    #[test]
    fn empty_success_is_distinct_from_invalid_response() {
        assert_eq!(
            decode_response(r#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#)
                .unwrap(),
            ""
        );
        for body in [
            "not json",
            r#"{"choices":[]}"#,
            r#"{"error":{"message":"bad"}}"#,
        ] {
            assert!(matches!(
                decode_response(body),
                Err(OcrError::Provider { .. })
            ));
        }
    }

    #[test]
    fn explicit_provider_failure_cannot_be_an_empty_success() {
        for body in [
            r#"{"success":false,"data":{"choices":[{"message":{"content":""}}]}}"#,
            r#"{"error":{"message":"503 unavailable"},"choices":[{"message":{"content":null}}]}"#,
            r#"{"choices":[{"message":{"content":null},"finish_reason":"error"}]}"#,
        ] {
            assert!(matches!(decode_response(body), Err(OcrError::Provider { .. })));
        }
    }

    #[test]
    fn truncated_text_is_never_completed() {
        let result = decode_response(
            r#"{"choices":[{"message":{"content":"unfinished text"},"finish_reason":"length"}]}"#,
        );
        assert!(matches!(
            result,
            Err(OcrError::Provider {
                retryable: false,
                ..
            })
        ));
    }
}
