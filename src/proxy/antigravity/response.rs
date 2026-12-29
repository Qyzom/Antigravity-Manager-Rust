use super::{extract_grounding_info, record_thought_signature};
use crate::proxy::mappers::openai::*;
use serde_json::Value;

/// Returns the decoded byte length of a base64 payload (ignoring whitespace).
pub fn base64_decoded_len(b64: &str) -> usize {
    let clean: Vec<u8> = b64.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let padding = clean
        .iter()
        .rev()
        .take_while(|&&b| b == b'=')
        .count()
        .min(2);
    ((clean.len() / 4) * 3).saturating_sub(padding)
}

fn image_size_label(b64: &str) -> usize {
    base64_decoded_len(b64)
}

fn append_claude_text(blocks: &mut Vec<Value>, kind: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = blocks.last_mut().filter(|b| b["type"] == kind) {
        if let Value::String(previous) = &mut last[kind] {
            previous.push_str(text);
            return;
        }
    }
    blocks.push(serde_json::json!({"type":kind, (kind): text}));
}

pub fn convert_antigravity_response_to_claude(raw: &Value, model: &str) -> Value {
    let actual = raw.get("response").unwrap_or(raw);
    let mut content_blocks = Vec::new();
    let mut has_tools = false;
    let mut finish_reason_raw: Option<&str> = None;

    if let Some(candidates) = actual.get("candidates").and_then(|c| c.as_array()) {
        for candidate in candidates {
            if let Some(fr) = candidate.get("finishReason").and_then(|f| f.as_str()) {
                finish_reason_raw = Some(fr);
            }
            if let Some(parts) = candidate
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    let is_thought = part
                        .get("thought")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if let Some(fc) = part.get("functionCall") {
                        let name = fc.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                        let args_val = fc.get("args").cloned().unwrap_or(serde_json::json!({}));
                        let call_id = fc
                            .get("id")
                            .and_then(|i| i.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("toolu_{}", uuid::Uuid::new_v4().simple()));
                        if let Some(sig) = part
                            .get("thoughtSignature")
                            .or_else(|| part.get("thought_signature"))
                            .or_else(|| candidate.get("thoughtSignature"))
                            .or_else(|| candidate.get("thought_signature"))
                            .and_then(|s| s.as_str())
                        {
                            record_thought_signature(&call_id, name, sig);
                        }
                        has_tools = true;
                        content_blocks.push(serde_json::json!({
                            "type": "tool_use",
                            "id": call_id,
                            "name": name,
                            "input": args_val
                        }));
                    } else if let Some(txt) = part.get("text").and_then(|t| t.as_str()) {
                        append_claude_text(
                            &mut content_blocks,
                            if is_thought { "thinking" } else { "text" },
                            txt,
                        );
                        if is_thought && !txt.is_empty() {
                            if let Some(sig) = part
                                .get("thoughtSignature")
                                .or_else(|| part.get("thought_signature"))
                                .and_then(Value::as_str)
                            {
                                if let Some(block) = content_blocks.last_mut() {
                                    block["signature"] = Value::String(sig.to_owned());
                                }
                            }
                        }
                    } else if let Some(inline) = part.get("inlineData") {
                        let mime = inline
                            .get("mimeType")
                            .and_then(|m| m.as_str())
                            .unwrap_or("image/png");
                        if let Some(b64) = inline.get("data").and_then(|d| d.as_str()) {
                            append_claude_text(&mut content_blocks,"text",&format!("[Generated Image: {} bytes, {}]\n![Generated Image](data:{};base64,{})", image_size_label(b64), mime, mime, b64));
                        }
                    }
                }
            }
        }
    }

    let (_gq, _gr, sources_md) = extract_grounding_info(actual);
    append_claude_text(&mut content_blocks, "text", &sources_md);
    if content_blocks.is_empty() {
        content_blocks.push(serde_json::json!({"type":"text","text":""}));
    }

    let is_explicit_safety = actual["promptFeedback"]["blockReason"].is_string()
        || matches!(
            finish_reason_raw,
            Some("SAFETY" | "RECITATION" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII")
        );
    let is_thought_only_safety_stop = (finish_reason_raw == Some("STOP")
        || finish_reason_raw.is_none())
        && !has_tools
        && !content_blocks
            .iter()
            .any(|b| b["text"].as_str().is_some_and(|s| !s.trim().is_empty()))
        && content_blocks.iter().any(|b| b["type"] == "thinking");
    let stop_reason = if has_tools {
        "tool_use"
    } else if is_explicit_safety || is_thought_only_safety_stop {
        "refusal"
    } else if finish_reason_raw == Some("MAX_TOKENS") {
        "max_tokens"
    } else {
        "end_turn"
    };

    let mut prompt_tok = 0;
    let mut cand_tok = 0;
    let mut cached_tok = 0;
    if let Some(usage) = actual.get("usageMetadata") {
        if let Some(pt) = usage.get("promptTokenCount").and_then(|v| v.as_u64()) {
            prompt_tok = pt;
        }
        if let Some(ct) = usage.get("candidatesTokenCount").and_then(|v| v.as_u64()) {
            cand_tok = ct;
        }
        if let Some(cct) = usage
            .get("cachedContentTokenCount")
            .and_then(|v| v.as_u64())
        {
            cached_tok = cct;
        }
    }

    let mut usage_obj = serde_json::json!({
        "input_tokens": prompt_tok,
        "output_tokens": cand_tok
    });
    if cached_tok > 0 {
        usage_obj["cache_read_input_tokens"] = serde_json::json!(cached_tok);
    }

    serde_json::json!({
        "id": format!("msg_{}", uuid::Uuid::new_v4().simple()),
        "type": "message",
        "role": "assistant",
        "content": content_blocks,
        "model": model,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": usage_obj
    })
}

pub fn convert_antigravity_response_to_openai(raw: &Value, model: &str) -> OpenAIChatResponse {
    let actual = raw.get("response").unwrap_or(raw);
    let mut full_text = String::new();
    let mut thinking_text = None;
    let mut tool_calls = Vec::new();
    let mut finish_reason_raw: Option<&str> = None;

    if let Some(candidates) = actual.get("candidates").and_then(|c| c.as_array()) {
        for candidate in candidates {
            if let Some(fr) = candidate.get("finishReason").and_then(|f| f.as_str()) {
                finish_reason_raw = Some(fr);
            }
            if let Some(parts) = candidate
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    let is_thought = part
                        .get("thought")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if let Some(fc) = part.get("functionCall") {
                        let name = fc.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                        let args_val = fc.get("args").cloned().unwrap_or(serde_json::json!({}));
                        let args_str =
                            serde_json::to_string(&args_val).unwrap_or_else(|_| "{}".to_string());
                        let call_id = fc
                            .get("id")
                            .and_then(|i| i.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("call_{}", uuid::Uuid::new_v4().simple()));
                        if let Some(sig) = part
                            .get("thoughtSignature")
                            .or_else(|| part.get("thought_signature"))
                            .or_else(|| candidate.get("thoughtSignature"))
                            .or_else(|| candidate.get("thought_signature"))
                            .and_then(|s| s.as_str())
                        {
                            record_thought_signature(&call_id, name, sig);
                        }
                        tool_calls.push(serde_json::json!({
                            "id": call_id,
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": args_str
                            }
                        }));
                    } else if let Some(txt) = part.get("text").and_then(|t| t.as_str()) {
                        if is_thought {
                            let entry = thinking_text.get_or_insert_with(String::new);
                            entry.push_str(txt);
                        } else {
                            full_text.push_str(txt);
                        }
                    } else if let Some(inline) = part.get("inlineData") {
                        let mime = inline
                            .get("mimeType")
                            .and_then(|m| m.as_str())
                            .unwrap_or("image/png");
                        if let Some(b64) = inline.get("data").and_then(|d| d.as_str()) {
                            full_text.push_str(&format!("[Generated Image: {} bytes, {}]\n![Generated Image](data:{};base64,{})", image_size_label(b64), mime, mime, b64));
                        }
                    }
                }
            }
        }
    }

    let (_queries, _sources, sources_md) = extract_grounding_info(actual);
    if !sources_md.is_empty() {
        full_text.push_str(&sources_md);
    }

    let is_thought_only_safety_stop = finish_reason_raw == Some("STOP")
        && full_text.trim().is_empty()
        && tool_calls.is_empty()
        && thinking_text
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty());

    let finish_reason = if !tool_calls.is_empty() {
        Some("tool_calls".to_string())
    } else if is_thought_only_safety_stop || actual["promptFeedback"]["blockReason"].is_string() {
        Some("content_filter".to_string())
    } else {
        Some(
            match finish_reason_raw {
                Some("MAX_TOKENS") => "length",
                Some("SAFETY")
                | Some("RECITATION")
                | Some("BLOCKLIST")
                | Some("PROHIBITED_CONTENT")
                | Some("SPII") => "content_filter",
                _ => "stop",
            }
            .to_string(),
        )
    };

    let mut prompt_tok = 0;
    let mut cand_tok = 0;
    let mut cached_tok = 0;
    let mut thoughts_tok = 0;
    if let Some(usage) = actual.get("usageMetadata") {
        if let Some(pt) = usage.get("promptTokenCount").and_then(|v| v.as_u64()) {
            prompt_tok = pt;
        }
        if let Some(ct) = usage.get("candidatesTokenCount").and_then(|v| v.as_u64()) {
            cand_tok = ct;
        }
        if let Some(cct) = usage
            .get("cachedContentTokenCount")
            .and_then(|v| v.as_u64())
        {
            cached_tok = cct;
        }
        if let Some(tt) = usage.get("thoughtsTokenCount").and_then(|v| v.as_u64()) {
            thoughts_tok = tt;
        }
    }

    OpenAIChatResponse {
        id: format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        object: "chat.completion".to_string(),
        created: chrono::Utc::now().timestamp() as u64,
        model: model.to_string(),
        system_fingerprint: "fp_antigravity_hub".to_string(),
        choices: vec![OpenAIChoice {
            index: 0,
            message: OpenAIMessage {
                role: "assistant".to_string(),
                content: Value::String(full_text),
                reasoning_content: thinking_text,
                refusal: None,
                name: None,
                tool_calls: if tool_calls.is_empty() {
                    None
                } else {
                    Some(tool_calls)
                },
                tool_call_id: None,
            },
            logprobs: None,
            finish_reason,
        }],
        usage: Some(OpenAIUsage {
            prompt_tokens: prompt_tok,
            completion_tokens: cand_tok,
            total_tokens: prompt_tok + cand_tok,
            prompt_tokens_details: Some(PromptTokensDetails {
                cached_tokens: cached_tok,
                audio_tokens: 0,
            }),
            completion_tokens_details: Some(CompletionTokensDetails {
                reasoning_tokens: thoughts_tok,
                audio_tokens: 0,
                accepted_prediction_tokens: 0,
                rejected_prediction_tokens: 0,
            }),
            prompt_cache_hit_tokens: if cached_tok > 0 {
                Some(cached_tok)
            } else {
                None
            },
            prompt_cache_miss_tokens: if cached_tok > 0 {
                Some(prompt_tok.saturating_sub(cached_tok))
            } else {
                None
            },
        }),
    }
}
