use serde_json::Value;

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
    (format!("{}/{}/{}/{}/{}", prefix, conv, ts, traj, turn_num), traj)
}

fn resolve_official_model_enum(model: &str) -> &'static str {
    let lower = model.to_ascii_lowercase();
    if lower.contains("claude-sonnet-4-6") || lower.contains("claude-sonnet-4.6") {
        "MODEL_PLACEHOLDER_M35"
    } else if lower.contains("claude-opus-4-6") || lower.contains("claude-opus-4.6") {
        "MODEL_PLACEHOLDER_M26"
    } else if lower.contains("claude-sonnet-4-5") {
        "MODEL_CLAUDE_4_5_SONNET"
    } else if lower.contains("claude-opus-4-5") {
        "MODEL_PLACEHOLDER_M12"
    } else if lower.contains("gemini-3.8-flash") || lower.contains("gemini-3-flash") {
        "MODEL_PLACEHOLDER_M47"
    } else if lower.contains("gemini-3.1-pro") || lower.contains("gemini-3-pro") {
        "MODEL_PLACEHOLDER_M37"
    } else if lower.contains("gemini-2.5-flash") {
        "MODEL_PLACEHOLDER_M18"
    } else if lower.contains("gemini-2.5-pro") {
        "MODEL_PLACEHOLDER_M7"
    } else {
        "MODEL_PLACEHOLDER_M35"
    }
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

    // Extract trajectory_id and 0-based turn from `{prefix}/{conv}/{ts}/{traj}/{turn}`
    let parts: Vec<&str> = request_id_str.split('/').collect();
    let (traj_id, turn_zero_based) = if parts.len() >= 5 {
        let t = parts[3].to_string();
        let turn_1_based = parts[4].parse::<u64>().unwrap_or(1).max(1);
        (t, turn_1_based - 1)
    } else {
        (uuid::Uuid::new_v4().to_string(), 0)
    };

    let is_claude = model.to_ascii_lowercase().contains("claude");
    let model_enum = resolve_official_model_enum(&model);

    // 1. Align inner `request` object
    if let Some(req_val) = root_obj.get_mut("request") {
        if let Some(req_obj) = req_val.as_object_mut() {
            // Split multi-declaration `functionDeclarations` into single-declaration entries
            // and sanitize JSON Schema fields ($schema, const, propertyNames, etc.) across all protocols.
            if let Some(tools_arr) = req_obj.get_mut("tools").and_then(|v| v.as_array_mut()) {
                let mut split_tools: Vec<Value> = Vec::with_capacity(tools_arr.len());
                for mut tool in tools_arr.drain(..) {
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
                        if decls.len() > 1 {
                            for decl in decls.drain(..) {
                                split_tools.push(serde_json::json!({
                                    "functionDeclarations": [decl]
                                }));
                            }
                            continue;
                        }
                    }
                    split_tools.push(tool);
                }
                *tools_arr = split_tools;
            }

            // Thought signature cross-model sanitization:
            // - Claude rejects Gemini thoughtSignature sentinels -> strip them
            // - Gemini requires thoughtSignature on model functionCall turns -> inject sentinel if missing
            if let Some(contents) = req_obj.get_mut("contents").and_then(|v| v.as_array_mut()) {
                for msg in contents.iter_mut() {
                    let is_model_role = msg.get("role").and_then(|r| r.as_str()) == Some("model");
                    if let Some(parts) = msg.get_mut("parts").and_then(|p| p.as_array_mut()) {
                        for part in parts.iter_mut() {
                            if let Some(part_obj) = part.as_object_mut() {
                                if is_claude {
                                    part_obj.shift_remove("thoughtSignature");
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

            // Remove empty/null toolConfig if present
            if req_obj
                .get("toolConfig")
                .map(|v| v.is_null() || v.as_object().map(|o| o.is_empty()).unwrap_or(false))
                .unwrap_or(false)
            {
                req_obj.shift_remove("toolConfig");
            }

            // Ensure Claude generationConfig has maxOutputTokens = 64000 when unspecified or default 65536
            if is_claude {
                let gc = req_obj
                    .entry("generationConfig")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(gc_obj) = gc.as_object_mut() {
                    let cur = gc_obj.get("maxOutputTokens").and_then(|v| v.as_u64());
                    if cur.is_none() || cur == Some(65536) {
                        gc_obj.insert("maxOutputTokens".to_string(), serde_json::json!(64000));
                    }
                }
            }

            // Build official labels
            let mut labels_map = serde_json::Map::new();
            labels_map.insert("model_enum".to_string(), serde_json::json!(model_enum));
            if is_claude {
                labels_map.insert("used_claude".to_string(), serde_json::json!("true"));
                labels_map.insert(
                    "used_claude_conservative".to_string(),
                    serde_json::json!("true"),
                );
                labels_map.insert(
                    "used_non_gemini_model".to_string(),
                    serde_json::json!("true"),
                );
            }
            labels_map.insert("trajectory_id".to_string(), serde_json::json!(traj_id));
            labels_map.insert(
                "request_id".to_string(),
                serde_json::json!(format!("{}-{}", traj_id, turn_zero_based)),
            );
            req_obj.insert("labels".to_string(), Value::Object(labels_map));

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
            let mut ordered_inner = serde_json::Map::new();
            for k in preferred_inner {
                if let Some(v) = req_obj.shift_remove(k) {
                    ordered_inner.insert(k.to_string(), v);
                }
            }
            let remaining_keys: Vec<String> = req_obj.keys().cloned().collect();
            for k in remaining_keys {
                if let Some(v) = req_obj.shift_remove(&k) {
                    ordered_inner.insert(k, v);
                }
            }
            *req_obj = ordered_inner;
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
    let mut ordered_top = serde_json::Map::new();
    for k in preferred_top {
        if let Some(v) = root_obj.shift_remove(k) {
            ordered_top.insert(k.to_string(), v);
        }
    }
    let remaining_top: Vec<String> = root_obj.keys().cloned().collect();
    for k in remaining_top {
        if let Some(v) = root_obj.shift_remove(&k) {
            ordered_top.insert(k, v);
        }
    }
    *root_obj = ordered_top;
}


/// to bypass upstream WAF 429 rejections on third-party agent system prompts.
/// Returns `true` if `systemInstruction` was present and folded.
pub fn fold_system_instruction_into_contents(payload: &mut Value) -> bool {
    let Some(req_obj) = payload.get_mut("request").and_then(|v| v.as_object_mut()) else {
        return false;
    };
    let Some(sys_instr) = req_obj.remove("systemInstruction") else {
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

/// Binds the `conv` segment of `payload["requestId"]` deterministically to the account's
/// `machine_id` (first 8 hex chars) so upstream telemetry sees a consistent device-to-account
/// correlation without exposing synthetic HTTP headers.
pub fn bind_request_id_to_device(payload: &mut Value, machine_id: &str) {
    let hex_prefix: String = machine_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(8)
        .collect();
    if hex_prefix.len() < 8 {
        return;
    }
    if let Some(req_id) = payload.get("requestId").and_then(|v| v.as_str()).map(str::to_string) {
        let mut parts: Vec<&str> = req_id.split('/').collect();
        if parts.len() == 5 && parts[1].len() >= 8 {
            let bound_conv = format!("{}{}", hex_prefix.to_ascii_lowercase(), &parts[1][8..]);
            parts[1] = &bound_conv;
            payload["requestId"] = Value::String(parts.join("/"));
        }
    }
}
