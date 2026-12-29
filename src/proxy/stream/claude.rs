use super::sse_buffer::{record_stream_completion_with_status, resolve_input_tokens};
use super::StreamLoggingContext;
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::pin::Pin;

fn claude_signature_delta_sse(block_index: usize, sig: &str) -> Bytes {
    let sig_delta = serde_json::json!({
        "type": "content_block_delta",
        "index": block_index,
        "delta": {
            "type": "signature_delta",
            "signature": sig
        }
    });
    Bytes::from(format!(
        "event: content_block_delta\ndata: {}\n\n",
        sig_delta
    ))
}

fn claude_block_stop_sse(block_index: usize) -> Bytes {
    Bytes::from(format!(
        "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":{}}}\n\n",
        block_index
    ))
}

use super::gemini::{events, Event};

pub fn process_antigravity_to_claude_stream(
    upstream_stream: Pin<Box<dyn Stream<Item = Result<Bytes, wreq::Error>> + Send>>,
    stream_id: String,
    model_name: String,
    log_ctx: Option<StreamLoggingContext>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> {
    async_stream::stream! {
        let mut message_start_sent = false;
        let mut active_block: Option<&'static str> = None;
        let mut block_index: usize = 0;
        let mut total_output_tokens: u64 = 0;
        let mut total_input_tokens: u64 = resolve_input_tokens(0, &log_ctx);
        let mut total_cached_tokens: u64 = 0;
        let mut total_thinking_tokens: u64 = 0;
        let mut estimated_thinking_tokens: u64 = 0;
        let mut accumulated_response = String::new();
        let mut has_emitted_tools = false;
        let mut last_thought_signature: Option<String> = None;
        let events = events(upstream_stream);
        futures_util::pin_mut!(events);
        let mut finish_reason = None;
        while let Some(event) = events.next().await {
            let actual = match event {
                Event::Ping => { yield Ok(Bytes::from_static(b": ping\n\n")); continue; }
                Event::Failed => break,
                Event::End(reason) => { finish_reason = Some(reason); break; }
                Event::Data(value) => value,
            };
            if let Some(usage) = actual.get("usageMetadata") {
                if let Some(pt) = usage.get("promptTokenCount").and_then(|v| v.as_u64()) {
                    total_input_tokens = pt;
                }
                if let Some(ct) = usage.get("candidatesTokenCount").and_then(|v| v.as_u64()) {
                    total_output_tokens = ct;
                }
                if let Some(cct) = usage.get("cachedContentTokenCount").and_then(|v| v.as_u64()) {
                    total_cached_tokens = cct;
                }
                if let Some(tt) = usage.get("thoughtsTokenCount").and_then(|v| v.as_u64()) {
                    total_thinking_tokens = tt;
                }
            }

            if !message_start_sent {
                message_start_sent = true;
                let mut start_usage = serde_json::json!({
                    "input_tokens": total_input_tokens,
                    "output_tokens": 0
                });
                if total_cached_tokens > 0 {
                    start_usage["cache_read_input_tokens"] = serde_json::json!(total_cached_tokens);
                }
                let start_event = serde_json::json!({
                    "type": "message_start",
                    "message": {
                        "id": &stream_id,
                        "type": "message",
                        "role": "assistant",
                        "content": [],
                        "model": &model_name,
                        "stop_reason": null,
                        "stop_sequence": null,
                        "usage": start_usage
                    }
                });
                yield Ok(Bytes::from(format!("event: message_start\ndata: {}\n\n", start_event)));
            }

            if let Some(candidates) = actual.get("candidates").and_then(|c| c.as_array()) {
                for candidate in candidates {
                    if let Some(parts) = candidate.pointer("/content/parts").and_then(|p| p.as_array()) {
                        for part in parts {
                            let is_thought = part.get("thought").and_then(|v| v.as_bool()).unwrap_or(false);
                            if let Some(fc) = part.get("functionCall") {
                                if let Some(active) = active_block {
                                    if active == "thinking" {
                                        if let Some(sig) = last_thought_signature.take() { yield Ok(claude_signature_delta_sse(block_index, &sig)); }
                                    }
                                    yield Ok(claude_block_stop_sse(block_index));
                                    block_index += 1;
                                    active_block = None;
                                }
                                let name = fc.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                                let args_val = fc.get("args").cloned().unwrap_or(serde_json::json!({}));
                                let args_str = serde_json::to_string(&args_val).unwrap_or_else(|_| "{}".to_string());
                                let call_id = fc.get("id").and_then(|i| i.as_str()).map(|s| s.to_string())
                                    .unwrap_or_else(|| format!("toolu_{}", uuid::Uuid::new_v4().simple()));

                                if let Some(sig) = part.get("thoughtSignature")
                                    .or_else(|| part.get("thought_signature"))
                                    .or_else(|| candidate.get("thoughtSignature"))
                                    .or_else(|| candidate.get("thought_signature"))
                                    .and_then(|s| s.as_str())
                                {

                                    crate::proxy::antigravity::record_thought_signature(&call_id, name, sig);
                                }

                                if accumulated_response.len() < 65536 {
                                    accumulated_response.push_str(&format!("[Call: {}({})]", name, args_str));
                                }
                                has_emitted_tools = true;

                                let tool_start = serde_json::json!({
                                    "type": "content_block_start",
                                    "index": block_index,
                                    "content_block": {
                                        "type": "tool_use",
                                        "id": call_id,
                                        "name": name,
                                        "input": {}
                                    }
                                });
                                yield Ok(Bytes::from(format!("event: content_block_start\ndata: {}\n\n", tool_start)));

                                let tool_delta = serde_json::json!({
                                    "type": "content_block_delta",
                                    "index": block_index,
                                    "delta": {
                                        "type": "input_json_delta",
                                        "partial_json": args_str
                                    }
                                });
                                yield Ok(Bytes::from(format!("event: content_block_delta\ndata: {}\n\n", tool_delta)));
                                yield Ok(claude_block_stop_sse(block_index));
                                block_index += 1;
                            } else if let Some(txt) = part.get("text").and_then(|t| t.as_str()) {
                                if txt.is_empty() {
                                    continue;
                                }
                                if !is_thought && accumulated_response.len() < 65536 {
                                    accumulated_response.push_str(txt);
                                }

                                if is_thought {
                                    if let Some(sig) = part.get("thoughtSignature").or_else(|| part.get("thought_signature")).and_then(Value::as_str) {
                                        last_thought_signature = Some(sig.to_owned());
                                    }
                                    estimated_thinking_tokens += (txt.chars().count() as u64).div_ceil(4);
                                    if active_block == Some("text") {
                                        yield Ok(claude_block_stop_sse(block_index));
                                        block_index += 1;
                                        active_block = None;
                                    }
                                    if active_block != Some("thinking") {
                                        active_block = Some("thinking");
                                        let block_start = serde_json::json!({
                                            "type": "content_block_start",
                                            "index": block_index,
                                            "content_block": {
                                                "type": "thinking",
                                                "thinking": ""
                                            }
                                        });
                                        yield Ok(Bytes::from(format!("event: content_block_start\ndata: {}\n\n", block_start)));
                                    }
                                    let delta = serde_json::json!({
                                        "type": "content_block_delta",
                                        "index": block_index,
                                        "delta": {
                                            "type": "thinking_delta",
                                            "thinking": txt
                                        }
                                    });
                                    yield Ok(Bytes::from(format!("event: content_block_delta\ndata: {}\n\n", delta)));
                                } else {
                                    if active_block == Some("thinking") {
                                        if let Some(sig) = last_thought_signature.take() { yield Ok(claude_signature_delta_sse(block_index, &sig)); }
                                        yield Ok(claude_block_stop_sse(block_index));
                                        block_index += 1;
                                        active_block = None;
                                    }
                                    if active_block != Some("text") {
                                        active_block = Some("text");
                                        let block_start = serde_json::json!({
                                            "type": "content_block_start",
                                            "index": block_index,
                                            "content_block": {
                                                "type": "text",
                                                "text": ""
                                            }
                                        });
                                        yield Ok(Bytes::from(format!("event: content_block_start\ndata: {}\n\n", block_start)));
                                    }
                                    let delta = serde_json::json!({
                                        "type": "content_block_delta",
                                        "index": block_index,
                                        "delta": {
                                            "type": "text_delta",
                                            "text": txt
                                        }
                                    });
                                    yield Ok(Bytes::from(format!("event: content_block_delta\ndata: {}\n\n", delta)));
                                }
                            } else if let Some(inline) = part.get("inlineData") {
                                let mime = inline.get("mimeType").and_then(|m| m.as_str()).unwrap_or("image/png");
                                if let Some(b64) = inline.get("data").and_then(|d| d.as_str()) {
                                    let img_md = format!("[Generated Image: {} bytes, {}]\n![Generated Image](data:{};base64,{})", crate::proxy::antigravity::base64_decoded_len(b64), mime, mime, b64);
                                    if accumulated_response.len() < 65536 {
                                        accumulated_response.push_str(&img_md);
                                    }
                                    if active_block != Some("text") {
                                        if active_block == Some("thinking") {
                                            if let Some(sig) = last_thought_signature.take() { yield Ok(claude_signature_delta_sse(block_index, &sig)); }
                                            yield Ok(claude_block_stop_sse(block_index));
                                            block_index += 1;
                                        }
                                        active_block = Some("text");
                                        let block_start = serde_json::json!({
                                            "type": "content_block_start",
                                            "index": block_index,
                                            "content_block": {
                                                "type": "text",
                                                "text": ""
                                            }
                                        });
                                        yield Ok(Bytes::from(format!("event: content_block_start\ndata: {}\n\n", block_start)));
                                    }
                                    let delta = serde_json::json!({
                                        "type": "content_block_delta",
                                        "index": block_index,
                                        "delta": {
                                            "type": "text_delta",
                                            "text": img_md
                                        }
                                    });
                                    yield Ok(Bytes::from(format!("event: content_block_delta\ndata: {}\n\n", delta)));
                                }
                            }
                        }
                    }

                }
            }
        }
        if let Some(active) = active_block {
            if active == "thinking" {
                if let Some(sig) = last_thought_signature.take() { yield Ok(claude_signature_delta_sse(block_index, &sig)); }
            }
            yield Ok(claude_block_stop_sse(block_index));
        }
        let Some(finish) = finish_reason.as_deref() else {
            let err_msg = "Invalid or interrupted generation stream";
            let err_sse = format!(
                "event: error\ndata: {}\n\n",
                serde_json::json!({
                    "type": "error",
                    "error": {
                        "type": "api_error",
                        "message": err_msg
                    }
                })
            );
            let resp_display = if accumulated_response.is_empty() {
                err_msg
            } else {
                accumulated_response.as_str()
            };
            record_stream_completion_with_status(&log_ctx, 502, total_input_tokens, total_output_tokens, total_cached_tokens, resp_display, Some(err_msg));
            yield Ok(Bytes::from(err_sse));
            return;
        };
        let is_explicit_safety = matches!(
            finish,
            "SAFETY"
                | "RECITATION"
                | "PROHIBITED_CONTENT"
                | "BLOCKLIST"
                | "SPII"
        );
        let has_thinking = total_thinking_tokens > 0 || estimated_thinking_tokens > 0;
        let is_thought_only_safety_stop = finish == "STOP"
            && !has_emitted_tools
            && accumulated_response.trim().is_empty()
            && has_thinking;
        let is_safety_block = is_explicit_safety || is_thought_only_safety_stop;
        let stop_reason = if has_emitted_tools {
            "tool_use"
        } else if is_safety_block {
            "refusal"
        } else if finish == "MAX_TOKENS" {
            "max_tokens"
        } else {
            "end_turn"
        };
        let final_delta = serde_json::json!({
            "type":"message_delta",
            "delta":{"stop_reason":stop_reason,"stop_sequence":null},
            "usage":{"input_tokens":total_input_tokens,"output_tokens":total_output_tokens,
                "cache_read_input_tokens":total_cached_tokens}
        });
        yield Ok(Bytes::from(format!("event: message_delta\ndata: {final_delta}\n\n")));
        if is_safety_block && crate::proxy::server::diagnostics::runtime_standardized_error_handling() {
            let msg = crate::proxy::server::diagnostics::format_runtime_safety_block_message();
            let err_sse = format!(
                "event: error\ndata: {}\n\n",
                serde_json::json!({
                    "type": "error",
                    "error": {
                        "type": "content_filter",
                        "message": msg
                    }
                })
            );
            yield Ok(Bytes::from(err_sse));
        }
        let resp_display = if accumulated_response.is_empty() {
            "[Claude Stream Complete]"
        } else {
            accumulated_response.as_str()
        };
        let think_tok = if total_thinking_tokens > 0 {
            total_thinking_tokens
        } else {
            estimated_thinking_tokens
        };
        let error = is_safety_block.then(crate::proxy::server::diagnostics::format_runtime_safety_block_message);
        super::sse_buffer::record_generation(&log_ctx, total_input_tokens, total_output_tokens,
            total_cached_tokens, think_tok, resp_display, error.as_deref());
        yield Ok(Bytes::from("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"));
    }
}
