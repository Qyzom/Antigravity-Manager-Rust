use super::{
    sse_buffer::{event_data, SseByteBuffer},
    StreamLoggingContext,
};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};
use std::{collections::BTreeMap, io};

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
    let normalized = body.replace("\r\n", "\n");
    for frame in normalized.split("\n\n") {
        let data = event_data(frame);
        if data.trim() == "[DONE]" {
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
        result.push(chunk);
    }
    result.finish()
}

/// Gemini Native clients expect GenerateContentResponse events without the
/// Cloud Code envelope. Never forward trace IDs or account credit metadata.
pub(crate) fn native_stream(
    mut input: impl Stream<Item = Result<Bytes, wreq::Error>> + Unpin,
    ctx: Option<StreamLoggingContext>,
) -> impl Stream<Item = Result<Bytes, io::Error>> {
    async_stream::stream! {
        let mut buffer = SseByteBuffer::new();
        let mut usage = [0u64;4];
        let mut seen = false;
        let mut failed = false;
        'events: loop {
            let eof = match input.next().await {
                Some(Ok(bytes)) => { buffer.push_bytes(&bytes); false }
                Some(Err(_)) => { failed = true; break; }
                None => { buffer.terminate_eof(); true }
            };
            while let Some(frame) = buffer.next_frame() {
                let data = event_data(&frame);
                if data.trim().is_empty() { continue; }
                if data.trim() == "[DONE]" { break 'events; }
                let Ok(value) = serde_json::from_str(&data) else { failed = true; break 'events; };
                let response = unwrap_response(value);
                if !response.is_object() || response.get("error").is_some() { failed = true; break 'events; }
                if response.as_object().is_some_and(|obj| obj.is_empty()) { continue; }
                seen = true;
                for (counter,key) in usage.iter_mut().zip(["promptTokenCount","candidatesTokenCount","cachedContentTokenCount","thoughtsTokenCount"]) {
                    if let Some(n) = response["usageMetadata"][key].as_u64() { *counter = n; }
                }
                yield Ok(Bytes::from(format!("data: {response}\n\n")));
            }
            if eof { break; }
        }
        let error = (failed || !seen).then_some("Invalid or interrupted Gemini stream");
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
