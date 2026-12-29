use super::{
    sse_buffer::{event_data, SseByteBuffer},
    StreamLoggingContext,
};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};
use std::{collections::BTreeMap, io};

#[derive(Default)]
struct Completion {
    reason: Option<String>,
    has_parts: bool,
    done: bool,
}

impl Completion {
    fn observe(&mut self, value: &Value) {
        if value["promptFeedback"]["blockReason"].is_string() {
            self.reason = Some("SAFETY".into());
        }
        if let Some(candidates) = value["candidates"].as_array() {
            for candidate in candidates {
                self.has_parts |= candidate["content"]["parts"]
                    .as_array()
                    .is_some_and(|parts| {
                        parts.iter().any(|part| {
                            part["text"].as_str().is_some_and(|t| !t.is_empty())
                                || part["functionCall"].is_object()
                                || part["inlineData"].is_object()
                        })
                    });
                if let Some(reason) = candidate["finishReason"].as_str().filter(|v| !v.is_empty()) {
                    self.reason.get_or_insert_with(|| reason.to_owned());
                }
            }
        }
    }

    fn finish(self) -> Option<String> {
        match self.reason {
            Some(reason) if reason != "STOP" || self.has_parts => Some(reason),
            None if self.done && self.has_parts => Some("STOP".into()),
            _ => None,
        }
    }
}

pub(super) enum Event {
    Data(Value),
    Ping,
    End(String),
    Failed,
}

/// Emit content immediately. A candidate finish reason can precede a separate
/// usage event, so only finalize at [DONE] or a clean EOF with a finish reason.
pub(super) fn events(
    mut input: impl Stream<Item = Result<Bytes, wreq::Error>> + Unpin,
) -> impl Stream<Item = Event> {
    async_stream::stream! {
        let mut buffer = SseByteBuffer::new();
        let mut completion = Completion::default();
        let mut ping = tokio::time::interval(std::time::Duration::from_secs(12));
        ping.tick().await;
        'events: loop {
            let item = tokio::select! {
                _ = ping.tick() => { yield Event::Ping; continue; }
                item = input.next() => item,
            };
            let eof = match item {
                Some(Ok(bytes)) => {
                    if buffer.push_bytes(&bytes).is_err() { yield Event::Failed; return; }
                    false
                }
                Some(Err(_)) => { yield Event::Failed; return; }
                None => { buffer.terminate_eof(); true }
            };
            while let Some(frame) = buffer.next_frame() {
                let data = event_data(&frame);
                if data.trim().is_empty() { continue; }
                if data.trim() == "[DONE]" { completion.done = true; break 'events; }
                let Ok(value) = serde_json::from_str(&data) else { yield Event::Failed; return; };
                let response = unwrap_response(value);
                if !response.is_object() || response.get("error").is_some() { yield Event::Failed; return; }
                if response.as_object().is_some_and(|obj| obj.is_empty()) { continue; }
                completion.observe(&response);
                yield Event::Data(response);
            }
            if eof { break; }
        }
        yield completion.finish().map_or(Event::Failed, Event::End);
    }
}

fn unwrap_response(value: Value) -> Value {
    let Value::Object(mut object) = value else {
        return Value::Null;
    };
    if let Some(response) = object.remove("response") {
        return response;
    }
    for key in ["traceId", "remainingCredits", "consumedCredits"] {
        object.remove(key);
    }
    Value::Object(object)
}

/// Metadata can arrive separately from the candidate it describes. Append parts
/// in wire order and update only the fields present in each subsequent event.
#[derive(Default)]
struct Generation {
    fields: serde_json::Map<String, Value>,
    candidates: BTreeMap<u64, Value>,
}

impl Generation {
    fn push(&mut self, chunk: Value) {
        let Value::Object(mut object) = chunk else {
            return;
        };
        if let Some(Value::Array(candidates)) = object.remove("candidates") {
            for (position, candidate) in candidates.into_iter().enumerate() {
                let Value::Object(mut fields) = candidate else {
                    continue;
                };
                let index = fields
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(position as u64);
                let dest = self.candidates.entry(index).or_insert_with(|| json!({}));
                if let Some(Value::Object(mut content)) = fields.remove("content") {
                    if let Some(Value::Array(parts)) = content.remove("parts") {
                        let list = &mut dest["content"]["parts"];
                        if let Some(existing) = list.as_array_mut() {
                            existing.extend(parts);
                        } else {
                            *list = Value::Array(parts);
                        }
                    }
                    for (key, value) in content {
                        dest["content"][key] = value;
                    }
                }
                for (key, value) in fields {
                    dest[key] = value;
                }
            }
        }
        if let Some(Value::Object(usage)) = object.remove("usageMetadata") {
            let dest = self
                .fields
                .entry("usageMetadata")
                .or_insert_with(|| json!({}));
            for (key, value) in usage {
                dest[key] = value;
            }
        }
        self.fields.extend(object);
    }

    fn finish(mut self) -> Value {
        if !self.candidates.is_empty() {
            self.fields.insert(
                "candidates".into(),
                Value::Array(self.candidates.into_values().collect()),
            );
        }
        Value::Object(self.fields)
    }
}

pub(crate) fn merge_sse_or_json_response(body: &str) -> Value {
    if let Ok(value) = serde_json::from_str(body) {
        return unwrap_response(value);
    }
    let mut result = Generation::default();
    let mut completion = Completion::default();
    let mut buffer = SseByteBuffer::new();
    if buffer.push_bytes(body.as_bytes()).is_err() {
        return Value::Null;
    }
    buffer.terminate_eof();
    while let Some(frame) = buffer.next_frame() {
        let data = event_data(&frame);
        if data.trim() == "[DONE]" {
            completion.done = true;
            break;
        }
        if data.trim().is_empty() {
            continue;
        }
        let Ok(chunk) = serde_json::from_str(&data) else {
            return Value::Null;
        };
        let chunk = unwrap_response(chunk);
        if !chunk.is_object() || chunk.get("error").is_some() {
            return Value::Null;
        }
        completion.observe(&chunk);
        result.push(chunk);
    }
    if completion.finish().is_some() {
        result.finish()
    } else {
        Value::Null
    }
}

/// Gemini Native clients expect GenerateContentResponse events without the
/// Cloud Code envelope. Never forward trace IDs or account credit metadata.
pub(crate) fn native_stream(
    input: impl Stream<Item = Result<Bytes, wreq::Error>> + Unpin,
    ctx: Option<StreamLoggingContext>,
) -> impl Stream<Item = Result<Bytes, io::Error>> {
    async_stream::stream! {
        let mut usage = [0u64;4];
        let mut failed = true;
        let events = events(input);
        futures_util::pin_mut!(events);
        while let Some(event) = events.next().await {
            let response = match event {
                Event::Ping => { yield Ok(Bytes::from_static(b": ping\n\n")); continue; }
                Event::End(_) => {failed = false; break;}
                Event::Failed => break,
                Event::Data(response) => response,
            };
                for (counter,key) in usage.iter_mut().zip(["promptTokenCount","candidatesTokenCount","cachedContentTokenCount","thoughtsTokenCount"]) {
                    if let Some(n) = response["usageMetadata"][key].as_u64() { *counter = n; }
                }
                yield Ok(Bytes::from(format!("data: {response}\n\n")));
        }
        let error = failed.then_some("Invalid or interrupted Gemini stream");
        if let Some(ctx) = ctx {
            let [input, output, cached, thinking] = usage;
            ctx.stats.record_detailed_request_full(
                ctx.method, ctx.path, &ctx.model, if error.is_some() {502} else {200},
                input.saturating_add(output).saturating_add(thinking), input, output, cached,
                ctx.start_time.elapsed().as_millis() as u64, &ctx.account_name, &ctx.reasoning_effort,
                &ctx.request_headers, &ctx.request_body, "Gemini SSE", error,
            );
        }
        if let Some(message) = error { yield Err(io::Error::other(message)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENTS: &str = concat!(
        ": ping\r\n\r\ndata: {\"response\":{\r\ndata: \"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Привет\"}]}}],\"usageMetadata\":{\"promptTokenCount\":7}},\"traceId\":\"private\"}\r\n\r\n",
        "data:{\"candidates\":[{\"finishReason\":\"STOP\"}]}\n\n",
        "data: {\"response\":{\"usageMetadata\":{\"candidatesTokenCount\":3}}}"
    );

    #[test]
    fn invalid_tail_does_not_turn_partial_content_into_success() {
        let partial = format!("{EVENTS}\n\ndata: {{");
        assert!(merge_sse_or_json_response(&partial).is_null());
        let complete = format!("{EVENTS}\n\ndata: [DONE]\n\ndata: {{");
        assert_eq!(
            merge_sse_or_json_response(&complete),
            merge_sse_or_json_response(EVENTS)
        );
    }

    #[test]
    fn blocked_prompt_without_candidates_maps_to_refusal() {
        let response = merge_sse_or_json_response(
            r#"{"response":{"promptFeedback":{"blockReason":"SAFETY"}}}"#,
        );
        let openai =
            crate::proxy::antigravity::convert_antigravity_response_to_openai(&response, "test");
        let claude =
            crate::proxy::antigravity::convert_antigravity_response_to_claude(&response, "test");
        assert_eq!(
            openai.choices[0].finish_reason.as_deref(),
            Some("content_filter")
        );
        assert_eq!(claude["stop_reason"], "refusal");
    }

    #[test]
    fn usage_only_tail_preserves_content_and_finish() {
        let value = merge_sse_or_json_response(EVENTS);
        assert_eq!(
            value["candidates"][0]["content"]["parts"][0]["text"],
            "Привет"
        );
        assert_eq!(value["candidates"][0]["finishReason"], "STOP");
        assert_eq!(
            value["usageMetadata"],
            json!({"promptTokenCount":7,"candidatesTokenCount":3})
        );
    }

    #[test]
    fn candidates_stay_separate_across_reordered_events() {
        let mut gen = Generation::default();
        let tool = json!({"functionCall":{"name":"test"},"thoughtSignature":"sig"});
        gen.push(json!({"candidates":[{"index":1,"content":{"parts":[tool]}},{"index":0,"content":{"parts":[{"text":"A"}]}}]}));
        gen.push(json!({"candidates":[{"index":0,"content":{"parts":[{"text":"B"}]}}]}));
        let value = gen.finish();
        assert_eq!(
            value["candidates"][0]["content"]["parts"],
            json!([{"text":"A"},{"text":"B"}])
        );
        assert_eq!(value["candidates"][1]["content"]["parts"][0], tool);
    }

    #[tokio::test]
    async fn compatibility_rejects_partial_or_error_streams_in_both_modes() {
        for input in [
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"partial\"}]}}]}",
            "data: {\"error\":{\"code\":503}}",
            "data: {\"response\":{\"usageMetadata\":{}}}",
            "data: [DONE]",
        ] {
            assert!(merge_sse_or_json_response(input).is_null());
            let stream = native_stream(
                futures_util::stream::iter([Ok(Bytes::from_static(input.as_bytes()))]),
                None,
            );
            let events = stream.collect::<Vec<_>>().await;
            assert!(events.last().unwrap().is_err());
        }
    }

    #[tokio::test]
    async fn native_stream_matches_buffered_result_even_split_byte_by_byte() {
        let input = futures_util::stream::iter(
            EVENTS
                .as_bytes()
                .chunks(1)
                .map(|b| Ok(Bytes::copy_from_slice(b))),
        );
        let output = native_stream(input, None);
        futures_util::pin_mut!(output);
        let mut text = String::new();
        while let Some(item) = output.next().await {
            text.push_str(std::str::from_utf8(&item.unwrap()).unwrap());
        }
        assert!(!text.contains("private"));
        assert!(!text.contains("response"));
        assert_eq!(
            merge_sse_or_json_response(&text),
            merge_sse_or_json_response(EVENTS)
        );
    }
}
