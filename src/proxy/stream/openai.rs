use super::sse_buffer::{
    build_openai_usage, format_stream_response_json, record_stream_completion,
    record_stream_completion_with_status, resolve_input_tokens, SseByteBuffer,
};
use super::{emit_smooth_chunks, StreamLoggingContext};
use crate::proxy::mappers::openai::{
    create_stream_chunk, create_stream_chunk_with_usage, create_stream_tool_chunk,
    create_stream_usage_chunk,
};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::pin::Pin;
use std::time::Duration;
use tokio::time::interval;

pub fn process_claude_to_openai_stream(
    mut upstream_stream: Pin<Box<dyn Stream<Item = Result<Bytes, wreq::Error>> + Send>>,
    stream_id: String,
    model_name: String,
    log_ctx: Option<StreamLoggingContext>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> {
    async_stream::stream! {
        let mut sse_buf = SseByteBuffer::new();
        let mut current_event_type = String::new();
        let mut ping_timer = interval(Duration::from_secs(12));
        ping_timer.tick().await;

        let mut total_input_tokens: u64 = 0;
        let mut total_output_tokens: u64 = 0;
        let mut total_cached_tokens: u64 = 0;
        let mut accumulated_response = String::new();
        let mut tool_call_index: usize = 0;
        let mut current_tool_index: Option<usize> = None;
        let mut has_emitted_tools = false;
        let mut sent_finish = false;
        let mut stream_err: Option<String> = None;

        loop {
            tokio::select! {
                _ = ping_timer.tick() => {
                    yield Ok(Bytes::from(": ping\n\n"));
                }
                item = upstream_stream.next() => {
                    let eof = match item {
                        Some(Ok(bytes)) => {
                            sse_buf.push_bytes(&bytes);
                            false
                        }
                        Some(Err(e)) => {
                            log::warn!("[Claude->OpenAI Stream] Upstream transport error: {}", e);
                            stream_err = Some(format!("Upstream stream error: {}", e));
                            sse_buf.terminate_eof();
                            true
                        }
                        None => {
                            sse_buf.terminate_eof();
                            true
                        }
                    };
                    while let Some(event_chunk) = sse_buf.next_frame() {
                                current_event_type.clear();
                                for line in event_chunk.lines() {
                                    if let Some(event) = line.strip_prefix("event:") {
                                        current_event_type = event.trim().to_string();
                                    } else if let Some(data) = line.strip_prefix("data:").map(str::trim_start) {
                                        if let Ok(val) = serde_json::from_str::<Value>(data.trim()) {
                                            if current_event_type == "message_start" {
                                                if let Some(usage) = val.pointer("/message/usage") {
                                                    if let Some(it) = usage.get("input_tokens").and_then(|v| v.as_u64()) {
                                                        total_input_tokens = it;
                                                    }
                                                    if let Some(crt) = usage.get("cache_read_input_tokens").and_then(|v| v.as_u64()) {
                                                        total_cached_tokens = crt;
                                                    }
                                                }
                                            } else if current_event_type == "content_block_start" {
                                                if let Some(cb) = val.get("content_block") {
                                                    if cb.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                                                        let id = cb.get("id").and_then(|v| v.as_str()).unwrap_or("toolu_0");
                                                        let name = cb.get("name").and_then(|v| v.as_str()).unwrap_or("tool");
                                                        let idx = tool_call_index;
                                                        tool_call_index += 1;
                                                        current_tool_index = Some(idx);
                                                        has_emitted_tools = true;
                                                        let tool_call_obj = serde_json::json!({
                                                            "index": idx,
                                                            "id": id,
                                                            "type": "function",
                                                            "function": {
                                                                "name": name,
                                                                "arguments": ""
                                                            }
                                                        });
                                                        yield Ok(Bytes::from(create_stream_tool_chunk(&stream_id, &model_name, vec![tool_call_obj])));
                                                    }
                                                }
                                            } else if current_event_type == "content_block_stop" {
                                                current_tool_index = None;
                                            } else if current_event_type == "content_block_delta" {
                                                if let Some(delta) = val.get("delta") {
                                                    let delta_type = delta.get("type").and_then(|t| t.as_str()).unwrap_or("");
                                                    if delta_type == "text_delta" {
                                                        if let Some(text) = delta.get("text").and_then(|t| t.as_str()) {
                                                            if accumulated_response.len() < 65536 {
                                                                accumulated_response.push_str(text);
                                                            }
                                                            total_output_tokens += (text.len() / 4).max(1) as u64;

                                                            let sub_chunks = emit_smooth_chunks(text);
                                                            let count = sub_chunks.len();
                                                            for (i, sub) in sub_chunks.into_iter().enumerate() {
                                                                let chunk = create_stream_chunk(&stream_id, &model_name, Some(sub), None, None);
                                                                yield Ok(Bytes::from(chunk));
                                                                if count > 1 && i + 1 < count {
                                                                    tokio::task::yield_now().await;
                                                                }
                                                            }
                                                        }
                                                    } else if delta_type == "thinking_delta" {
                                                        if let Some(thinking) = delta.get("thinking").and_then(|t| t.as_str()) {
                                                            let chunk = create_stream_chunk(&stream_id, &model_name, None, Some(thinking), None);
                                                            yield Ok(Bytes::from(chunk));
                                                        }
                                                    } else if delta_type == "input_json_delta" {
                                                        if let Some(partial) = delta.get("partial_json").and_then(|t| t.as_str()) {
                                                            let idx = current_tool_index.unwrap_or(0);
                                                            total_output_tokens += (partial.len() / 4).max(1) as u64;
                                                            let tool_call_obj = serde_json::json!({
                                                                "index": idx,
                                                                "function": {
                                                                    "arguments": partial
                                                                }
                                                            });
                                                            yield Ok(Bytes::from(create_stream_tool_chunk(&stream_id, &model_name, vec![tool_call_obj])));
                                                        }
                                                    }
                                                }
                                            } else if current_event_type == "message_delta" {
                                                if let Some(ot) = val.pointer("/usage/output_tokens").and_then(|v| v.as_u64()) {
                                                    total_output_tokens = ot;
                                                }
                                                if let Some(raw_stop) = val.pointer("/delta/stop_reason").and_then(|s| s.as_str()) {
                                                    let stop_reason = if has_emitted_tools || raw_stop == "tool_use" {
                                                        "tool_calls"
                                                    } else if raw_stop == "max_tokens" {
                                                        "length"
                                                    } else {
                                                        "stop"
                                                    };
                                                    let in_tok = resolve_input_tokens(total_input_tokens, &log_ctx);
                                                    let out_tok = total_output_tokens.max(1);
                                                    let usage_val = build_openai_usage(in_tok, out_tok, total_cached_tokens);
                                                    let chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, Some(stop_reason), Some(usage_val.clone()));
                                                    yield Ok(Bytes::from(chunk));
                                                    let u_chunk = create_stream_usage_chunk(&stream_id, &model_name, usage_val);
                                                    yield Ok(Bytes::from(u_chunk));
                                                    sent_finish = true;
                                                }
                                            } else if current_event_type == "message_stop" {
                                                yield Ok(Bytes::from("data: [DONE]\n\n"));
                                                let in_tok = resolve_input_tokens(total_input_tokens, &log_ctx);
                                                let out_tok = total_output_tokens.max(1);
                                                let resp_display = if accumulated_response.is_empty() {
                                                    "[Claude Stream Complete]"
                                                } else {
                                                    accumulated_response.as_str()
                                                };
                                                record_stream_completion(&log_ctx, in_tok, out_tok, total_cached_tokens, resp_display);
                                                return;
                                            }
                                        }
                                    }
                                }
                            }
                    if eof {
                        break;
                    }
                }
            }
        }

        let in_tok = resolve_input_tokens(total_input_tokens, &log_ctx);
        let out_tok = total_output_tokens.max(1);
        if let Some(ref err_msg) = stream_err {
            let err_evt = format!(
                "data: {}\n\n",
                serde_json::json!({
                    "error": {
                        "message": err_msg,
                        "type": "upstream_error",
                        "code": "stream_error"
                    }
                })
            );
            yield Ok(Bytes::from(err_evt));
            yield Ok(Bytes::from("data: [DONE]\n\n"));
            let resp_display = if accumulated_response.is_empty() {
                err_msg.as_str()
            } else {
                accumulated_response.as_str()
            };
            record_stream_completion_with_status(&log_ctx, 502, in_tok, out_tok, total_cached_tokens, resp_display, Some(err_msg));
            return;
        }
        if !sent_finish {
            let usage_val = build_openai_usage(in_tok, out_tok, total_cached_tokens);
            let fallback_stop = if has_emitted_tools { "tool_calls" } else { "stop" };
            let chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, Some(fallback_stop), Some(usage_val.clone()));
            yield Ok(Bytes::from(chunk));
            let u_chunk = create_stream_usage_chunk(&stream_id, &model_name, usage_val);
            yield Ok(Bytes::from(u_chunk));
        }
        yield Ok(Bytes::from("data: [DONE]\n\n"));

        let resp_display = if accumulated_response.is_empty() {
            "[Claude Stream Finished]"
        } else {
            accumulated_response.as_str()
        };
        record_stream_completion(&log_ctx, in_tok, out_tok, total_cached_tokens, resp_display);
    }
}

pub fn process_antigravity_to_openai_stream(
    mut upstream_stream: Pin<Box<dyn Stream<Item = Result<Bytes, wreq::Error>> + Send>>,
    stream_id: String,
    model_name: String,
    log_ctx: Option<StreamLoggingContext>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> {
    async_stream::stream! {
        let mut sse_buf = SseByteBuffer::new();
        let mut ping_timer = interval(Duration::from_secs(12));
        ping_timer.tick().await;

        let mut total_input_tokens: u64 = 0;
        let mut total_output_tokens: u64 = 0;
        let mut total_cached_tokens: u64 = 0;
        let mut total_thinking_tokens: u64 = 0;
        let mut estimated_output_tokens: u64 = 0;
        let mut accumulated_response = String::new();
        let mut accumulated_reasoning = String::new();
        let mut tool_call_index: usize = 0;
        let mut has_emitted_tools: bool = false;
        let mut sent_role: bool = false;
        let mut stream_err: Option<String> = None;

        loop {
            tokio::select! {
                _ = ping_timer.tick() => {
                    yield Ok(Bytes::from(": ping\n\n"));
                }
                item = upstream_stream.next() => {
                    let eof = match item {
                        Some(Ok(bytes)) => {
                            sse_buf.push_bytes(&bytes);
                            false
                        }
                        Some(Err(e)) => {
                            log::warn!("[Antigravity->OpenAI Stream] Upstream transport error: {}", e);
                            stream_err = Some(format!("Upstream stream error: {}", e));
                            sse_buf.terminate_eof();
                            true
                        }
                        None => {
                            sse_buf.terminate_eof();
                            true
                        }
                    };
                    while let Some(event_chunk) = sse_buf.next_frame() {
                                {
                                    let data = super::sse_buffer::event_data(&event_chunk);
                                    if !data.is_empty() {
                                        let trimmed = data.trim();
                                        if trimmed == "[DONE]" {
                                            if !accumulated_response.is_empty() || tool_call_index > 0 {
                                                let reason = if tool_call_index > 0 { "tool_calls" } else { "stop" };
                                                let fin_chunk = create_stream_chunk(
                                                    &stream_id,
                                                    &model_name,
                                                    None,
                                                    None,
                                                    Some(reason),
                                                );
                                                yield Ok(Bytes::from(fin_chunk));
                                            }
                                            let in_tok = resolve_input_tokens(total_input_tokens, &log_ctx);
                                            let out_tok = if total_output_tokens > 0 { total_output_tokens } else { estimated_output_tokens.max(1) };
                                            let usage_val = build_openai_usage(in_tok, out_tok, total_cached_tokens);
                                            let u_chunk = create_stream_usage_chunk(&stream_id, &model_name, usage_val);
                                            yield Ok(Bytes::from(u_chunk));
                                            yield Ok(Bytes::from("data: [DONE]\n\n"));

                                            let resp_display = if accumulated_response.is_empty() {
                                                "[Stream Complete]".to_string()
                                            } else {
                                                accumulated_response.clone()
                                            };
                                            record_stream_completion(&log_ctx, in_tok, out_tok, total_cached_tokens, &resp_display);
                                            let think_tok = if total_thinking_tokens > 0 {
                                                total_thinking_tokens
                                            } else if !accumulated_reasoning.is_empty() {
                                                (accumulated_reasoning.chars().count() as u64).div_ceil(4)
                                            } else {
                                                0
                                            };
                                            if let Some(ref ctx) = log_ctx {
                                                ctx.stats.record_thinking_tokens(think_tok);
                                            }
                                            return;
                                        }

                                        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                                            let actual = val.get("response").unwrap_or(&val);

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

                                            if let Some(candidates) = actual.get("candidates").and_then(|c| c.as_array()) {
                                                for candidate in candidates {
                                                    if let Some(parts) = candidate.pointer("/content/parts").and_then(|p| p.as_array()) {
                                                        for part in parts {
                                                            let is_thought = part.get("thought").and_then(|v| v.as_bool()).unwrap_or(false);
                                                            if let Some(fc) = part.get("functionCall") {
                                                                let name = fc.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                                                                let args_val = fc.get("args").cloned().unwrap_or(serde_json::json!({}));
                                                                let args_str = serde_json::to_string(&args_val).unwrap_or_else(|_| "{}".to_string());
                                                                let call_id = fc.get("id").and_then(|i| i.as_str()).map(|s| s.to_string())
                                                                    .unwrap_or_else(|| format!("call_{}", uuid::Uuid::new_v4().simple()));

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
                                                                estimated_output_tokens += (args_str.len() / 4).max(1) as u64;

                                                                let tool_call_obj = serde_json::json!({
                                                                    "index": tool_call_index,
                                                                    "id": call_id,
                                                                    "type": "function",
                                                                    "function": {
                                                                        "name": name,
                                                                        "arguments": args_str
                                                                    }
                                                                });
                                                                tool_call_index += 1;
                                                                has_emitted_tools = true;

                                                                if !sent_role {
                                                                    sent_role = true;
                                                                    let role_chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, None, None);
                                                                    yield Ok(Bytes::from(role_chunk));
                                                                }
                                                                let chunk = create_stream_tool_chunk(&stream_id, &model_name, vec![tool_call_obj]);
                                                                yield Ok(Bytes::from(chunk));
                                                            } else if let Some(txt) = part.get("text").and_then(|t| t.as_str()) {
                                                                if !txt.is_empty() {
                                                                    if !sent_role {
                                                                        sent_role = true;
                                                                        let role_chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, None, None);
                                                                        yield Ok(Bytes::from(role_chunk));
                                                                    }
                                                                    if is_thought {
                                                                        if accumulated_reasoning.len() < 65536 {
                                                                            accumulated_reasoning.push_str(txt);
                                                                        }
                                                                    } else if accumulated_response.len() < 65536 {
                                                                        accumulated_response.push_str(txt);
                                                                    }
                                                                    estimated_output_tokens += (txt.len() / 4).max(1) as u64;

                                                                    if is_thought {
                                                                        let chunk = create_stream_chunk(&stream_id, &model_name, None, Some(txt), None);
                                                                        yield Ok(Bytes::from(chunk));
                                                                    } else {
                                                                        let sub_chunks = emit_smooth_chunks(txt);
                                                                        let count = sub_chunks.len();
                                                                        for (i, sub) in sub_chunks.into_iter().enumerate() {
                                                                            if !sub.is_empty() {
                                                                                let chunk = create_stream_chunk(&stream_id, &model_name, Some(sub), None, None);
                                                                                yield Ok(Bytes::from(chunk));
                                                                                if count > 1 && i + 1 < count {
                                                                                    tokio::task::yield_now().await;
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            } else if let Some(inline) = part.get("inlineData") {
                                                                let mime = inline.get("mimeType").and_then(|m| m.as_str()).unwrap_or("image/png");
                                                                if let Some(b64) = inline.get("data").and_then(|d| d.as_str()) {
                                                                    if !sent_role {
                                                                        sent_role = true;
                                                                        let role_chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, None, None);
                                                                        yield Ok(Bytes::from(role_chunk));
                                                                    }
                                                                    let img_md = format!("[Generated Image: {} bytes, {}]\n![Generated Image](data:{};base64,{})", b64.len(), mime, mime, b64);
                                                                    if accumulated_response.len() < 65536 {
                                                                        accumulated_response.push_str(&img_md);
                                                                    }
                                                                    let chunk = create_stream_chunk(&stream_id, &model_name, Some(&img_md), None, None);
                                                                    yield Ok(Bytes::from(chunk));
                                                                }
                                                            }
                                                        }
                                                    }
                                                    if candidate.get("groundingMetadata").is_some() {
                                                        let (_q, _r, sources_md) = crate::proxy::antigravity::extract_grounding_info(actual);
                                                        if !sources_md.is_empty() {
                                                            if !sent_role {
                                                                sent_role = true;
                                                                let role_chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, None, None);
                                                                yield Ok(Bytes::from(role_chunk));
                                                            }
                                                            if accumulated_response.len() < 65536 {
                                                                accumulated_response.push_str(&sources_md);
                                                            }
                                                            let chunk = create_stream_chunk(&stream_id, &model_name, Some(&sources_md), None, None);
                                                            yield Ok(Bytes::from(chunk));
                                                        }
                                                    }
                                                    if let Some(finish) = candidate.get("finishReason").and_then(|f| f.as_str()) {
                                                        let is_explicit_safety = matches!(
                                                            finish,
                                                            "SAFETY"
                                                                | "RECITATION"
                                                                | "PROHIBITED_CONTENT"
                                                                | "BLOCKLIST"
                                                                | "SPII"
                                                        );
                                                        let is_thought_only_safety_stop = finish == "STOP"
                                                            && !has_emitted_tools
                                                            && accumulated_response.trim().is_empty()
                                                            && !accumulated_reasoning.is_empty();
                                                        let is_safety_block = is_explicit_safety || is_thought_only_safety_stop;
                                                        let stop_reason = if has_emitted_tools {
                                                            "tool_calls"
                                                        } else if is_safety_block {
                                                            "content_filter"
                                                        } else {
                                                            match finish {
                                                                "STOP" => "stop",
                                                                "MAX_TOKENS" => "length",
                                                                _ => "stop",
                                                            }
                                                        };

                                                        let in_tok = resolve_input_tokens(total_input_tokens, &log_ctx);
                                                        let out_tok = if total_output_tokens > 0 { total_output_tokens } else { estimated_output_tokens.max(1) };
                                                        let usage_val = build_openai_usage(in_tok, out_tok, total_cached_tokens);

                                                        let chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, Some(stop_reason), None);
                                                        yield Ok(Bytes::from(chunk));
                                                        let u_chunk = create_stream_usage_chunk(&stream_id, &model_name, usage_val);
                                                        yield Ok(Bytes::from(u_chunk));

                                                        let safety_msg = if is_safety_block {
                                                            let msg = crate::proxy::server::diagnostics::format_runtime_safety_block_message();
                                                            if crate::proxy::server::diagnostics::runtime_standardized_error_handling() {
                                                                let err_evt = format!(
                                                                    "data: {}\n\n",
                                                                    serde_json::json!({
                                                                        "error": {
                                                                            "message": msg,
                                                                            "type": "content_filter",
                                                                            "code": "content_filter"
                                                                        }
                                                                    })
                                                                );
                                                                yield Ok(Bytes::from(err_evt));
                                                            }
                                                            Some(msg)
                                                        } else {
                                                            None
                                                        };
                                                        yield Ok(Bytes::from("data: [DONE]\n\n"));

                                                        let resp_display = format_stream_response_json(
                                                            &stream_id,
                                                            &model_name,
                                                            &accumulated_response,
                                                            &accumulated_reasoning,
                                                            in_tok,
                                                            out_tok,
                                                            total_cached_tokens,
                                                        );
                                                        if let Some(ref msg) = safety_msg {
                                                            record_stream_completion_with_status(
                                                                &log_ctx,
                                                                422,
                                                                in_tok,
                                                                out_tok,
                                                                total_cached_tokens,
                                                                &resp_display,
                                                                Some(msg),
                                                            );
                                                        } else {
                                                            record_stream_completion(&log_ctx, in_tok, out_tok, total_cached_tokens, &resp_display);
                                                        }
                                                        let think_tok = if total_thinking_tokens > 0 {
                                                            total_thinking_tokens
                                                        } else if !accumulated_reasoning.is_empty() {
                                                            (accumulated_reasoning.chars().count() as u64).div_ceil(4)
                                                        } else {
                                                            0
                                                        };
                                                        if let Some(ref ctx) = log_ctx {
                                                            ctx.stats.record_thinking_tokens(think_tok);
                                                        }
                                                        return;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                    if eof {
                        break;
                    }
                }
            }
        }

        let in_tok = resolve_input_tokens(total_input_tokens, &log_ctx);
        let out_tok = if total_output_tokens > 0 { total_output_tokens } else { estimated_output_tokens.max(1) };
        if let Some(ref err_msg) = stream_err {
            let err_evt = format!(
                "data: {}\n\n",
                serde_json::json!({
                    "error": {
                        "message": err_msg,
                        "type": "upstream_error",
                        "code": "stream_error"
                    }
                })
            );
            yield Ok(Bytes::from(err_evt));
            yield Ok(Bytes::from("data: [DONE]\n\n"));
            let resp_display = format_stream_response_json(
                &stream_id,
                &model_name,
                &accumulated_response,
                &accumulated_reasoning,
                in_tok,
                out_tok,
                total_cached_tokens,
            );
            record_stream_completion_with_status(&log_ctx, 502, in_tok, out_tok, total_cached_tokens, &resp_display, Some(err_msg));
            return;
        }
        let usage_val = build_openai_usage(in_tok, out_tok, total_cached_tokens);
        let fallback_stop = if has_emitted_tools { "tool_calls" } else { "stop" };
        let chunk = create_stream_chunk_with_usage(&stream_id, &model_name, None, None, Some(fallback_stop), Some(usage_val.clone()));
        yield Ok(Bytes::from(chunk));
        let u_chunk = create_stream_usage_chunk(&stream_id, &model_name, usage_val);
        yield Ok(Bytes::from(u_chunk));
        yield Ok(Bytes::from("data: [DONE]\n\n"));

        let resp_display = format_stream_response_json(
            &stream_id,
            &model_name,
            &accumulated_response,
            &accumulated_reasoning,
            in_tok,
            out_tok,
            total_cached_tokens,
        );
        record_stream_completion(&log_ctx, in_tok, out_tok, total_cached_tokens, &resp_display);
        let think_tok = if total_thinking_tokens > 0 {
            total_thinking_tokens
        } else if !accumulated_reasoning.is_empty() {
            (accumulated_reasoning.chars().count() as u64).div_ceil(4)
        } else {
            0
        };
        if let Some(ref ctx) = log_ctx {
            ctx.stats.record_thinking_tokens(think_tok);
        }
    }
}
