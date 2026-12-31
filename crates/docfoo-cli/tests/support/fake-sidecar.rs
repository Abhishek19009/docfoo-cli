use std::io::{BufRead, Write};

use serde_json::{json, Value};

fn main() {
    let delay_ms: u64 = env_number("FAKE_SIDECAR_DELAY_MS");
    let exit_after: u64 = env_number("FAKE_SIDECAR_EXIT_AFTER");
    let fail = std::env::var("FAKE_SIDECAR_FAIL").is_ok();
    let empty = std::env::var("FAKE_SIDECAR_EMPTY").is_ok();
    let malformed = std::env::var("FAKE_SIDECAR_MALFORMED").is_ok();
    let reasoning = std::env::var("FAKE_SIDECAR_REASONING").ok();
    let mut synthesis_count = 0u64;
    let mut completion_count = 0u64;
    let token_limit_calls: Vec<u64> = std::env::var("FAKE_SIDECAR_TOKEN_LIMIT_CALLS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|part| part.trim().parse().ok())
        .collect();

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out, "{}", json!({ "type": "ready", "version": "fake" }));
    let _ = out.flush();

    let stdin = std::io::stdin();
    let mut count = 0u64;
    let mut pending_login = None;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Ok(path) = std::env::var("FAKE_SIDECAR_AGENT_LOG") {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            writeln!(
                file,
                "{}",
                std::env::var("DOCFOO_AGENT_DIR").unwrap_or_default()
            )
            .unwrap();
        }
        count += 1;
        if exit_after > 0 && count >= exit_after {
            std::process::exit(0);
        }
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
        if let Some(path) = std::env::var_os("FAKE_SIDECAR_WAIT_FOR") {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !std::path::Path::new(&path).exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(
                std::path::Path::new(&path).exists(),
                "test barrier timed out before release"
            );
        }
        let request_id = value.get("requestId").cloned().unwrap_or(Value::Null);
        match value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "ping" => emit(&mut out, json!({ "type": "pong", "requestId": request_id })),
            "cancel" => {}
            "models" => {
                if std::env::var_os("FAKE_SIDECAR_REQUIRE_REFRESH").is_some()
                    && value["refresh"] != true
                {
                    emit(
                        &mut out,
                        json!({"type":"models_response", "requestId":request_id, "success":false, "error":"fixture requires explicit refresh"}),
                    );
                } else {
                    emit(
                        &mut out,
                        json!({ "type": "models_response", "requestId": request_id, "success": true, "providers": providers() }),
                    );
                }
            }
            "auth_status" => {
                let wanted = value.get("provider").and_then(Value::as_str);
                let list: Vec<Value> = providers()
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter(|item| wanted.is_none_or(|w| item["id"] == w))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                emit(
                    &mut out,
                    json!({ "type": "auth_status_response", "requestId": request_id, "success": true, "providers": list }),
                )
            }
            "auth_set" => emit(
                &mut out,
                json!({ "type": "auth_set_response", "requestId": request_id, "success": true }),
            ),
            "auth_login" => {
                pending_login = Some(request_id.clone());
                emit(
                    &mut out,
                    json!({"type":"auth_event", "requestId":request_id, "event":{"type":"auth_url", "url":"https://example.invalid/login"}}),
                );
                let prompt = if std::env::var_os("FAKE_SIDECAR_OAUTH_SELECT").is_some() {
                    json!({"type":"select", "message":"Choose login", "options":[{"id":"browser", "label":"Browser"}, {"id":"device", "label":"Device"}]})
                } else {
                    json!({"type":"manual_code", "message":"Offline code"})
                };
                emit(
                    &mut out,
                    json!({"type":"auth_prompt", "requestId":request_id, "promptId":"prompt-1", "prompt":prompt}),
                );
                if std::env::var_os("FAKE_SIDECAR_OAUTH_CALLBACK").is_some() {
                    pending_login = None;
                    emit(
                        &mut out,
                        json!({"type":"auth_prompt_cancel", "requestId":request_id, "promptId":"prompt-1"}),
                    );
                    emit(
                        &mut out,
                        json!({"type":"auth_login_response", "requestId":request_id, "success":true}),
                    );
                }
            }
            "auth_input" => {
                if let Some(login_id) = pending_login.take() {
                    let success = value["loginRequestId"] == login_id
                        && value["promptId"] == "prompt-1"
                        && (value["value"] == "offline-code" || value["value"] == "device");
                    emit(
                        &mut out,
                        json!({"type":"auth_prompt_cancel", "requestId":login_id, "promptId":"prompt-1"}),
                    );
                    emit(
                        &mut out,
                        json!({"type":"auth_login_response", "requestId":login_id, "success":success}),
                    );
                }
            }
            "auth_logout" => emit(
                &mut out,
                json!({ "type": "auth_logout_response", "requestId": request_id, "success": true }),
            ),
            "complete" => {
                completion_count += 1;
                if let Ok(path) = std::env::var("FAKE_SIDECAR_CALL_LOG") {
                    let mut file = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .unwrap();
                    writeln!(file, "complete").unwrap();
                }
                let text = if empty {
                    String::new()
                } else if request_contains(&value, "EVIDENCE:") {
                    synthesis_count += 1;
                    format!("Synthesized answer #{synthesis_count}. [S1]")
                } else {
                    "fake completion".to_string()
                };
                if value.get("stream").and_then(Value::as_bool) == Some(true) {
                    emit(
                        &mut out,
                        json!({ "type": "stream_delta", "requestId": request_id, "text": text }),
                    );
                }
                if reasoning
                    .as_deref()
                    .is_some_and(|expected| value["reasoning"].as_str() != Some(expected))
                {
                    emit(
                        &mut out,
                        json!({ "type": "complete_response", "requestId": request_id, "success": false, "error": "unexpected reasoning level" }),
                    );
                } else if token_limit_calls.contains(&completion_count) {
                    emit(
                        &mut out,
                        json!({ "type": "complete_response", "requestId": request_id, "success": false, "error": "the model reached its output token limit; choose a model/prompt that can complete the crop" }),
                    );
                } else if malformed {
                    emit(
                        &mut out,
                        json!({ "type": "complete_response", "requestId": request_id, "success": true }),
                    );
                } else if empty && value["allowEmptyResponse"] != true {
                    emit(
                        &mut out,
                        json!({ "type": "complete_response", "requestId": request_id, "success": false, "error": "empty response" }),
                    );
                } else if fail {
                    emit(
                        &mut out,
                        json!({ "type": "complete_response", "requestId": request_id, "success": false, "error": "fake failure" }),
                    );
                } else {
                    emit(
                        &mut out,
                        json!({ "type": "complete_response", "requestId": request_id, "success": true, "text": text }),
                    );
                }
            }
            _ => {}
        }
    }
}

fn env_number(name: &str) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

/// True when any string message content contains `needle`.
fn request_contains(value: &Value, needle: &str) -> bool {
    value
        .get("messages")
        .and_then(Value::as_array)
        .map(|messages| {
            messages.iter().any(|message| {
                message
                    .get("content")
                    .and_then(Value::as_str)
                    .map(|content| content.contains(needle))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn emit(out: &mut impl Write, value: Value) {
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn providers() -> Value {
    json!([
        {
            "id": "fake-provider",
            "name": "Fake Provider",
            "configured": true,
            "source": "stored",
            "modelCount": 2,
            "loginMethods": ["api_key", "oauth"],
            "models": [
                {
                    "id": "fake-model",
                    "name": "Fake Model",
                    "contextWindow": 128000,
                    "maxTokens": 8192,
                    "api": "openai-completions",
                    "input": ["text", "image"],
                    "reasoning": true
                },
                { "id": "other/model", "name": "Slashed Model" }
            ]
        },
        {
            "id": "unconfigured",
            "name": "Unconfigured",
            "configured": false,
            "modelCount": 1,
            "loginMethods": ["api_key"],
            "models": [{ "id": "lonely", "name": "Text Only", "input": ["text"], "reasoning": false, "contextWindow": 32768, "maxTokens": 4096 }]
        },
        {
            "id": "empty-provider",
            "name": "Empty Catalog Provider",
            "configured": false,
            "modelCount": 0,
            "loginMethods": ["oauth"],
            "models": []
        }
    ])
}
