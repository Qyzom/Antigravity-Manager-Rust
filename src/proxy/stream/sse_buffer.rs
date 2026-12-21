use crate::proxy::mappers::openai::{OpenAIUsage, PromptTokensDetails};
use crate::proxy::stream::StreamLoggingContext;
use serde_json::Value;

const MAX_SSE_BUFFER_BYTES: usize = 4 * 1024 * 1024;

/// Byte-level SSE frame buffer that preserves split multi-byte UTF-8 sequences across TCP chunks.
pub(crate) struct SseByteBuffer {
    buf: Vec<u8>,
}

impl SseByteBuffer {
    pub(crate) fn new() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
        }
    }

    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) {
        if self.buf.len() + bytes.len() > MAX_SSE_BUFFER_BYTES {
            log::warn!(
                "SSE buffer exceeded {} bytes without frame boundary; trimming oldest data",
                MAX_SSE_BUFFER_BYTES
            );
            if let Some(pos) = self.buf.windows(2).rposition(|w| w == b"\n\n") {
                self.buf.drain(..pos + 2);
            } else {
                let keep_from = self.buf.len().saturating_sub(64 * 1024);
                self.buf.drain(..keep_from);
            }
        }
        // Strip '\r' on the fly so frame boundaries are always normalized to "\n\n".
        for &b in bytes {
            if b != b'\r' {
                self.buf.push(b);
            }
        }
    }

    pub(crate) fn next_frame(&mut self) -> Option<String> {
        let pos = self.buf.windows(2).position(|w| w == b"\n\n")?;
        let frame = String::from_utf8_lossy(&self.buf[..pos]).into_owned();
        self.buf.drain(..pos + 2);
        Some(frame)
    }

    pub(crate) fn terminate_eof(&mut self) {
        if !self.buf.is_empty() && !self.buf.ends_with(b"\n\n") {
            self.buf.extend_from_slice(b"\n\n");
        }
    }
}

pub(crate) fn record_stream_completion(
    log_ctx: &Option<StreamLoggingContext>,
    in_tok: u64,
    out_tok: u64,
    cached_tok: u64,
    resp_display: &str,
) {
    record_stream_completion_with_status(log_ctx, 200, in_tok, out_tok, cached_tok, resp_display, None);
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
    if let Some(ref ctx) = log_ctx {
        let elapsed = ctx.start_time.elapsed().as_millis() as u64;
        ctx.stats.record_detailed_request_full(
            ctx.method,
            ctx.path,
            &ctx.model,
            status_code,
            in_tok + out_tok,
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
        prompt_cache_hit_tokens: if cached_tok > 0 { Some(cached_tok) } else { None },
        prompt_cache_miss_tokens: if cached_tok > 0 {
            Some(in_tok.saturating_sub(cached_tok))
        } else {
            None
        },
    }
}

pub(crate) fn resolve_input_tokens(total_input: u64, log_ctx: &Option<StreamLoggingContext>) -> u64 {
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
