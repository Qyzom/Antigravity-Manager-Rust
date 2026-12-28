use serde_json::{json, Value};

/// Convert incoming Google Gemini native request into Antigravity internal payload
pub fn build_antigravity_from_gemini(
    req_json: &Value,
    target_model: &str,
    project_id: Option<&str>,
) -> Value {
    let mut req_obj = req_json.clone();
    // Both protobuf field spellings are accepted by Gemini clients. Emit one key.
    if let Some(fields) = req_obj.as_object_mut() {
        if let Some(system) = fields.shift_remove("system_instruction") {
            fields.entry("systemInstruction").or_insert(system);
        }
        if let Some(system) = fields.get_mut("systemInstruction") {
            if let Some(text) = system.as_str() {
                *system = json!({"role":"user", "parts":[{"text":text}]});
            }
        }
    }

    // Ensure contents exists as array
    if req_obj.get("contents").is_none() {
        req_obj["contents"] = json!([]);
    }

    let upstream_model =
        crate::proxy::antigravity::normalize_antigravity_upstream_model(target_model);
    let pid = project_id
        .filter(|p| !p.trim().is_empty())
        .unwrap_or("aicode-consumers");
    let turn = req_obj
        .get("contents")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
                .count() as u32
        })
        .unwrap_or(1)
        .max(1);
    let search = matches!(target_model, "web-search" | "google-search");
    let prefix = if search { "search" } else { "agent" };
    let (request_id, _) =
        crate::proxy::antigravity::build_official_request_id(prefix, None, None, turn);

    let mut payload = json!({
        "project": pid,
        "requestId": request_id,
        "request": req_obj,
        "model": upstream_model,
        "userAgent": "antigravity",
    });
    if search {
        payload["requestType"] = json!("web_search");
    } else if crate::proxy::antigravity::is_image_generation_model(target_model) {
        payload["requestType"] = json!("image_gen");
    } else if let Some(rt) = crate::proxy::antigravity::configured_request_type_mode() {
        payload["requestType"] = json!(rt);
    }
    crate::proxy::antigravity::align_official_envelope(&mut payload);
    payload
}

/// Convert Gemini models list from AMR internal models while honoring the same
/// experimental/media and availability visibility rules as `/v1/models`.
pub fn build_gemini_models_list(config: &crate::config::AppConfig) -> Value {
    let list: Vec<Value> = config
        .models
        .iter()
        .filter(|m| m.is_enabled && config.is_model_visible_in_catalog(m))
        .map(|m| {
            let model_name = format!("models/{}", m.id);
            json!({
                "name": model_name,
                "version": "001",
                "displayName": m.display_name,
                "description": format!("{} hosted via AMR Antigravity Engine", m.display_name),
                "inputTokenLimit": m.max_tokens,
                "outputTokenLimit": m.max_output_tokens,
                "supportedGenerationMethods": ["generateContent", "streamGenerateContent", "countTokens"],
                "temperature": 0.7,
                "topP": 0.95,
                "topK": 40
            })
        })
        .collect();

    json!({
        "models": list
    })
}
