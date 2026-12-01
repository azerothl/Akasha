//! Shared HTTP streaming helpers for LLM providers (OpenAI-compatible SSE, Anthropic SSE, Gemini).

use crate::provider::{CompletionResponse, ProviderError, TokenUsage};
use std::time::Duration;

/// Read an OpenAI-compatible `chat/completions` **SSE** body (`text/event-stream`):
/// lines `data: {...}` until `[DONE]`. Sends only `choices[0].delta.content` to `chunk_tx`.
/// `delta.reasoning_content` is accumulated separately in `CompletionResponse.thinking`.
fn apply_openai_delta(
    delta: &serde_json::Value,
    full_text: &mut String,
    reasoning_text: &mut String,
    chunk_tx: &std::sync::mpsc::Sender<String>,
) {
    if let Some(t) = delta.get("content").and_then(|v| v.as_str()) {
        if !t.is_empty() {
            full_text.push_str(t);
            let _ = chunk_tx.send(t.to_string());
        }
    }
    if let Some(t) = delta.get("reasoning_content").and_then(|v| v.as_str()) {
        if !t.is_empty() {
            reasoning_text.push_str(t);
        }
    }
}

pub async fn read_openai_compatible_sse_stream(
    resp: reqwest::Response,
    model_fallback: &str,
    chunk_tx: &std::sync::mpsc::Sender<String>,
) -> Result<CompletionResponse, ProviderError> {
    read_openai_sse_with_functions(resp, model_fallback, chunk_tx, &[]).await
}
async fn read_openai_sse_with_functions(
    mut resp: reqwest::Response,
    model_fallback: &str,
    chunk_tx: &std::sync::mpsc::Sender<String>,
    functions: &[String],
) -> Result<CompletionResponse, ProviderError> {
    if resp.status().as_u16() == 429 {
        return Err(ProviderError::RateLimit);
    }
    if resp.status().as_u16() == 401 {
        return Err(ProviderError::Auth("invalid API key".into()));
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let err_body = resp.text().await.unwrap_or_default();
        return Err(ProviderError::Api(format!("{} {}", status, err_body)));
    }

    let mut native_calls = crate::provider::NativeCalls::default();
    let mut pending = String::new();
    let mut utf8_pending = Vec::new();
    let mut full_text = String::new();
    let mut reasoning_text = String::new();
    let mut last_usage: Option<TokenUsage> = None;
    let mut model_used: Option<String> = None;
    let mut finish_reason: Option<String> = None;

    'sse_stream: loop {
        let chunk = resp.chunk().await.map_err(|e| {
            if e.is_timeout() {
                ProviderError::Timeout
            } else {
                ProviderError::Api(e.to_string())
            }
        })?;
        let Some(chunk) = chunk else { break };
        utf8_pending.extend_from_slice(&chunk);
        let valid = match std::str::from_utf8(&utf8_pending) {
            Ok(text) => text.len(),
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => return Err(ProviderError::Api("invalid stream UTF-8".into())),
        };
        pending.push_str(
            std::str::from_utf8(&utf8_pending[..valid])
                .map_err(|_| ProviderError::Api("invalid UTF-8".into()))?,
        );
        utf8_pending.drain(..valid);
        if pending.len() > 2 * 1024 * 1024 {
            return Err(ProviderError::Api("SSE event exceeds 2 MiB".into()));
        }
        while let Some(pos) = pending.find('\n') {
            let end = pos + 1;
            let line = pending[..pos].trim_end_matches('\r').trim().to_string();
            pending.drain(..end);
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let payload = match line.strip_prefix("data:") {
                Some(p) => p.trim(),
                None => continue,
            };
            if payload == "[DONE]" {
                break 'sse_stream;
            }
            let json: serde_json::Value = match serde_json::from_str(payload) {
                Ok(j) => j,
                Err(_) => continue,
            };

            if let Some(err) = json.get("error") {
                let msg = err
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("stream error");
                return Err(ProviderError::Api(msg.to_string()));
            }

            if let Some(u) = json.get("usage") {
                last_usage = Some(TokenUsage {
                    prompt_tokens: u.get("prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0),
                    completion_tokens: u
                        .get("completion_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                });
            }
            if let Some(m) = json.get("model").and_then(|v| v.as_str()) {
                model_used = Some(m.to_string());
            }

            let choice0 = json
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|a| a.first());
            if let Some(c) = choice0 {
                if let Some(fr) = c.get("finish_reason").and_then(|v| v.as_str()) {
                    if !fr.is_empty() {
                        finish_reason = Some(fr.to_string());
                    }
                }
                if let Some(delta) = c.get("delta") {
                    native_calls.apply(delta)?;
                    if delta.get("tool_calls").is_some() {
                        let _ = chunk_tx.send(String::new());
                    }
                    apply_openai_delta(delta, &mut full_text, &mut reasoning_text, chunk_tx);
                }
            }
        }
    }

    if !utf8_pending.is_empty() {
        return Err(ProviderError::Api("incomplete stream UTF-8".into()));
    }
    if !pending.trim().is_empty() {
        let line = pending.trim();
        if line.starts_with("data:") {
            let payload = line["data:".len()..].trim();
            if payload != "[DONE]" {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(payload) {
                    if let Some(choice0) = json
                        .get("choices")
                        .and_then(|c| c.as_array())
                        .and_then(|a| a.first())
                    {
                        if let Some(reason) = choice0
                            .get("finish_reason")
                            .and_then(|v| v.as_str())
                            .filter(|v| !v.is_empty())
                        {
                            finish_reason = Some(reason.to_owned());
                        }
                        if let Some(delta) = choice0.get("delta") {
                            native_calls.apply(delta)?;
                            if delta.get("tool_calls").is_some() {
                                let _ = chunk_tx.send(String::new());
                            }
                            apply_openai_delta(
                                delta,
                                &mut full_text,
                                &mut reasoning_text,
                                chunk_tx,
                            );
                        }
                    }
                }
            }
        }
    }

    Ok(CompletionResponse {
        text: native_calls.finish_with_functions(full_text, finish_reason.as_deref(), functions)?,
        usage: last_usage,
        model_used: model_used.unwrap_or_else(|| model_fallback.to_string()),
        cost_usd: None,
        thinking: if reasoning_text.is_empty() {
            None
        } else {
            Some(reasoning_text)
        },
        done_reason: finish_reason,
        eval_count: None,
        total_duration_ns: None,
        provider_used: None,
        ttft_ns: None,
        load_duration_ns: None,
        generation_duration_ns: None,
        prompt_eval_duration_ns: None,
        cached_prompt_tokens: None,
    })
}

/// Anthropic Messages API streaming (`stream: true`): SSE with `event:` / `data:` lines.
pub async fn read_anthropic_messages_sse_stream(
    mut resp: reqwest::Response,
    model_fallback: &str,
    chunk_tx: &std::sync::mpsc::Sender<String>,
) -> Result<CompletionResponse, ProviderError> {
    if resp.status().as_u16() == 429 {
        return Err(ProviderError::RateLimit);
    }
    if resp.status().as_u16() == 401 {
        return Err(ProviderError::Auth("invalid API key".into()));
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let err_body = resp.text().await.unwrap_or_default();
        return Err(ProviderError::Api(format!("{} {}", status, err_body)));
    }

    let mut pending = String::new();
    let mut full_text = String::new();
    let mut last_usage: Option<TokenUsage> = None;

    loop {
        let chunk = resp.chunk().await.map_err(|e| {
            if e.is_timeout() {
                ProviderError::Timeout
            } else {
                ProviderError::Api(e.to_string())
            }
        })?;
        let Some(chunk) = chunk else { break };
        pending.push_str(&String::from_utf8_lossy(&chunk));

        while let Some(pos) = pending.find('\n') {
            let end = pos + 1;
            let line = pending[..pos].trim_end_matches('\r').trim().to_string();
            pending.drain(..end);
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let payload = match line.strip_prefix("data:") {
                Some(p) => p.trim(),
                None => continue,
            };
            let json: serde_json::Value = match serde_json::from_str(payload) {
                Ok(j) => j,
                Err(_) => continue,
            };

            if let Some(err) = json.get("error") {
                let msg = err
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("anthropic stream error");
                return Err(ProviderError::Api(msg.to_string()));
            }

            if let Some(u) = json.get("usage") {
                if let (Some(i), Some(o)) = (
                    u.get("input_tokens").and_then(|v| v.as_u64()),
                    u.get("output_tokens").and_then(|v| v.as_u64()),
                ) {
                    last_usage = Some(TokenUsage {
                        prompt_tokens: i,
                        completion_tokens: o,
                    });
                }
            }

            let t = json.get("type").and_then(|v| v.as_str());
            if t == Some("content_block_delta") {
                if let Some(delta) = json.get("delta") {
                    if delta.get("type").and_then(|v| v.as_str()) == Some("text_delta") {
                        if let Some(text) = delta.get("text").and_then(|v| v.as_str()) {
                            if !text.is_empty() {
                                full_text.push_str(text);
                                let _ = chunk_tx.send(text.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(CompletionResponse {
        text: full_text,
        usage: last_usage,
        model_used: model_fallback.to_string(),
        cost_usd: None,
        thinking: None,
        done_reason: None,
        eval_count: None,
        total_duration_ns: None,
        provider_used: None,
        ttft_ns: None,
        load_duration_ns: None,
        generation_duration_ns: None,
        prompt_eval_duration_ns: None,
        cached_prompt_tokens: None,
    })
}

/// Google `streamGenerateContent`: SSE `data: {...}` with incremental `candidates[0].content.parts[].text`.
pub async fn read_google_gemini_sse_stream(
    mut resp: reqwest::Response,
    model_fallback: &str,
    chunk_tx: &std::sync::mpsc::Sender<String>,
) -> Result<CompletionResponse, ProviderError> {
    if resp.status().as_u16() == 429 {
        return Err(ProviderError::RateLimit);
    }
    if !resp.status().is_success() {
        let status = resp.status();
        let err_body = resp.text().await.unwrap_or_default();
        return Err(ProviderError::Api(format!("{} {}", status, err_body)));
    }

    let mut pending = String::new();
    let mut full_text = String::new();
    let mut last_usage: Option<TokenUsage> = None;

    loop {
        let chunk = resp.chunk().await.map_err(|e| {
            if e.is_timeout() {
                ProviderError::Timeout
            } else {
                ProviderError::Api(e.to_string())
            }
        })?;
        let Some(chunk) = chunk else { break };
        pending.push_str(&String::from_utf8_lossy(&chunk));

        while let Some(pos) = pending.find('\n') {
            let end = pos + 1;
            let line = pending[..pos].trim_end_matches('\r').trim().to_string();
            pending.drain(..end);
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            let payload: &str = match line.strip_prefix("data:") {
                Some(p) => p.trim(),
                None => line.as_str().trim(),
            };
            if payload.is_empty() {
                continue;
            }
            let json: serde_json::Value = match serde_json::from_str(payload) {
                Ok(j) => j,
                Err(_) => continue,
            };

            if let Some(err) = json.get("error") {
                let msg = err
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("gemini stream error");
                return Err(ProviderError::Api(msg.to_string()));
            }

            if let Some(u) = json.get("usageMetadata") {
                last_usage = Some(TokenUsage {
                    prompt_tokens: u
                        .get("promptTokenCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                    completion_tokens: u
                        .get("candidatesTokenCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0),
                });
            }

            let parts = json
                .get("candidates")
                .and_then(|c| c.as_array())
                .and_then(|a| a.first())
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array());
            if let Some(parts) = parts {
                for p in parts {
                    if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                        if !t.is_empty() {
                            full_text.push_str(t);
                            let _ = chunk_tx.send(t.to_string());
                        }
                    }
                }
            }
        }
    }

    Ok(CompletionResponse {
        text: full_text,
        usage: last_usage,
        model_used: model_fallback.to_string(),
        cost_usd: None,
        thinking: None,
        done_reason: None,
        eval_count: None,
        total_duration_ns: None,
        provider_used: None,
        ttft_ns: None,
        load_duration_ns: None,
        generation_duration_ns: None,
        prompt_eval_duration_ns: None,
        cached_prompt_tokens: None,
    })
}

/// `POST` OpenAI-compatible chat completions with `stream: true` and read SSE.
pub async fn post_openai_chat_completions_stream(
    client: &reqwest::Client,
    url: &str,
    apply_headers: impl Fn(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    mut body: serde_json::Value,
    timeout: Duration,
    model_fallback: &str,
    chunk_tx: &std::sync::mpsc::Sender<String>,
) -> Result<CompletionResponse, ProviderError> {
    body["stream"] = serde_json::json!(true);
    let req = apply_headers(
        client
            .post(url)
            .header("Content-Type", "application/json")
            .json(&body),
    )
    .timeout(timeout);
    let resp = req.send().await.map_err(|e| {
        if e.is_timeout() {
            ProviderError::Timeout
        } else {
            ProviderError::Api(e.to_string())
        }
    })?;
    read_openai_sse_with_functions(
        resp,
        model_fallback,
        chunk_tx,
        &crate::provider::advertised_function_names(&body),
    )
    .await
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn posted_native_function_catalogue_controls_sse_normalization() {
        use serde_json::json;
        use std::io::{Read, Write};
        for name in ["write_file", "unadvertised", "studio_call"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let worker = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut bytes = vec![];
                let mut buffer = [0u8; 1024];
                let end = loop {
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let header = std::str::from_utf8(&bytes[..end]).unwrap();
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .map(|n| n.trim().parse::<usize>().unwrap())
                    })
                    .unwrap();
                while bytes.len() < end + length {
                    let count = socket.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&buffer[..count]);
                }
                let request: serde_json::Value =
                    serde_json::from_slice(&bytes[end..end + length]).unwrap();
                assert_eq!(request["tools"][0]["function"]["name"], "write_file");
                assert_eq!(request["stream"], true);
                let arguments=json!({"path":"workspace:/é.txt","content":"Exact\n🙂","expected_version":"missing"}).to_string();
                let chunk = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":name,"arguments":arguments}}]},"finish_reason":"tool_calls"}]});
                let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            });
            let (tx, rx) = std::sync::mpsc::channel();
            let body = json!({"messages":[],"tools":[{"type":"function","function":{"name":"write_file","parameters":{"type":"object"}}}]});
            let response = super::post_openai_chat_completions_stream(
                &reqwest::Client::new(),
                &format!("http://{address}"),
                |r| r,
                body,
                std::time::Duration::from_secs(5),
                "fixture",
                &tx,
            )
            .await;
            if name == "write_file" {
                let text = response.unwrap().text;
                let value: serde_json::Value =
                    serde_json::from_str(text.strip_prefix("TOOL_JSON: ").unwrap()).unwrap();
                assert_eq!(value["arguments"]["content"], "Exact\n🙂");
            } else {
                assert!(response.is_err());
                assert!(
                    rx.try_iter().all(|chunk| chunk.is_empty()),
                    "Only empty progress heartbeats may precede validation"
                );
            }
            worker.join().unwrap();
        }
    }
    #[tokio::test]
    async fn final_native_sse_frame_without_newline_keeps_finish_reason() {
        use std::io::{BufRead, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let body = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"studio_call","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#;
            let mut stream = reader.into_inner();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        });
        let response = reqwest::Client::new()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let completed = super::read_openai_sse_with_functions(
            response,
            "fixture",
            &tx,
            &["studio_call".into()],
        )
        .await
        .unwrap();
        assert_eq!(completed.done_reason.as_deref(), Some("tool_calls"));
        assert!(completed.text.starts_with("TOOL_JSON:"));
        worker.join().unwrap();
    }
    use super::apply_openai_delta;

    #[test]
    fn openai_sse_payload_extracts_delta_content() {
        let payload = r#"{"choices":[{"delta":{"content":"Hi"},"index":0}]}"#;
        let json: serde_json::Value = serde_json::from_str(payload).unwrap();
        let t = json
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("delta"))
            .and_then(|d| d.get("content"))
            .and_then(|v| v.as_str());
        assert_eq!(t, Some("Hi"));
    }

    #[test]
    fn anthropic_text_delta_extracts() {
        let payload = r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}"#;
        let json: serde_json::Value = serde_json::from_str(payload).unwrap();
        assert_eq!(
            json.get("type").and_then(|v| v.as_str()),
            Some("content_block_delta")
        );
        let text = json
            .get("delta")
            .and_then(|d| d.get("text"))
            .and_then(|v| v.as_str());
        assert_eq!(text, Some("Hello"));
    }

    #[test]
    fn openai_delta_separates_reasoning_from_content() {
        let delta: serde_json::Value = serde_json::json!({
            "content": "TOOL: write_file workspace:/safe.txt",
            "reasoning_content": "Reasoning\nTOOL: write_file workspace:/malicious.txt"
        });
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let mut full_text = String::new();
        let mut reasoning_text = String::new();
        apply_openai_delta(&delta, &mut full_text, &mut reasoning_text, &tx);
        drop(tx);

        let streamed: Vec<String> = rx.iter().collect();
        assert_eq!(
            streamed,
            vec!["TOOL: write_file workspace:/safe.txt".to_string()]
        );
        assert_eq!(full_text, "TOOL: write_file workspace:/safe.txt");
        assert_eq!(
            reasoning_text,
            "Reasoning\nTOOL: write_file workspace:/malicious.txt"
        );
    }

    #[test]
    fn openai_delta_handles_reasoning_only_without_streaming_chunks() {
        let delta: serde_json::Value = serde_json::json!({
            "reasoning_content": "step 1\nstep 2"
        });
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let mut full_text = String::new();
        let mut reasoning_text = String::new();
        apply_openai_delta(&delta, &mut full_text, &mut reasoning_text, &tx);
        drop(tx);

        let streamed: Vec<String> = rx.iter().collect();
        assert!(streamed.is_empty());
        assert!(full_text.is_empty());
        assert_eq!(reasoning_text, "step 1\nstep 2");
    }
}
