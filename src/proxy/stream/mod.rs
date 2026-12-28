pub mod claude;
pub(crate) mod gemini;
pub mod openai;
pub mod sse_buffer;

pub use claude::process_antigravity_to_claude_stream;
pub use openai::{process_antigravity_to_openai_stream, process_claude_to_openai_stream};

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct StreamLoggingContext {
    pub stats: Arc<crate::proxy::stats::ProxyStats>,
    pub method: &'static str,
    pub path: &'static str,
    pub model: String,
    pub account_name: String,
    pub reasoning_effort: String,
    pub request_headers: String,
    pub request_body: String,
    pub start_time: Instant,
}

/// Helper to divide large text blocks into smooth word/punctuation chunks for natural streaming UI rendering.
pub fn emit_smooth_chunks(text: &str) -> Vec<&str> {
    if text.len() <= 20 {
        return vec![text];
    }
    let mut parts = Vec::new();
    let mut last = 0;
    for (i, c) in text.char_indices() {
        let chunk_len = i - last;
        let is_delimiter = matches!(
            c,
            ' ' | '\n' | '\t' | '.' | ',' | ';' | '}' | ')' | '{' | '('
        );
        if (is_delimiter && chunk_len >= 8) || chunk_len >= 28 {
            let next_idx = i + c.len_utf8();
            parts.push(&text[last..next_idx]);
            last = next_idx;
        }
    }
    if last < text.len() {
        parts.push(&text[last..]);
    }
    parts
}

pub fn pass_through_stream(
    mut upstream_stream: Pin<Box<dyn Stream<Item = Result<Bytes, wreq::Error>> + Send>>,
    log_ctx: Option<StreamLoggingContext>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> {
    async_stream::stream! {
        let mut total_bytes = 0usize;
        while let Some(item) = upstream_stream.next().await {
            match item {
                Ok(bytes) => {
                    total_bytes += bytes.len();
                    yield Ok(bytes);
                }
                Err(_) => break,
            }
        }

        if let Some(ctx) = log_ctx {
            let elapsed = ctx.start_time.elapsed().as_millis() as u64;
            let est_out_tok = (total_bytes / 4).max(1) as u64;
            let est_in_tok = (ctx.request_body.len() / 4).max(10) as u64;
            ctx.stats.record_detailed_request_exact(
                ctx.method,
                ctx.path,
                &ctx.model,
                200,
                est_in_tok + est_out_tok,
                est_in_tok,
                est_out_tok,
                elapsed,
                &ctx.account_name,
                &ctx.reasoning_effort,
                &ctx.request_headers,
                &ctx.request_body,
                &format!("[Pass-Through Stream Completed: {} bytes transferred]", total_bytes),
                None,
            );
        }
    }
}

/// Wraps a byte stream with an `AccountSlotGuard` so the per-account concurrency slot
/// remains held until the upstream stream finishes or the client disconnects.
pub fn attach_slot_guard<S>(
    inner: S,
    guard: crate::proxy::balancer::AccountSlotGuard,
) -> Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send>>
where
    S: Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
{
    Box::pin(async_stream::stream! {
        let _guard = guard;
        futures_util::pin_mut!(inner);
        while let Some(item) = inner.next().await {
            yield item;
        }
    })
}
