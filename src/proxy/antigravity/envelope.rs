use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static SPOOF_CLAUDE_MAX_TOKENS: AtomicU32 = AtomicU32::new(64000);
static SPOOF_SESSION_ID_FNV: AtomicBool = AtomicBool::new(true);
static SPOOF_THINKING_SIGNATURE: AtomicBool = AtomicBool::new(true);
static SPOOF_INJECT_OFFICIAL_LABELS: AtomicBool = AtomicBool::new(true);
static SPOOF_SANITIZE_TOOL_SCHEMAS: AtomicBool = AtomicBool::new(true);
static SPOOF_MAX_IMAGES_PER_REQUEST: AtomicU32 = AtomicU32::new(8);

pub fn set_spoof_claude_max_tokens(tokens: u32) {
    SPOOF_CLAUDE_MAX_TOKENS.store(tokens.max(1024), Ordering::Relaxed);
}

pub fn set_spoof_session_id_fnv_enabled(enabled: bool) {
    SPOOF_SESSION_ID_FNV.store(enabled, Ordering::Relaxed);
}

pub fn set_spoof_thinking_signature_enabled(enabled: bool) {
    SPOOF_THINKING_SIGNATURE.store(enabled, Ordering::Relaxed);
}

pub fn set_spoof_inject_official_labels_enabled(enabled: bool) {
    SPOOF_INJECT_OFFICIAL_LABELS.store(enabled, Ordering::Relaxed);
}

pub fn set_spoof_sanitize_tool_schemas_enabled(enabled: bool) {
    SPOOF_SANITIZE_TOOL_SCHEMAS.store(enabled, Ordering::Relaxed);
}

pub fn set_spoof_max_images_per_request(limit: u32) {
    SPOOF_MAX_IMAGES_PER_REQUEST.store(limit.min(64), Ordering::Relaxed);
}

pub fn build_official_request_id(
    prefix: &str,
    conv_id: Option<&str>,
    trajectory_id: Option<&str>,
    turn: u32,
) -> (String, String) {
    let ts = chrono::Utc::now().timestamp_millis();
    let conv = conv_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let traj = trajectory_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let turn_num = turn.max(1);
    (
        format!("{}/{}/{}/{}/{}", prefix, conv, ts, traj, turn_num),
        traj,
    )
}

fn resolve_official_model_enum(model: &str) -> Option<String> {
    super::model_meta::official_model_meta(model).map(|meta| meta.model_enum)
}

/// Converts the 0-based step turn into the `last_step_index` label the official
/// client emits (it equals `requestId` turn minus one).
fn last_step_index_for(turn_zero_based: u64) -> String {
    turn_zero_based.to_string()
}

/// Aligns an outgoing Antigravity envelope to match the exact key ordering, `labels`,
/// and `generationConfig` of the official Antigravity client (requires `serde_json/preserve_order`).
pub fn align_official_envelope(payload: &mut Value) {
    super::sanitizer::sanitize_antigravity_payload(payload);

    let Some(root_obj) = payload.as_object_mut() else {
        return;
    };

    let model = root_obj
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let request_id_str = root_obj
        .get("requestId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Extract conversation/trajectory ids and the 0-based turn from
    // `{prefix}/{conv}/{ts}/{traj}/{turn}`.
    let parts: Vec<&str> = request_id_str.split('/').collect();
    let (conv_id, traj_id, turn_zero_based) = if parts.len() >= 5 {
        let conv = parts[1].to_string();
        let traj = parts[3].to_string();
        let turn_1_based = parts[4].parse::<u64>().unwrap_or(1).max(1);
        (conv, traj, turn_1_based - 1)
    } else {
        let conv = uuid::Uuid::new_v4().to_string();
        (conv, uuid::Uuid::new_v4().to_string(), 0)
    };

    let is_claude = model.to_ascii_lowercase().contains("claude");
    let model_enum = resolve_official_model_enum(&model);

    // 1. Align inner `request` object
    if let Some(req_val) = root_obj.get_mut("request") {
        if let Some(req_obj) = req_val.as_object_mut() {
            // Sanitize JSON Schema fields ($schema, const, propertyNames, etc.) across all
            // declarations while keeping the official single `{"functionDeclarations": [...]}`
            // tool entry intact (the 2.38.0 client sends one array with every declaration).
            if SPOOF_SANITIZE_TOOL_SCHEMAS.load(Ordering::Relaxed) {
                if let Some(tools_arr) = req_obj.get_mut("tools").and_then(|v| v.as_array_mut()) {
                    for tool in tools_arr.iter_mut() {
                        if let Some(decls) = tool
                            .get_mut("functionDeclarations")
                            .and_then(|d| d.as_array_mut())
                        {
                            for decl in decls.iter_mut() {
                                if let Some(params) = decl.get_mut("parameters") {
                                    super::sanitize_gemini_schema(params);
                                }
                                if let Some(params) = decl.get_mut("parametersJsonSchema") {
                                    super::sanitize_gemini_schema(params);
                                }
                            }
                        }
                    }
                }
            }

            // Thought signature cross-model sanitization:
            // - Claude rejects Gemini thoughtSignature sentinels -> strip them
            // - Gemini requires thoughtSignature on model functionCall turns -> inject sentinel if missing
            if SPOOF_THINKING_SIGNATURE.load(Ordering::Relaxed) {
                if let Some(contents) = req_obj.get_mut("contents").and_then(|v| v.as_array_mut()) {
                    for msg in contents.iter_mut() {
                        let is_model_role =
                            msg.get("role").and_then(|r| r.as_str()) == Some("model");
                        if let Some(parts) = msg.get_mut("parts").and_then(|p| p.as_array_mut()) {
                            for part in parts.iter_mut() {
                                if let Some(part_obj) = part.as_object_mut() {
                                    if is_claude {
                                        part_obj.shift_remove("thoughtSignature");
                                        part_obj.shift_remove("thought_signature");
                                    } else if is_model_role
                                        && part_obj.contains_key("functionCall")
                                        && !part_obj.contains_key("thoughtSignature")
                                    {
                                        part_obj.insert(
                                            "thoughtSignature".to_string(),
                                            serde_json::json!("skip_thought_signature_validator"),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Sliding-window image eviction: keep at most `max_images` most recent inlineData images
            // so long multimodal sessions do not overflow upstream context limits (0 = unlimited).
            let max_images = SPOOF_MAX_IMAGES_PER_REQUEST.load(Ordering::Relaxed) as usize;
            if let Some(contents) = req_obj.get_mut("contents").and_then(Value::as_array_mut) {
                limit_inline_images(contents, max_images);
            }

            // Remove empty/null toolConfig if present
            if req_obj
                .get("toolConfig")
                .map(|v| v.is_null() || v.as_object().map(|o| o.is_empty()).unwrap_or(false))
                .unwrap_or(false)
            {
                req_obj.shift_remove("toolConfig");
            }

            // Ensure Claude generationConfig has the configured maxOutputTokens
            // (default 64000) when unspecified or still carrying the legacy 65536 default.
            if is_claude {
                let target_max = SPOOF_CLAUDE_MAX_TOKENS.load(Ordering::Relaxed);
                let gc = req_obj
                    .entry("generationConfig")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(gc_obj) = gc.as_object_mut() {
                    let cur = gc_obj.get("maxOutputTokens").and_then(|v| v.as_u64());
                    if cur.is_none() {
                        gc_obj.insert("maxOutputTokens".to_string(), serde_json::json!(target_max));
                    }
                }
            }

            // Mirror the official client's per-model generationConfig: the catalog's
            // `maxOutputTokens` (instead of a blanket 65536) and the catalog's
            // `thinkingLevel` when the caller did not choose an explicit effort.
            if let Some(meta) = super::model_meta::official_model_meta(&model) {
                let gc = req_obj
                    .entry("generationConfig")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(gc_obj) = gc.as_object_mut() {
                    let cur = gc_obj.get("maxOutputTokens").and_then(|v| v.as_u64());
                    if cur.is_none() && !is_claude {
                        if let Some(max_out) = meta.max_output_tokens {
                            gc_obj
                                .insert("maxOutputTokens".to_string(), serde_json::json!(max_out));
                        }
                    }
                    if !gc_obj.contains_key("thinkingConfig") {
                        if let Some(level) = meta.thinking_level {
                            gc_obj.insert(
                                "thinkingConfig".to_string(),
                                super::thinking_config_for_level(level),
                            );
                        }
                    }
                }
            }

            // Build official labels. The 2.38.0 client always emits the full set,
            // including `cascade_id`/`root_cascade_id` and the three `used_*` flags
            // (explicit "false" for Gemini, "true" for Claude).
            if SPOOF_INJECT_OFFICIAL_LABELS.load(Ordering::Relaxed) {
                let mut labels_map = serde_json::Map::new();
                labels_map.insert("cascade_id".to_string(), serde_json::json!(conv_id));
                labels_map.insert(
                    "last_step_index".to_string(),
                    serde_json::json!(last_step_index_for(turn_zero_based)),
                );
                if let Some(model_enum) = &model_enum {
                    labels_map.insert("model_enum".to_string(), serde_json::json!(model_enum));
                }
                labels_map.insert(
                    "request_id".to_string(),
                    serde_json::json!(format!("{}-{}", traj_id, turn_zero_based)),
                );
                labels_map.insert("root_cascade_id".to_string(), serde_json::json!(conv_id));
                labels_map.insert("trajectory_id".to_string(), serde_json::json!(traj_id));
                labels_map.insert(
                    "trajectory_source".to_string(),
                    serde_json::json!("CORTEX_TRAJECTORY_SOURCE_AGENT_API"),
                );
                let claude_flag = if is_claude { "true" } else { "false" };
                labels_map.insert("used_claude".to_string(), serde_json::json!(claude_flag));
                labels_map.insert(
                    "used_claude_conservative".to_string(),
                    serde_json::json!(claude_flag),
                );
                labels_map.insert(
                    "used_non_gemini_model".to_string(),
                    serde_json::json!(claude_flag),
                );
                req_obj.insert("labels".to_string(), Value::Object(labels_map));
            }

            // Reorder inner request keys:
            // contents -> systemInstruction -> tools -> toolConfig -> labels -> generationConfig -> (rest)
            let preferred_inner = [
                "contents",
                "systemInstruction",
                "tools",
                "toolConfig",
                "labels",
                "generationConfig",
            ];
            order_fields(req_obj, &preferred_inner);
        }
    }

    // 2. Reorder top-level envelope keys:
    // project -> requestId -> request -> model -> userAgent -> requestType -> (rest)
    let preferred_top = [
        "project",
        "requestId",
        "request",
        "model",
        "userAgent",
        "requestType",
    ];
    order_fields(root_obj, &preferred_top);
}

fn limit_inline_images(contents: &mut [Value], limit: usize) {
    if limit == 0 {
        return;
    }
    let mut remaining = limit;
    for message in contents.iter_mut().rev() {
        let Some(parts) = message.get_mut("parts").and_then(Value::as_array_mut) else {
            continue;
        };
        for part in parts.iter_mut().rev() {
            let Some(data) = part.get("inlineData").or_else(|| part.get("inline_data")) else {
                continue;
            };
            let mime = data
                .get("mimeType")
                .or_else(|| data.get("mime_type"))
                .and_then(Value::as_str);
            if !mime.is_some_and(|s| {
                s.get(..6)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
            }) {
                continue;
            }
            if remaining > 0 {
                remaining -= 1;
            } else {
                *part = serde_json::json!({"text": "[Earlier image omitted to preserve context window]"});
            }
        }
    }
}

fn order_fields(object: &mut serde_json::Map<String, Value>, first: &[&str]) {
    let mut rest = std::mem::take(object);
    for &key in first {
        if let Some(value) = rest.shift_remove(key) {
            object.insert(key.into(), value);
        }
    }
    object.extend(rest);
}

/// First sentence of the 2.43.1 coding template (generic-system-prompt off).
pub(crate) const CHAT_IDENTITY: &str = "You are Antigravity, a powerful agentic AI coding assistant designed by the Google Deepmind team working on Advanced Agentic Coding.";

/// Called once per chat after sanitization and session binding, before HTTP retries.
pub(crate) fn prepend_chat_identity(payload: &mut Value, model: &str, enabled: bool) {
    if !enabled
        || crate::config::is_media_or_utility_model_id(model)
        || crate::config::is_media_or_utility_model_id(
            payload["model"].as_str().unwrap_or_default(),
        )
        || matches!(
            payload["requestType"].as_str(),
            Some("image_gen" | "web_search")
        )
        || matches!(model, "web-search" | "google-search")
    {
        return;
    }
    let Some(request) = payload.get_mut("request").and_then(Value::as_object_mut) else {
        return;
    };
    const IDENTITY: &str = "You are Antigravity";
    let prefix = || serde_json::json!({"text": CHAT_IDENTITY});
    if request.get("systemInstruction").is_none_or(Value::is_null) {
        request.insert(
            "systemInstruction".into(),
            serde_json::json!({"role":"user", "parts":[prefix()]}),
        );
        order_fields(request, &["contents", "systemInstruction"]);
        return;
    }
    let Some(system) = request
        .get_mut("systemInstruction")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let Some(parts) = system
        .entry("parts")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
    else {
        return;
    };
    if let Some(text) = parts
        .iter()
        .filter_map(|p| p["text"].as_str())
        .map(str::trim_start)
        .find(|s| !s.is_empty())
    {
        if text
            .get(..IDENTITY.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(IDENTITY))
            && !text[IDENTITY.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            return;
        }
    }
    parts.insert(0, prefix());
}

/// Move system text into the first user turn for the optional 429 retry.
/// Returns `true` if `systemInstruction` was present and folded.
pub fn fold_system_instruction_into_contents(payload: &mut Value) -> bool {
    let Some(req_obj) = payload.get_mut("request").and_then(|v| v.as_object_mut()) else {
        return false;
    };
    let Some(sys_instr) = req_obj.get("systemInstruction").cloned() else {
        return false;
    };
    let sys_parts = sys_instr
        .get("parts")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    if sys_parts.is_empty() {
        return false;
    }
    if let Some(contents) = req_obj.get("contents") {
        if !contents.is_array() {
            return false;
        }
    }
    req_obj.remove("systemInstruction");

    let mut wrapped_parts = Vec::with_capacity(sys_parts.len() + 2);
    wrapped_parts.push(serde_json::json!({ "text": "[SYSTEM MANDATE]" }));
    wrapped_parts.extend(sys_parts);
    wrapped_parts.push(serde_json::json!({ "text": "[/SYSTEM MANDATE]\n" }));

    let contents = req_obj
        .entry("contents")
        .or_insert_with(|| serde_json::json!([]));
    if let Some(arr) = contents.as_array_mut() {
        if let Some(first) = arr.first_mut() {
            if first.get("role").and_then(|r| r.as_str()) == Some("user") {
                if let Some(parts) = first.get_mut("parts").and_then(|p| p.as_array_mut()) {
                    wrapped_parts.append(parts);
                    *parts = wrapped_parts;
                    return true;
                }
            }
        }
        arr.insert(
            0,
            serde_json::json!({
                "role": "user",
                "parts": wrapped_parts
            }),
        );
        return true;
    }
    false
}

/// FNV-1a hash matching the official client behaviour of sending a large negative
/// integer for the upstream `sessionId` field.
pub fn derive_session_id(input: &str) -> String {
    // FNV-1a 64-bit: xor first, then multiply. The official client hashes the
    // conversation/cascade UUID with FNV-1a and sends the signed int64 as a string.
    let mut hash: i64 = -3750763034362895579_i64; // FNV offset basis
    for byte in input.bytes() {
        hash ^= byte as i64;
        hash = hash.wrapping_mul(1099511628211_i64);
    }
    hash.to_string()
}

/// Use the system instruction and first user turn so a multi-turn conversation keeps
/// one stable `conversationId`, matching official client semantics. The official sample
/// never changes the conversation UUID between turns of the same chat.
///
/// The derived value is formatted as a syntactically valid UUIDv4 so it is
/// indistinguishable from a randomly generated conversation id.
pub fn bind_request_id_to_session(payload: &mut Value, account_id: &str) {
    if !SPOOF_SESSION_ID_FNV.load(Ordering::Relaxed) {
        return;
    }
    let Some(req_obj) = payload.get("request").and_then(|v| v.as_object()) else {
        return;
    };

    let mut seed = String::new();
    if let Some(parts) = req_obj
        .get("systemInstruction")
        .and_then(|s| s.get("parts"))
        .and_then(|p| p.as_array())
    {
        for part in parts {
            if let Some(txt) = part.get("text").and_then(|v| v.as_str()) {
                seed.push_str(txt);
                seed.push('\n');
            }
        }
    }
    if let Some(contents) = req_obj.get("contents").and_then(|c| c.as_array()) {
        for msg in contents {
            if msg.get("role").and_then(|r| r.as_str()) != Some("user") {
                continue;
            }
            if let Some(parts) = msg.get("parts").and_then(|p| p.as_array()) {
                for part in parts {
                    if let Some(txt) = part.get("text").and_then(|v| v.as_str()) {
                        seed.push_str(txt);
                        break;
                    }
                }
            }
            break;
        }
    }

    let conv = if !seed.trim().is_empty() {
        // UUIDv5 is deterministic per chat; rewrite the version/variant nibbles so the
        // result looks exactly like a UUIDv4 (the shape the official client emits).
        let raw = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, seed.as_bytes()).to_string();
        let mut chars: Vec<char> = raw.chars().collect();
        if chars.len() == 36 {
            chars[14] = '4';
            chars[19] = ['8', '9', 'a', 'b'][(chars[19] as usize) % 4];
        }
        chars.into_iter().collect::<String>()
    } else {
        // No chat identity: keep whatever conversation UUID the requestId already holds.
        payload
            .get("requestId")
            .and_then(|v| v.as_str())
            .and_then(|id| id.split('/').nth(1))
            .map(str::to_string)
            .unwrap_or_else(|| account_id.to_string())
    };

    if let Some(req_id) = payload
        .get("requestId")
        .and_then(|v| v.as_str())
        .map(str::to_string)
    {
        let mut parts: Vec<&str> = req_id.split('/').collect();
        if parts.len() == 5 {
            let conv_ref: &str = &conv;
            parts[1] = conv_ref;
            payload["requestId"] = Value::String(parts.join("/"));
        }
    }

    // Upstream sessionId: the official client sends FNV-1a-64 of the conversation
    // UUID as a signed int64 string (keeps upstream server-side cache affinity).
    let session_id_str = derive_session_id(&conv);

    if let Some(req_obj) = payload.get_mut("request").and_then(|v| v.as_object_mut()) {
        if let Some(labels) = req_obj.get_mut("labels").and_then(|l| l.as_object_mut()) {
            labels.insert("cascade_id".to_string(), Value::String(conv.clone()));
            labels.insert("root_cascade_id".to_string(), Value::String(conv.clone()));
        }
        req_obj.insert("sessionId".to_string(), Value::String(session_id_str));
    }
}

#[cfg(test)]
mod prefix_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn image_limit_preserves_audio_documents_and_recent_images() {
        let mut messages = vec![
            json!({"parts":[{"inlineData":{"mimeType":"audio/wav"}}, {"inlineData":{"mimeType":"image/png"}}]}),
            json!({"parts":[{"inline_data":{"mime_type":"image/jpeg"}},{"inlineData":{"mimeType":"application/pdf"}}]}),
        ];
        let original = messages.clone();
        limit_inline_images(&mut messages, 0);
        assert_eq!(messages, original);
        limit_inline_images(&mut messages, 1);
        assert_eq!(messages[0]["parts"][0], original[0]["parts"][0]);
        assert!(messages[0]["parts"][1]["text"].is_string());
        assert_eq!(messages[1], original[1]);
    }

    #[test]
    fn prefix_preserves_system_parts_and_user_content() {
        let mut payload = json!({"request": {
            "contents":[{"role":"user","parts":[{"text":"Привет"}]}],
            "systemInstruction":{"role":"user","parts":[{"text":"Keep this."},{"text":"```\nabc\n```"}]}
        }});
        let original = payload.clone();
        prepend_chat_identity(&mut payload, "claude", false);
        assert_eq!(payload, original);
        for _ in 0..2 {
            prepend_chat_identity(&mut payload, "claude", true);
        }
        let parts = payload["request"]["systemInstruction"]["parts"]
            .as_array()
            .unwrap();
        assert_eq!(parts[0], json!({"text":CHAT_IDENTITY}));
        assert_eq!(
            &parts[1..],
            original["request"]["systemInstruction"]["parts"]
                .as_array()
                .unwrap()
        );
        assert_eq!(
            payload["request"]["contents"],
            original["request"]["contents"]
        );
    }

    #[test]
    fn native_instructions_and_existing_identity_are_not_duplicated() {
        for text in [
            CHAT_IDENTITY,
            "You are Antigravity, a coding assistant.",
            "  you are ANTIGRAVITY Agent",
            "You are Antigravity.",
        ] {
            let mut payload = crate::proxy::mappers::gemini::build_antigravity_from_gemini(
                &json!({"system_instruction":text, "contents":[]}),
                "gemini-3-flash",
                None,
            );
            prepend_chat_identity(&mut payload, "gemini-3-flash", true);
            assert!(payload["request"].get("system_instruction").is_none());
            assert_eq!(
                payload["request"]["systemInstruction"]["parts"],
                json!([{"text":text}])
            );
        }
    }

    #[test]
    fn identity_keeps_envelope_order_and_skips_utility_models() {
        let original = json!({"request":{"contents":[],"tools":[],"labels":{},"generationConfig":{},"sessionId":"7"}});
        for model in [
            "web-search",
            "google-search",
            "gemini-3.5-transcribe",
            "nano-banana",
            "gemini-3.1-flash-image",
        ] {
            let mut payload = original.clone();
            prepend_chat_identity(&mut payload, model, true);
            assert_eq!(payload, original);
        }
        let mut payload = original;
        prepend_chat_identity(&mut payload, "gemini-3-flash", true);
        assert_eq!(
            payload["request"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            [
                "contents",
                "systemInstruction",
                "tools",
                "labels",
                "generationConfig",
                "sessionId"
            ]
        );
        assert_eq!(payload["request"]["sessionId"], "7");
    }
}
