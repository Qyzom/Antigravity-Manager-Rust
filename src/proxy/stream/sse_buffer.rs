use crate::proxy::mappers::openai::{OpenAIUsage, PromptTokensDetails};
use crate::proxy::stream::StreamLoggingContext;
use serde_json::Value;

const MAX_SSE_BUFFER_BYTES: usize = 4 * 1024 * 1024;

/// A blank line ends an SSE event. Multiple data fields form one payload.
pub(crate) fn event_data(frame: &str) -> std::borrow::Cow<'_, str> {
    let mut lines = frame
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|s| s.strip_prefix(' ').unwrap_or(s));
    let mut data = std::borrow::Cow::Borrowed(lines.next().unwrap_or_default());
    for line in lines {
        data.to_mut().push('\n');
        data.to_mut().push_str(line);
    }
    data
}

/// Byte-level SSE frame buffer that preserves split multi-byte UTF-8 sequences across TCP chunks.
pub(crate) struct SseByteBuffer {
    buf: bytes::BytesMut,
    scanned: usize,
    pending_cr: bool,
    event_size: usize,
}

impl SseByteBuffer {
    pub(crate) fn new() -> Self {
        Self {
            buf: bytes::BytesMut::with_capacity(4096),
            scanned: 0,
            pending_cr: false,
            event_size: 0,
        }
    }

    /// Apply the size limit per event, independent of how TCP split the body.
    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        for &b in bytes {
            let skip = self.pending_cr && b == b'\n';
            self.pending_cr = b == b'\r';
            if skip {
                continue;
            }
            let byte = if self.pending_cr { b'\n' } else { b };
            if byte == b'\n' && self.buf.last() == Some(&b'\n') && self.event_size > 0 {
                self.event_size = 0;
            } else {
                self.event_size += 1;
                if self.event_size > MAX_SSE_BUFFER_BYTES {
                    return Err("Upstream SSE event exceeds 4 MiB");
                }
            }
            self.buf.extend_from_slice(&[byte]);
        }
        Ok(())
    }

    pub(crate) fn next_frame(&mut self) -> Option<String> {
        // A delimiter can straddle two TCP reads. Revisit only the final byte.
        let Some(offset) = self.buf[self.scanned..]
            .windows(2)
            .position(|w| w == b"\n\n")
        else {
            self.scanned = self.buf.len().saturating_sub(1);
            return None;
        };
        let pos = self.scanned + offset;
        self.scanned = 0;
        let frame = self.buf.split_to(pos + 2);
        Some(String::from_utf8_lossy(&frame[..pos]).into_owned())
    }

    pub(crate) fn terminate_eof(&mut self) {
        if !self.buf.is_empty() && !self.buf.ends_with(b"\n\n") {
            self.buf.extend_from_slice(b"\n\n");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_crlf_and_bare_cr_produce_identical_frames() {
        for delimiter in ["\r", "\r\n", "\n"] {
            let data = format!("data: λ{delimiter}{delimiter}data: 二{delimiter}{delimiter}");
            for step in [1, 3, 64] {
                let mut buf = SseByteBuffer::new();
                let mut events = Vec::new();
                for chunk in data.as_bytes().chunks(step) {
                    buf.push_bytes(chunk).unwrap();
                    while let Some(frame) = buf.next_frame() {
                        events.push(frame);
                    }
                }
                assert_eq!(events, ["data: λ", "data: 二"]);
            }
        }
    }

    #[test]
    fn oversized_event_fails_instead_of_trimming_a_partial_payload() {
        let mut buf = SseByteBuffer::new();
        buf.push_bytes(&vec![b'a'; MAX_SSE_BUFFER_BYTES]).unwrap();
        assert!(buf.push_bytes(b"b").is_err());
    }
}

pub(crate) fn record_stream_completion(
    log_ctx: &Option<StreamLoggingContext>,
    in_tok: u64,
    out_tok: u64,
    cached_tok: u64,
    resp_display: &str,
) {
    record_stream_completion_with_status(
        log_ctx,
        200,
        in_tok,
        out_tok,
        cached_tok,
        resp_display,
        None,
    );
}

pub(crate) fn record_stream_completion_with_status(
    log_ctx: &Option<StreamLoggingContext>,
    status_code: u16,
    in_tok: u64,
    out_tok: u64,
    cached_tok: u64,
    resp_display: &str,
    error_message: Option<&str>,
) {
    record_usage(
        log_ctx,
        status_code,
        [in_tok, out_tok, cached_tok, 0],
        resp_display,
        error_message,
    );
}

pub(crate) fn record_generation(
    ctx: &Option<StreamLoggingContext>,
    input: u64,
    output: u64,
    cached: u64,
    thinking: u64,
    display: &str,
    safety_error: Option<&str>,
) {
    let status = if safety_error.is_some() { 422 } else { 200 };
    record_usage(
        ctx,
        status,
        [input, output, cached, thinking],
        display,
        safety_error,
    );
}

fn record_usage(
    log_ctx: &Option<StreamLoggingContext>,
    status_code: u16,
    [in_tok, out_tok, cached_tok, thinking]: [u64; 4],
    resp_display: &str,
    error_message: Option<&str>,
) {
    if let Some(ref ctx) = log_ctx {
        let elapsed = ctx.start_time.elapsed().as_millis() as u64;
        ctx.stats.record_detailed_request_full(
            ctx.method,
            ctx.path,
            &ctx.model,
            status_code,
            in_tok.saturating_add(out_tok).saturating_add(thinking),
            in_tok,
            out_tok,
            cached_tok,
            elapsed,
            &ctx.account_name,
            &ctx.reasoning_effort,
            &ctx.request_headers,
            &ctx.request_body,
            resp_display,
            error_message,
        );
    }
}

pub(crate) fn build_openai_usage(in_tok: u64, out_tok: u64, cached_tok: u64) -> OpenAIUsage {
    OpenAIUsage {
        prompt_tokens: in_tok,
        completion_tokens: out_tok,
        total_tokens: in_tok + out_tok,
        prompt_tokens_details: Some(PromptTokensDetails {
            cached_tokens: cached_tok,
            audio_tokens: 0,
        }),
        completion_tokens_details: None,
        prompt_cache_hit_tokens: if cached_tok > 0 {
            Some(cached_tok)
        } else {
            None
        },
        prompt_cache_miss_tokens: if cached_tok > 0 {
            Some(in_tok.saturating_sub(cached_tok))
        } else {
            None
        },
    }
}

pub(crate) fn resolve_input_tokens(
    total_input: u64,
    log_ctx: &Option<StreamLoggingContext>,
) -> u64 {
    if total_input > 0 {
        total_input
    } else {
        log_ctx
            .as_ref()
            .map(|c| (c.request_body.len() / 4).max(15) as u64)
            .unwrap_or(25)
    }
}

pub(crate) fn format_stream_response_json(
    stream_id: &str,
    model: &str,
    content: &str,
    reasoning: &str,
    in_tok: u64,
    out_tok: u64,
    cached_tok: u64,
) -> String {
    let mut message = serde_json::Map::new();
    message.insert("role".to_string(), Value::String("assistant".to_string()));
    message.insert("content".to_string(), Value::String(content.to_string()));
    if !reasoning.is_empty() {
        message.insert(
            "reasoning_content".to_string(),
            Value::String(reasoning.to_string()),
        );
    }
    let resp = serde_json::json!({
        "id": stream_id,
        "object": "chat.completion",
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": in_tok,
            "completion_tokens": out_tok,
            "total_tokens": in_tok + out_tok,
            "prompt_tokens_details": {
                "cached_tokens": cached_tok
            }
        }
    });
    serde_json::to_string_pretty(&resp).unwrap_or_else(|_| content.to_string())
}
