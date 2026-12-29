use super::{openai_handler::chat_completions, AppState};
use crate::proxy::mappers::openai::{OpenAIChatRequest, OpenAIMessage};
use crate::proxy::stream::sse_buffer::{event_data, SseByteBuffer};
use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_ACCUMULATED_TEXT_BYTES: usize = 1024 * 1024;

/// Converts an OpenAI Responses API payload (`/v1/responses`, used by Codex CLI)
/// into an `OpenAIChatRequest`.
pub fn convert_responses_request_to_chat(body: &Value) -> OpenAIChatRequest {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let temperature = body
        .get("temperature")
        .and_then(Value::as_f64)
        .map(|v| v as f32);
    let max_tokens = body
        .get("max_output_tokens")
        .or_else(|| body.get("max_tokens"))
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    let reasoning_effort = body
        .pointer("/reasoning/effort")
        .or_else(|| body.get("reasoning_effort"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut messages: Vec<OpenAIMessage> = Vec::new();
    if let Some(instr) = body
        .get("instructions")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        messages.push(OpenAIMessage {
            role: "system".to_string(),
            content: Value::String(instr.to_string()),
            reasoning_content: None,
            refusal: None,
            name: None,
            tool_calls: None,
            tool_call_id: None,
        });
    }

    match body.get("input") {
        Some(Value::String(s)) => {
            messages.push(OpenAIMessage {
                role: "user".to_string(),
                content: Value::String(s.clone()),
                reasoning_content: None,
                refusal: None,
                name: None,
                tool_calls: None,
                tool_call_id: None,
            });
        }
        Some(Value::Array(items)) => {
            for item in items {
                let item_type = item
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("message");
                match item_type {
                    "reasoning" | "item_reference" => continue,
                    "function_call" => {
                        let call_id = item
                            .get("call_id")
                            .or_else(|| item.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("call_0");
                        let name = item.get("name").and_then(Value::as_str).unwrap_or("tool");
                        let args = item
                            .get("arguments")
                            .and_then(Value::as_str)
                            .unwrap_or("{}");
                        let tc = json!({
                            "id": call_id,
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": args
                            }
                        });
                        if let Some(last) = messages.last_mut() {
                            if last.role == "assistant" {
                                if let Some(ref mut tcs) = last.tool_calls {
                                    tcs.push(tc);
                                    continue;
                                }
                            }
                        }
                        messages.push(OpenAIMessage {
                            role: "assistant".to_string(),
                            content: Value::Null,
                            reasoning_content: None,
                            refusal: None,
                            name: None,
                            tool_calls: Some(vec![tc]),
                            tool_call_id: None,
                        });
                    }
                    "function_call_output" => {
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or("call_0")
                            .to_string();
                        let output_val = item
                            .get("output")
                            .cloned()
                            .unwrap_or(Value::String(String::new()));
                        let output_str = match output_val {
                            Value::String(s) => Value::String(s),
                            other => Value::String(other.to_string()),
                        };
                        messages.push(OpenAIMessage {
                            role: "tool".to_string(),
                            content: output_str,
                            reasoning_content: None,
                            refusal: None,
                            name: None,
                            tool_calls: None,
                            tool_call_id: Some(call_id),
                        });
                    }
                    _ => {
                        let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
                        let content_val = match item.get("content") {
                            Some(Value::String(s)) => Value::String(s.clone()),
                            Some(Value::Array(parts)) => {
                                let mut normalized = Vec::new();
                                for p in parts {
                                    let pt = p.get("type").and_then(Value::as_str).unwrap_or("");
                                    if pt == "input_text" || pt == "output_text" || pt == "text" {
                                        if let Some(txt) = p.get("text").and_then(Value::as_str) {
                                            normalized.push(json!({"type": "text", "text": txt}));
                                        }
                                    } else if pt == "input_image" || pt == "image_url" {
                                        if let Some(url) = p.get("image_url").and_then(|u| {
                                            u.as_str()
                                                .or_else(|| u.get("url").and_then(Value::as_str))
                                        }) {
                                            normalized.push(json!({"type": "image_url", "image_url": {"url": url}}));
                                        }
                                    } else {
                                        normalized.push(p.clone());
                                    }
                                }
                                Value::Array(normalized)
                            }
                            _ => Value::String(String::new()),
                        };
                        messages.push(OpenAIMessage {
                            role: role.to_string(),
                            content: content_val,
                            reasoning_content: None,
                            refusal: None,
                            name: None,
                            tool_calls: None,
                            tool_call_id: None,
                        });
                    }
                }
            }
        }
        _ => {}
    }

    let tools = body.get("tools").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .map(|t| {
                if t.get("type").and_then(Value::as_str) == Some("function")
                    && t.get("function").is_none()
                {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.get("name").and_then(Value::as_str).unwrap_or("tool"),
                            "description": t.get("description").cloned().unwrap_or(Value::Null),
                            "parameters": t.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object", "properties": {}}))
                        }
                    })
                } else {
                    t.clone()
                }
            })
            .collect()
    });

    OpenAIChatRequest {
        model,
        messages,
        stream,
        temperature,
        max_tokens,
        max_completion_tokens: None,
        reasoning_effort,
        stream_options: if stream {
            Some(json!({"include_usage": true}))
        } else {
            None
        },
        tools,
        tool_choice: body.get("tool_choice").cloned(),
        extra: Default::default(),
    }
}

fn incomplete_reason(finish: &str) -> Option<&'static str> {
    match finish {
        "length" => Some("max_output_tokens"),
        "content_filter" => Some("content_filter"),
        _ => None,
    }
}

pub fn convert_chat_json_to_responses(chat_val: &Value, requested_model: &str) -> Value {
    let reason = chat_val
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .and_then(incomplete_reason);
    let status = if reason.is_some() {
        "incomplete"
    } else {
        "completed"
    };
    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let resp_id = format!("resp_{}", uuid::Uuid::new_v4().simple());
    let mut output = Vec::new();
    let mut output_text = String::new();

    if let Some(choice) = chat_val
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
    {
        if let Some(msg) = choice.get("message") {
            if let Some(txt) = msg.get("content").and_then(Value::as_str) {
                if !txt.is_empty() {
                    output_text = txt.to_string();
                    output.push(json!({
                        "id": format!("msg_{}", uuid::Uuid::new_v4().simple()),
                        "type": "message",
                        "status": status,
                        "role": "assistant",
                        "content": [{
                            "type": "output_text",
                            "text": txt,
                            "annotations": []
                        }]
                    }));
                }
            }
            if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
                for tc in tcs {
                    let call_id = tc.get("id").and_then(Value::as_str).unwrap_or("call_0");
                    let name = tc
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool");
                    let args = tc
                        .pointer("/function/arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    output.push(json!({
                        "id": format!("fc_{}", uuid::Uuid::new_v4().simple()),
                        "type": "function_call",
                        "status": status,
                        "call_id": call_id,
                        "name": name,
                        "arguments": args
                    }));
                }
            }
        }
    }

    let in_tok = chat_val
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let out_tok = chat_val
        .pointer("/usage/completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached_tok = chat_val
        .pointer("/usage/prompt_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    json!({
        "id": resp_id,
        "object": "response",
        "created_at": created_at,
        "status": status,
        "incomplete_details": reason.map(|r| json!({"reason":r})),
        "error": null,
        "model": requested_model,
        "output": output,
        "output_text": output_text,
        "usage": {
            "input_tokens": in_tok,
            "input_tokens_details": { "cached_tokens": cached_tok },
            "output_tokens": out_tok,
            "total_tokens": in_tok + out_tok
        }
    })
}

struct ToolCallState {
    item_id: String,
    call_id: String,
    name: String,
    arguments: String,
    output_index: usize,
}

fn format_sse_event(event: &str, data: &Value) -> Bytes {
    Bytes::from(format!("event: {}\ndata: {}\n\n", event, data))
}

pub(super) async fn responses_endpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let uses_previous_response = body
        .get("previous_response_id")
        .is_some_and(|v| !v.is_null());
    let uses_item_reference = body
        .get("input")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|item| item.get("type").and_then(Value::as_str) == Some("item_reference"))
        });
    if uses_previous_response || uses_item_reference {
        let cfg = state.config.read();
        let message = super::format_amr_error_message(
            "Responses API does not support stored response or item references; send the full conversation in input.",
            StatusCode::BAD_REQUEST, &cfg.language, cfg.standardized_error_handling,
        );
        return (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": message, "type": "invalid_request_error", "code": "unsupported_reference"}}))).into_response();
    }
    if !body["model"].as_str().is_some_and(|s| !s.trim().is_empty()) {
        let cfg = state.config.read();
        let message = super::format_amr_error_message(
            "Responses API requires a non-empty model string. Select a model from /v1/models.",
            StatusCode::BAD_REQUEST,
            &cfg.language,
            cfg.standardized_error_handling,
        );
        return (StatusCode::BAD_REQUEST, Json(json!({"error": {
            "message": message, "type": "invalid_request_error", "param": "model", "code": "invalid_model"
        }}))).into_response();
    }
    let chat_req = convert_responses_request_to_chat(&body);
    let is_stream = chat_req.stream;
    let requested_model = chat_req.model.clone();

    let inner_resp = chat_completions(State(state), headers, Json(chat_req)).await;
    let status = inner_resp.status();
    if !status.is_success() {
        return inner_resp;
    }

    if !is_stream {
        let bytes = axum::body::to_bytes(inner_resp.into_body(), 16 * 1024 * 1024)
            .await
            .unwrap_or_default();
        if let Ok(chat_val) = serde_json::from_slice::<Value>(&bytes) {
            let resp_json = convert_chat_json_to_responses(&chat_val, &requested_model);
            return (StatusCode::OK, Json(resp_json)).into_response();
        }
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": {"message": "Upstream returned invalid JSON for /v1/responses", "type": "upstream_error", "code": 502}})),
        )
            .into_response();
    }

    responses_stream(inner_resp.into_body(), requested_model)
}

fn responses_stream(body: Body, requested_model: String) -> Response {
    let resp_id = format!("resp_{}", uuid::Uuid::new_v4().simple());
    let msg_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
    let created_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut inner_stream = body.into_data_stream();

    let out_stream = async_stream::stream! {
        let created_ev = json!({
            "type": "response.created",
            "response": {
                "id": &resp_id,
                "object": "response",
                "created_at": created_at,
                "status": "in_progress",
                "model": &requested_model,
                "output": []
            }
        });
        yield Ok::<Bytes, std::io::Error>(format_sse_event("response.created", &created_ev));

        let mut sse_buf = SseByteBuffer::new();
        let mut msg_started = false;
        let mut msg_output_index: usize = 0;
        let mut next_output_index: usize = 0;
        let mut full_text = String::new();
        let mut tool_calls: BTreeMap<usize, ToolCallState> = BTreeMap::new();
        let mut last_usage = json!({"input_tokens": 0, "output_tokens": 0, "total_tokens": 0});
        let mut stream_failed: Option<Value> = None;
        let mut reason = None;
        let mut finished = false;

        'outer: loop {
            let eof = match inner_stream.next().await {
                Some(Ok(chunk)) => {
                    if let Err(message) = sse_buf.push_bytes(&chunk) {
                        stream_failed = Some(json!({"code":"stream_error","message":message}));
                        break;
                    }
                    false
                }
                None => { sse_buf.terminate_eof(); true }
                Some(Err(_)) => {
                    stream_failed = Some(json!({"code":"stream_error","message":"Interrupted chat stream"}));
                    break;
                }
            };
            while let Some(frame) = sse_buf.next_frame() {
                let data = event_data(&frame);
                let data = data.trim();
                if data.is_empty() { continue; }
                if data == "[DONE]" { break 'outer; }
                let Ok(val) = serde_json::from_str::<Value>(data) else {
                    stream_failed = Some(json!({"code":"stream_error","message":"Invalid chat event"}));
                    break 'outer;
                };
                if let Some(finish) = val.pointer("/choices/0/finish_reason").and_then(Value::as_str) {
                    finished = true;
                    reason = incomplete_reason(finish);
                }
                if let Some(err_val) = val.get("error") {
                    if reason == Some("content_filter") && err_val["code"] == "content_filter" { continue; }
                    stream_failed = Some(err_val.clone());
                    break 'outer;
                }
                if let Some(u) = val.get("usage") {
                    let in_t = u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let out_t = u.get("completion_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let cached_t = u.pointer("/prompt_tokens_details/cached_tokens").and_then(Value::as_u64).unwrap_or(0);
                    last_usage = json!({
                        "input_tokens": in_t,
                        "input_tokens_details": { "cached_tokens": cached_t },
                        "output_tokens": out_t,
                        "total_tokens": in_t + out_t
                    });
                }
                if let Some(delta) = val.pointer("/choices/0/delta") {
                    if let Some(txt) = delta.get("content").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        if !msg_started {
                            msg_started = true;
                            msg_output_index = next_output_index;
                            next_output_index += 1;
                            let added = json!({
                                "type": "response.output_item.added",
                                "output_index": msg_output_index,
                                "item": {
                                    "id": &msg_id,
                                    "type": "message",
                                    "status": "in_progress",
                                    "role": "assistant",
                                    "content": []
                                }
                            });
                            yield Ok(format_sse_event("response.output_item.added", &added));
                        }
                        if full_text.len().saturating_add(txt.len()) > MAX_ACCUMULATED_TEXT_BYTES {
                            stream_failed = Some(json!({"code":"response_too_large","message":"Response text exceeds the buffer limit"}));
                            break 'outer;
                        }
                        full_text.push_str(txt);
                        let ev = json!({
                            "type": "response.output_text.delta",
                            "item_id": &msg_id,
                            "output_index": msg_output_index,
                            "content_index": 0,
                            "delta": txt
                        });
                        yield Ok(format_sse_event("response.output_text.delta", &ev));
                    }
                    if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                        for tc in tcs {
                            let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                            let is_new = !tool_calls.contains_key(&idx);
                            if is_new {
                                let out_idx = next_output_index;
                                next_output_index += 1;
                                let item_id = format!("fc_{}", uuid::Uuid::new_v4().simple());
                                let call_id = tc
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("call_{}", idx));
                                let name = tc
                                    .pointer("/function/name")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("tool")
                                    .to_string();
                                let added = json!({
                                    "type": "response.output_item.added",
                                    "output_index": out_idx,
                                    "item": {
                                        "id": &item_id,
                                        "type": "function_call",
                                        "status": "in_progress",
                                        "call_id": &call_id,
                                        "name": &name,
                                        "arguments": ""
                                    }
                                });
                                yield Ok(format_sse_event("response.output_item.added", &added));
                                tool_calls.insert(idx, ToolCallState {
                                    item_id,
                                    call_id,
                                    name,
                                    arguments: String::new(),
                                    output_index: out_idx,
                                });
                            }
                            if let Some(st) = tool_calls.get_mut(&idx) {
                                if let Some(cid) = tc.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                    st.call_id = cid.to_string();
                                }
                                if let Some(nm) = tc.pointer("/function/name").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                    st.name = nm.to_string();
                                }
                                let args_delta = tc.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("");
                                if !args_delta.is_empty() {
                                    if st.arguments.len().saturating_add(args_delta.len()) > MAX_ACCUMULATED_TEXT_BYTES {
                                        stream_failed = Some(json!({"code":"response_too_large","message":"Tool arguments exceed the buffer limit"}));
                                        break 'outer;
                                    }
                                    st.arguments.push_str(args_delta);
                                    let ev = json!({
                                        "type": "response.function_call_arguments.delta",
                                        "item_id": &st.item_id,
                                        "output_index": st.output_index,
                                        "delta": args_delta
                                    });
                                    yield Ok(format_sse_event("response.function_call_arguments.delta", &ev));
                                }
                            }
                        }
                    }
                }
            }
            if eof { break; }
        }

        if !finished && stream_failed.is_none() {
            stream_failed = Some(json!({"code":"stream_error","message":"Incomplete upstream stream"}));
        }
        if let Some(err_obj) = stream_failed {
            let failed_ev = json!({
                "type": "response.failed",
                "response": {
                    "id": &resp_id,
                    "object": "response",
                    "created_at": created_at,
                    "status": "failed",
                    "error": err_obj,
                    "model": &requested_model,
                    "usage": last_usage
                }
            });
            yield Ok(format_sse_event("response.failed", &failed_ev));
            yield Ok(Bytes::from("data: [DONE]\n\n"));
            return;
        }

        let status = if reason.is_some() { "incomplete" } else { "completed" };
        let event = if reason.is_some() { "response.incomplete" } else { "response.completed" };
        let mut output_items: Vec<(usize, Value)> = Vec::new();
        if msg_started {
            let msg_item = json!({
                "id": &msg_id,
                "type": "message",
                "status": status,
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": &full_text,
                    "annotations": []
                }]
            });
            let done_ev = json!({
                "type": "response.output_item.done",
                "output_index": msg_output_index,
                "item": &msg_item
            });
            yield Ok(format_sse_event("response.output_item.done", &done_ev));
            output_items.push((msg_output_index, msg_item));
        }

        for st in tool_calls.into_values() {
            let args_done = json!({
                "type": "response.function_call_arguments.done",
                "item_id": &st.item_id,
                "output_index": st.output_index,
                "arguments": &st.arguments
            });
            yield Ok(format_sse_event("response.function_call_arguments.done", &args_done));
            let fc_item = json!({
                "id": &st.item_id,
                "type": "function_call",
                "status": status,
                "call_id": &st.call_id,
                "name": &st.name,
                "arguments": &st.arguments
            });
            let item_done = json!({
                "type": "response.output_item.done",
                "output_index": st.output_index,
                "item": &fc_item
            });
            yield Ok(format_sse_event("response.output_item.done", &item_done));
            output_items.push((st.output_index, fc_item));
        }

        output_items.sort_by_key(|(idx, _)| *idx);
        let output: Vec<Value> = output_items.into_iter().map(|(_, v)| v).collect();

        let completed = json!({
            "type": event,
            "response": {
                "id": &resp_id,
                "object": "response",
                "created_at": created_at,
                "status": status,
                "incomplete_details": reason.map(|r| json!({"reason":r})),
                "error": null,
                "model": &requested_model,
                "output": output,
                "output_text": &full_text,
                "usage": last_usage
            }
        });
        yield Ok(format_sse_event(event, &completed));
        yield Ok(Bytes::from("data: [DONE]\n\n"));
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(out_stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod compatibility {
    use super::*;

    async fn replay(input: String) -> Vec<Value> {
        let chunks: Vec<_> = input
            .as_bytes()
            .chunks(3)
            .map(|s| Ok::<_, std::io::Error>(Bytes::copy_from_slice(s)))
            .collect();
        let response = responses_stream(
            Body::from_stream(futures_util::stream::iter(chunks)),
            "fixture".into(),
        );
        let wire = axum::body::to_bytes(response.into_body(), 40960)
            .await
            .unwrap();
        let text = std::str::from_utf8(&wire).unwrap();
        assert_eq!(text.matches("data: [DONE]").count(), 1);
        text.lines()
            .filter_map(|s| s.strip_prefix("data: "))
            .filter(|s| *s != "[DONE]")
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn eof_and_terminal_status_match_buffered_responses() {
        for (finish, event) in [
            ("length", "response.incomplete"),
            ("content_filter", "response.incomplete"),
            ("stop", "response.completed"),
        ] {
            let input = format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"片段\"}},\"finish_reason\":\"{finish}\"}}]}}");
            let events = replay(input).await;
            let end = events.last().unwrap();
            assert_eq!(end["type"], event);
            let reference = convert_chat_json_to_responses(
                &json!({"choices":[{"message":{"content":"片段"},"finish_reason":finish}]}),
                "fixture",
            );
            for key in ["status", "output_text", "incomplete_details"] {
                assert_eq!(end["response"][key], reference[key]);
            }
        }
    }

    #[tokio::test]
    async fn unfinished_and_malformed_chat_events_fail() {
        for wire in [
            "",
            "data: [DONE]\n\n",
            "data: {",
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
        ] {
            let events = replay(wire.into()).await;
            assert_eq!(events.last().unwrap()["type"], "response.failed");
            assert!(!events.iter().any(|e| e["type"] == "response.completed"));
        }
    }

    #[tokio::test]
    async fn tool_argument_fragments_and_final_usage_are_preserved() {
        let mut wire = String::new();
        for call in [
            json!({"index":0,"id":"call_a","function":{"name":"lookup","arguments":"{\"q\":"}}),
            json!({"index":0,"function":{"arguments":"\"東京\"}"}}),
        ] {
            wire.push_str(&format!(
                "data: {}\n\n",
                json!({"choices":[{"delta":{"tool_calls":[call]}}]})
            ));
        }
        wire.push_str("data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}]}\n\ndata: {\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":7}}\n\ndata: [DONE]\n\n");
        let events = replay(wire).await;
        let result = &events.last().unwrap()["response"];
        assert_eq!(result["status"], "completed");
        assert_eq!(result["usage"]["total_tokens"], 11);
        assert_eq!(result["output"][0]["call_id"], "call_a");
        assert_eq!(result["output"][0]["arguments"], r#"{"q":"東京"}"#);
        assert_eq!(
            events
                .iter()
                .filter(|e| e["type"] == "response.function_call_arguments.done")
                .count(),
            1
        );
    }
}
