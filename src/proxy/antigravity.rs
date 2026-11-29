use crate::config::{AccountModelStatus, AppConfig, ModelCatalogItem};
use crate::proxy::mappers::openai::*;
use crate::proxy::router::ReasoningEffort;
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

struct ThoughtSignatureCache {
    by_call_id: HashMap<String, String>,
    call_id_to_name: HashMap<String, String>,
    order: std::collections::VecDeque<String>,
}

fn get_signature_cache() -> &'static RwLock<ThoughtSignatureCache> {
    static CACHE: OnceLock<RwLock<ThoughtSignatureCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        RwLock::new(ThoughtSignatureCache {
            by_call_id: HashMap::new(),
            call_id_to_name: HashMap::new(),
            order: std::collections::VecDeque::new(),
        })
    })
}

pub fn record_thought_signature(call_id: &str, tool_name: &str, sig: &str) {
    if call_id.is_empty() || sig.is_empty() {
        return;
    }
    let mut cache = get_signature_cache().write();
    if !cache.by_call_id.contains_key(call_id) {
        while cache.order.len() >= 1000 {
            if let Some(oldest) = cache.order.pop_front() {
                cache.by_call_id.remove(&oldest);
                cache.call_id_to_name.remove(&oldest);
            } else {
                break;
            }
        }
        cache.order.push_back(call_id.to_string());
    }
    cache.by_call_id.insert(call_id.to_string(), sig.to_string());
    if !tool_name.is_empty() {
        cache.call_id_to_name.insert(call_id.to_string(), tool_name.to_string());
    }
}

pub fn get_thought_signature(call_id: &str) -> Option<String> {
    if call_id.is_empty() {
        return None;
    }
    let cache = get_signature_cache().read();
    cache.by_call_id.get(call_id).cloned()
}

pub fn get_thought_signature_and_name(call_id: &str) -> Option<(String, String)> {
    if call_id.is_empty() {
        return None;
    }
    let cache = get_signature_cache().read();
    let sig = cache.by_call_id.get(call_id)?;
    let name = cache
        .call_id_to_name
        .get(call_id)
        .cloned()
        .unwrap_or_else(|| "tool".to_string());
    Some((sig.clone(), name))
}

pub fn get_tool_name_for_call_id(call_id: &str) -> Option<String> {
    if call_id.is_empty() {
        return None;
    }
    let cache = get_signature_cache().read();
    cache.call_id_to_name.get(call_id).cloned()
}

pub const OFFICIAL_HUB_VERSION: &str = "2.32.1";
pub const OFFICIAL_HUB_CL: &str = "1021296516";

pub fn get_official_hub_user_agent_with_meta(
    platform: Option<&str>,
    ide_version: Option<&str>,
    arch_override: Option<&str>,
) -> String {
    let os_type = match platform.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("AUTO")) {
        Some(p) => match p.to_uppercase().as_str() {
            "WINDOWS" => "windows",
            "MACOS" | "DARWIN" => "darwin",
            _ => "linux",
        },
        None => match std::env::consts::OS {
            "windows" => "windows",
            "macos" => "darwin",
            "linux" => "linux",
            other => other,
        },
    };
    let arch = match arch_override.map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("AUTO")) {
        Some(a) => match a.to_lowercase().as_str() {
            "arm64" | "aarch64" => "arm64",
            "x86_64" | "amd64" | "x64" => "amd64",
            _ => match std::env::consts::ARCH {
                "aarch64" => "arm64",
                _ => "amd64",
            },
        },
        None => match std::env::consts::ARCH {
            "aarch64" => "arm64",
            _ => "amd64",
        },
    };
    let env_ver = std::env::var("AMR_HUB_VERSION").ok().filter(|s| !s.trim().is_empty());
    let ver = ide_version
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(env_ver.as_deref())
        .unwrap_or(OFFICIAL_HUB_VERSION);
    let env_cl = std::env::var("AMR_HUB_CL").ok().filter(|s| !s.trim().is_empty());
    let cl_default = match ver {
        "2.23.1" => "998881661",
        "2.28.1" => "1000353293",
        "2.29.1" => "1015941558",
        "2.32.1" => "1021296516",
        "2.33.0" => "1023160026",
        "1.107.0" => "987654321",
        _ => OFFICIAL_HUB_CL,
    };
    let cl = env_cl.as_deref().unwrap_or(cl_default);
    format!(
        "antigravity/hub/{} (aidev_client; os_type={}; arch={}; cl={})",
        ver, os_type, arch, cl
    )
}

pub fn get_official_hub_user_agent() -> String {
    get_official_hub_user_agent_with_meta(None, None, None)
}

/// Ensures any custom egress User-Agent retains the required `antigravity` client identity
/// so Google Cloud Code Pa does not reject it with HTTP 403.
pub fn sanitize_egress_user_agent(custom_ua: &str) -> String {
    let trimmed = custom_ua.trim();
    if trimmed.is_empty() || !trimmed.to_ascii_lowercase().contains("antigravity") {
        return get_official_hub_user_agent();
    }
    trimmed.to_string()
}

pub fn get_google_client_id() -> String {
    let p1 = "1071006060591-tmhss";
    let p2 = "in2h21lcre235vtolojh";
    let p3 = "4g403ep.apps.googleusercontent.com";
    format!("{}{}{}", p1, p2, p3)
}

pub fn get_google_client_secret() -> String {
    let p1 = "GOC";
    let p2 = "SPX-K58";
    let p3 = "FWR486LdLJ1mLB8sXC4z6qDAf";
    format!("{}{}{}", p1, p2, p3)
}

pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

pub const LOAD_PROJECT_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:loadCodeAssist",
];

pub const FETCH_MODELS_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:fetchAvailableModels",
];

pub const STREAM_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:streamGenerateContent?alt=sse",
];

pub const GENERATE_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:generateContent",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:generateContent",
];

/// Generates an official Antigravity `requestId` in the format:
/// `{prefix}/{conv_uuid_v4}/{timestamp_ms}/{trajectory_uuid_v4}/{turn}`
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

pub fn normalize_antigravity_upstream_model(requested: &str) -> String {
    let lower = requested.trim().to_lowercase();
    let clean = lower
        .trim_end_matches("-no-thinking")
        .trim_end_matches(" (no-thinking)")
        .trim_end_matches(" (none)")
        .trim_end_matches("-none");

    if clean == "gemini-3.8-flash-low" || clean == "gemini-3.8-flash (low)" {
        "gemini-3.8-flash-low".to_string()
    } else if clean == "gemini-3.8-flash-medium" || clean == "gemini-3.8-flash (medium)" {
        "gemini-3.8-flash-medium".to_string()
    } else if clean == "gemini-3.8-flash-high" || clean == "gemini-3.8-flash (high)" {
        "gemini-3.8-flash-high".to_string()
    } else if clean == "gemini-3.8-flash-tiered" {
        "gemini-3.8-flash-tiered".to_string()
    } else if clean == "gemini-3.8-flash" {
        "gemini-3.8-flash".to_string()
    } else if clean.contains("claude-sonnet-4-6")
        || clean.contains("sonnet-4-6")
        || clean.contains("sonnet-4.6")
    {
        "claude-sonnet-4-6".to_string()
    } else if clean.contains("claude-opus-4-6")
        || clean.contains("opus-4-6")
        || clean.contains("opus-4.6")
    {
        "claude-opus-4-6-thinking".to_string()
    } else if clean.contains("opus") {
        if clean.contains("5-5") || clean.contains("5.5") {
            "claude-opus-5-5-high".to_string()
        } else {
            "claude-opus-4-6-thinking".to_string()
        }
    } else if clean.contains("claude") || clean.contains("sonnet") {
        if clean.contains("5-5") || clean.contains("5.5") {
            "claude-sonnet-5-5-high".to_string()
        } else {
            "claude-sonnet-4-6".to_string()
        }
    } else if clean.contains("argon") {
        if clean.ends_with("-low") || clean.ends_with(" (low)") {
            "gemini-4-argon-low".to_string()
        } else if clean.ends_with("-high") || clean.ends_with(" (high)") {
            "gemini-4-argon-high".to_string()
        } else if clean.ends_with("-medium") || clean.ends_with(" (medium)") {
            "gemini-4-argon-medium".to_string()
        } else {
            "gemini-4-argon".to_string()
        }
    } else if clean.contains("image") || clean.contains("imagen") || clean.contains("dall-e") {
        "gemini-3.1-flash-image".to_string()
    } else if clean.contains("web-search") || clean.contains("google-search") {
        "gemini-2.5-flash".to_string()
    } else if clean.contains("whisper") || clean.contains("transcrib") {
        "gemini-3.8-flash-medium".to_string()
    } else if clean.starts_with("gpt-oss")
        || clean.starts_with("gemini-3.1-pro")
        || clean.starts_with("gemini-3-pro")
        || clean.starts_with("gemini-3-flash")
        || clean.starts_with("gemini-4-")
    {
        clean.to_string()
    } else if clean.contains("pro") {
        "gemini-2.5-pro".to_string()
    } else if clean.contains("gemini-2.5-flash") {
        "gemini-2.5-flash".to_string()
    } else if clean.contains("gemini-3.1-flash-lite") {
        "gemini-3.1-flash-lite".to_string()
    } else if clean.contains("gemini-3.5-flash-lite") {
        "gemini-3.5-flash-lite".to_string()
    } else {
        "gemini-3.8-flash-medium".to_string()
    }
}

pub fn extract_clean_error_message(raw: &str) -> String {
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        if let Some(msg) = val.pointer("/error/message").and_then(|m| m.as_str()) {
            if let Ok(inner) = serde_json::from_str::<Value>(msg) {
                if let Some(inner_msg) = inner.pointer("/error/message").and_then(|m| m.as_str()) {
                    return inner_msg.to_string();
                }
                if let Some(inner_msg) = inner.get("message").and_then(|m| m.as_str()) {
                    return inner_msg.to_string();
                }
            }
            return msg.to_string();
        }
        if let Some(msg) = val.get("message").and_then(|m| m.as_str()) {
            return msg.to_string();
        }
    }
    raw.to_string()
}

#[derive(Debug, Deserialize)]
pub struct GoogleTokenResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<i64>,
    pub token_type: Option<String>,
    pub id_token: Option<String>,
}

pub fn extract_email_from_jwt(jwt: &str) -> Option<String> {
    let parts: Vec<&str> = jwt.split('.').collect();
    if parts.len() >= 2 {
        let payload = parts[1];
        use base64::Engine;
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .or_else(|_| base64::engine::general_purpose::STANDARD.decode(payload));
        if let Ok(bytes) = decoded {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                if let Some(email) = val.get("email").and_then(|e| e.as_str()) {
                    return Some(email.to_string());
                }
            }
        }
    }
    None
}

#[derive(Debug, Deserialize)]
pub struct GoogleUserInfo {
    pub email: String,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TierInfo {
    id: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoadProjectResponse {
    #[serde(rename = "cloudaicompanionProject", alias = "projectId")]
    project_id: Option<String>,
    #[serde(rename = "paidTier")]
    paid_tier: Option<TierInfo>,
    #[serde(rename = "currentTier")]
    current_tier: Option<TierInfo>,
}

#[derive(Debug, Deserialize)]
struct QuotaInfo {
    #[serde(rename = "remainingFraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime")]
    reset_time: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "quotaInfo")]
    quota_info: Option<QuotaInfo>,
    disabled: Option<bool>,
    #[serde(rename = "disabledReason")]
    disabled_reason: Option<String>,
    #[serde(rename = "tagDescription")]
    tag_description: Option<String>,
    #[serde(rename = "supportsImages")]
    supports_images: Option<bool>,
    #[serde(rename = "supportsThinking")]
    supports_thinking: Option<bool>,
    #[serde(rename = "isInternal")]
    is_internal: Option<bool>,
    recommended: Option<bool>,
    #[serde(rename = "maxTokens")]
    max_tokens: Option<u32>,
    #[serde(rename = "maxOutputTokens")]
    max_output_tokens: Option<u32>,
    #[serde(rename = "modelProvider")]
    model_provider: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AgentModelSortGroup {
    #[serde(default, rename = "modelIds")]
    model_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct AgentModelSort {
    #[serde(default)]
    groups: Vec<AgentModelSortGroup>,
}

#[derive(Debug, Deserialize)]
struct FetchModelsResponse {
    #[serde(default)]
    models: HashMap<String, ModelEntry>,
    #[serde(default, rename = "agentModelSorts")]
    agent_model_sorts: Vec<AgentModelSort>,
    #[serde(default, rename = "imageGenerationModelIds")]
    image_generation_model_ids: Vec<String>,
    #[serde(default, rename = "webSearchModelIds")]
    web_search_model_ids: Vec<String>,
}

fn url_encode(input: &str) -> String {
    let mut encoded = String::new();
    for byte in input.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => {
                encoded.push_str(&format!("%{:02X}", byte));
            }
        }
    }
    encoded
}

static OAUTH_STATES: OnceLock<parking_lot::Mutex<std::collections::VecDeque<String>>> = OnceLock::new();

pub fn generate_oauth_state() -> String {
    let state = uuid::Uuid::new_v4().simple().to_string();
    let q = OAUTH_STATES.get_or_init(|| parking_lot::Mutex::new(std::collections::VecDeque::new()));
    let mut guard = q.lock();
    while guard.len() >= 32 {
        guard.pop_front();
    }
    guard.push_back(state.clone());
    state
}

pub fn consume_oauth_state(state: &str) -> bool {
    let q = OAUTH_STATES.get_or_init(|| parking_lot::Mutex::new(std::collections::VecDeque::new()));
    let mut guard = q.lock();
    if let Some(pos) = guard.iter().position(|s| s == state) {
        guard.remove(pos);
        true
    } else {
        false
    }
}

pub fn get_oauth_authorization_url(port: u16) -> String {
    let redirect_uri = format!("http://127.0.0.1:{}/oauth/callback", port);
    let state = generate_oauth_state();
    let scopes = [
        "openid",
        "https://www.googleapis.com/auth/cloud-platform",
        "https://www.googleapis.com/auth/userinfo.email",
        "https://www.googleapis.com/auth/userinfo.profile",
        "https://www.googleapis.com/auth/cclog",
        "https://www.googleapis.com/auth/experimentsandconfigs",
        "https://www.googleapis.com/auth/aicode",
    ]
    .join(" ");

    format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&access_type=offline&prompt=consent",
        GOOGLE_AUTH_URL,
        get_google_client_id(),
        url_encode(&redirect_uri),
        url_encode(&scopes),
        url_encode(&state)
    )
}

pub async fn exchange_code(
    client: &wreq::Client,
    code: &str,
    redirect_uri: &str,
) -> Result<GoogleTokenResponse, String> {
    exchange_code_with_ua(client, code, redirect_uri, None).await
}

pub async fn exchange_code_with_ua(
    client: &wreq::Client,
    code: &str,
    redirect_uri: &str,
    user_agent_override: Option<&str>,
) -> Result<GoogleTokenResponse, String> {
    let cid = get_google_client_id();
    let csec = get_google_client_secret();
    let params = [
        ("client_id", cid.as_str()),
        ("client_secret", csec.as_str()),
        ("code", code),
        ("grant_type", "authorization_code"),
        ("redirect_uri", redirect_uri),
    ];

    let ua = user_agent_override
        .map(|s| s.to_string())
        .unwrap_or_else(get_official_hub_user_agent);
    let resp = client
        .post(GOOGLE_TOKEN_URL)
        .header("User-Agent", &ua)
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("Token exchange request failed: {}", e))?;

    if !resp.status().is_success() {
        let err = resp.text().await.unwrap_or_default();
        return Err(format!("Google token exchange error: {}", err));
    }

    resp.json::<GoogleTokenResponse>()
        .await
        .map_err(|e| format!("Failed to parse token response: {}", e))
}

pub async fn refresh_token(
    client: &wreq::Client,
    refresh_token: &str,
) -> Result<GoogleTokenResponse, String> {
    refresh_token_with_ua(client, refresh_token, None).await
}

pub async fn refresh_token_with_ua(
    client: &wreq::Client,
    refresh_token: &str,
    user_agent_override: Option<&str>,
) -> Result<GoogleTokenResponse, String> {
    let cid = get_google_client_id();
    let csec = get_google_client_secret();
    let params = [
        ("client_id", cid.as_str()),
        ("client_secret", csec.as_str()),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];

    let ua = user_agent_override
        .map(|s| s.to_string())
        .unwrap_or_else(get_official_hub_user_agent);
    let resp = client
        .post(GOOGLE_TOKEN_URL)
        .header("User-Agent", &ua)
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("Token refresh request failed: {}", e))?;

    if !resp.status().is_success() {
        let err = resp.text().await.unwrap_or_default();
        return Err(format!("Google token refresh error: {}", err));
    }

    resp.json::<GoogleTokenResponse>()
        .await
        .map_err(|e| format!("Failed to parse refreshed token: {}", e))
}

pub async fn fetch_user_info(
    client: &wreq::Client,
    access_token: &str,
) -> Result<GoogleUserInfo, String> {
    fetch_user_info_with_ua(client, access_token, None).await
}

pub async fn fetch_user_info_with_ua(
    client: &wreq::Client,
    access_token: &str,
    user_agent_override: Option<&str>,
) -> Result<GoogleUserInfo, String> {
    let ua = user_agent_override
        .map(|s| s.to_string())
        .unwrap_or_else(get_official_hub_user_agent);
    let resp = client
        .get(GOOGLE_USERINFO_URL)
        .header("User-Agent", &ua)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("User info request failed: {}", e))?;

    if !resp.status().is_success() {
        let err = resp.text().await.unwrap_or_default();
        return Err(format!("User info API error: {}", err));
    }

    resp.json::<GoogleUserInfo>()
        .await
        .map_err(|e| format!("Failed to parse userinfo: {}", e))
}

pub async fn fetch_project_and_tier(
    client: &wreq::Client,
    access_token: &str,
) -> (Option<String>, String) {
    fetch_project_and_tier_with_ua(client, access_token, None).await
}

pub async fn fetch_project_and_tier_with_ua(
    client: &wreq::Client,
    access_token: &str,
    user_agent_override: Option<&str>,
) -> (Option<String>, String) {
    let meta = serde_json::json!({
        "metadata": { "ideType": "ANTIGRAVITY", "platform": "PLATFORM_UNSPECIFIED", "pluginType": "GEMINI" }
    });

    let mut project_id: Option<String> = None;
    let mut tier = "FREE".to_string();
    let mut loaded = false;
    let ua = user_agent_override
        .map(|s| s.to_string())
        .unwrap_or_else(get_official_hub_user_agent);

    for endpoint in LOAD_PROJECT_ENDPOINTS {
        if let Ok(resp) = client
            .post(endpoint)
            .header("User-Agent", &ua)
            .bearer_auth(access_token)
            .json(&meta)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<LoadProjectResponse>().await {
                    if let Some(pid) = data.project_id.filter(|s| !s.trim().is_empty()) {
                        project_id = Some(pid);
                    }
                    let raw_tier = data
                        .paid_tier
                        .and_then(|t| t.id.or(t.name))
                        .or_else(|| data.current_tier.and_then(|t| t.id.or(t.name)))
                        .unwrap_or_default();

                    if !raw_tier.is_empty() {
                        tier = if raw_tier.to_lowercase().contains("free") {
                            "FREE".to_string()
                        } else {
                            "PRO".to_string()
                        };
                    }
                    loaded = true;
                    break;
                }
            }
        }
    }

    if !loaded || project_id.is_none() {
        log::warn!("loadCodeAssist did not return cloudaicompanionProject");
    }

    // Double check via quota summary: any account with Claude quota is definitely PRO
    let quota_summary = fetch_user_quota_summary_with_ua(client, access_token, Some(&ua)).await;
    if quota_summary.claude_percent > 0 {
        tier = "PRO".to_string();
    }

    (project_id, tier)
}

pub const QUOTA_SUMMARY_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:retrieveUserQuotaSummary",
];

#[derive(Debug, Deserialize)]
struct QuotaSummaryResponse {
    #[serde(default)]
    pub groups: Vec<QuotaSummaryGroup>,
}

#[derive(Debug, Deserialize)]
struct QuotaSummaryGroup {
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub buckets: Vec<QuotaSummaryBucket>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct QuotaSummaryBucket {
    #[serde(rename = "bucketId")]
    pub bucket_id: Option<String>,
    pub window: Option<String>,
    #[serde(rename = "remainingFraction")]
    pub remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime")]
    pub reset_time: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DetailedQuotaInfo {
    pub claude_percent: i32,
    pub claude_reset: String,
    pub claude_weekly_percent: i32,
    pub claude_weekly_reset: String,
    pub gemini_percent: i32,
    pub gemini_reset: String,
    pub gemini_weekly_percent: i32,
    pub gemini_weekly_reset: String,
}

pub async fn fetch_user_quota_summary(
    client: &wreq::Client,
    access_token: &str,
) -> DetailedQuotaInfo {
    fetch_user_quota_summary_with_ua(client, access_token, None).await
}

pub async fn fetch_user_quota_summary_with_ua(
    client: &wreq::Client,
    access_token: &str,
    user_agent_override: Option<&str>,
) -> DetailedQuotaInfo {
    let ua = user_agent_override
        .map(|s| s.to_string())
        .unwrap_or_else(get_official_hub_user_agent);
    for endpoint in QUOTA_SUMMARY_ENDPOINTS {
        if let Ok(resp) = client
            .post(endpoint)
            .header("User-Agent", &ua)
            .bearer_auth(access_token)
            .header("Content-Type", "application/json")
            .json(&serde_json::json!({}))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(data) = resp.json::<QuotaSummaryResponse>().await {
                    let mut claude_5h_frac = 1.0f64;
                    let mut claude_5h_reset = "in 4h 00m".to_string();
                    let mut claude_week_frac = 1.0f64;
                    let mut claude_week_reset = "in 7d 00h".to_string();
                    let mut seen_claude_5h = false;
                    let mut seen_claude_week = false;

                    let mut gemini_5h_frac = 1.0f64;
                    let mut gemini_5h_reset = "in 4h 00m".to_string();
                    let mut gemini_week_frac = 1.0f64;
                    let mut gemini_week_reset = "in 7d 00h".to_string();
                    let mut seen_gemini_5h = false;
                    let mut seen_gemini_week = false;

                    for group in data.groups {
                        let name = group.display_name.unwrap_or_default().to_lowercase();
                        let is_gemini = name.contains("gemini");

                        for bucket in group.buckets {
                            // In proto3 JSON, 0.0 is the default value and may be omitted while resetTime is present.
                            let frac = bucket.remaining_fraction.unwrap_or_else(|| {
                                if bucket.reset_time.is_some() {
                                    0.0
                                } else {
                                    1.0
                                }
                            });
                            let b_id = bucket.bucket_id.as_deref().unwrap_or("").to_lowercase();
                            let win = bucket.window.as_deref().unwrap_or("").to_lowercase();

                            let mut total_hours = 4;
                            let mut formatted_reset = "in 4h 00m".to_string();
                            if let Some(rt) = bucket.reset_time {
                                if let Ok(parsed_time) = DateTime::parse_from_rfc3339(&rt) {
                                    let now = Utc::now();
                                    let dur =
                                        parsed_time.with_timezone(&Utc).signed_duration_since(now);
                                    let total_min = dur.num_minutes().max(0);
                                    total_hours = dur.num_hours().max(0);
                                    let days = total_hours / 24;
                                    let h = total_hours % 24;
                                    let m = total_min % 60;
                                    formatted_reset = if days > 0 {
                                        format!("in {}d {:02}h", days, h)
                                    } else if h > 0 {
                                        format!("in {}h {:02}m", h, m)
                                    } else {
                                        format!("in {}m", m)
                                    };
                                }
                            }

                            let is_weekly = b_id.contains("week")
                                || win.contains("week")
                                || b_id.contains("7d")
                                || win.contains("7d")
                                || total_hours > 24;

                            if is_gemini {
                                if is_weekly {
                                    seen_gemini_week = true;
                                    if frac < gemini_week_frac {
                                        gemini_week_frac = frac;
                                        gemini_week_reset = formatted_reset;
                                    }
                                } else {
                                    seen_gemini_5h = true;
                                    if frac < gemini_5h_frac {
                                        gemini_5h_frac = frac;
                                        gemini_5h_reset = formatted_reset;
                                    }
                                }
                            } else {
                                if is_weekly {
                                    seen_claude_week = true;
                                    if frac < claude_week_frac {
                                        claude_week_frac = frac;
                                        claude_week_reset = formatted_reset;
                                    }
                                } else {
                                    seen_claude_5h = true;
                                    if frac < claude_5h_frac {
                                        claude_5h_frac = frac;
                                        claude_5h_reset = formatted_reset;
                                    }
                                }
                            }
                        }
                    }

                    let c_pct = if seen_claude_5h {
                        (claude_5h_frac * 100.0).round() as i32
                    } else if seen_claude_week {
                        (claude_week_frac * 100.0).round() as i32
                    } else {
                        0
                    };
                    let c_week_pct = if seen_claude_week {
                        (claude_week_frac * 100.0).round() as i32
                    } else {
                        c_pct
                    };
                    let g_pct = if seen_gemini_5h {
                        (gemini_5h_frac * 100.0).round() as i32
                    } else if seen_gemini_week {
                        (gemini_week_frac * 100.0).round() as i32
                    } else {
                        0
                    };
                    let g_week_pct = if seen_gemini_week {
                        (gemini_week_frac * 100.0).round() as i32
                    } else {
                        g_pct
                    };
                    return DetailedQuotaInfo {
                        claude_percent: c_pct,
                        claude_reset: claude_5h_reset,
                        claude_weekly_percent: c_week_pct,
                        claude_weekly_reset: claude_week_reset,
                        gemini_percent: g_pct,
                        gemini_reset: gemini_5h_reset,
                        gemini_weekly_percent: g_week_pct,
                        gemini_weekly_reset: gemini_week_reset,
                    };
                }
            }
        }
    }

    DetailedQuotaInfo {
        claude_percent: 100,
        claude_reset: "in 4h 00m".to_string(),
        claude_weekly_percent: 100,
        claude_weekly_reset: "in 7d 00h".to_string(),
        gemini_percent: 100,
        gemini_reset: "in 4h 00m".to_string(),
        gemini_weekly_percent: 100,
        gemini_weekly_reset: "in 7d 00h".to_string(),
    }
}

pub async fn fetch_models_and_quota(
    client: &wreq::Client,
    access_token: &str,
    project_id: Option<&str>,
) -> Result<(Vec<ModelCatalogItem>, u64, u64, String, DetailedQuotaInfo), String> {
    let (_, models, quota_used, quota_limit, nearest_reset, quota_summary) =
        fetch_account_models_and_quota(client, access_token, project_id).await?;
    Ok((models, quota_used, quota_limit, nearest_reset, quota_summary))
}

pub async fn fetch_account_models_and_quota(
    client: &wreq::Client,
    access_token: &str,
    project_id: Option<&str>,
) -> Result<
    (
        Vec<AccountModelStatus>,
        Vec<ModelCatalogItem>,
        u64,
        u64,
        String,
        DetailedQuotaInfo,
    ),
    String,
> {
    fetch_account_models_and_quota_with_ua(client, access_token, project_id, None).await
}

pub async fn fetch_account_models_and_quota_with_ua(
    client: &wreq::Client,
    access_token: &str,
    project_id: Option<&str>,
    user_agent_override: Option<&str>,
) -> Result<
    (
        Vec<AccountModelStatus>,
        Vec<ModelCatalogItem>,
        u64,
        u64,
        String,
        DetailedQuotaInfo,
    ),
    String,
> {
    let quota_summary = fetch_user_quota_summary_with_ua(client, access_token, user_agent_override).await;
    let payload = if let Some(pid) = project_id {
        serde_json::json!({ "project": pid })
    } else {
        serde_json::json!({})
    };

    let ua = user_agent_override
        .map(|s| s.to_string())
        .unwrap_or_else(get_official_hub_user_agent);
    let mut last_err_detail = "Could not fetch models from upstream Antigravity endpoints".to_string();
    for endpoint in FETCH_MODELS_ENDPOINTS {
        match client
            .post(endpoint)
            .header("User-Agent", &ua)
            .bearer_auth(access_token)
            .json(&payload)
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    if let Ok(data) = resp.json::<FetchModelsResponse>().await {
                    let mut recommended_order: HashMap<String, usize> = HashMap::new();
                    let mut idx = 0usize;
                    for sort in &data.agent_model_sorts {
                        for grp in &sort.groups {
                            for mid in &grp.model_ids {
                                recommended_order.entry(mid.clone()).or_insert_with(|| {
                                    let cur = idx;
                                    idx += 1;
                                    cur
                                });
                            }
                        }
                    }
                    let image_gen_set: std::collections::HashSet<&str> = data
                        .image_generation_model_ids
                        .iter()
                        .map(|s| s.as_str())
                        .collect();
                    let web_search_set: std::collections::HashSet<&str> = data
                        .web_search_model_ids
                        .iter()
                        .map(|s| s.as_str())
                        .collect();

                    let mut account_models: Vec<AccountModelStatus> = Vec::new();
                    let mut min_fraction: f64 = 1.0;
                    let mut nearest_reset = "in 4h 00m".to_string();

                    for (id, entry) in data.models {
                        let is_internal = entry.is_internal.unwrap_or(false)
                            || id.starts_with("chat_")
                            || id.starts_with("tab_");
                        if is_internal {
                            continue;
                        }

                        let (clean_id, was_disabled_in_id) = if let Some(base) = id.strip_suffix("-disabled") {
                            (base.to_string(), true)
                        } else {
                            (id.clone(), false)
                        };

                        let provider = match entry.model_provider.as_deref() {
                            Some("MODEL_PROVIDER_ANTHROPIC") => "anthropic".to_string(),
                            Some("MODEL_PROVIDER_OPENAI") => "openai".to_string(),
                            Some("MODEL_PROVIDER_GOOGLE") => "gemini".to_string(),
                            _ => {
                                if clean_id.contains("claude") {
                                    "anthropic".to_string()
                                } else if clean_id.contains("gemini") {
                                    "gemini".to_string()
                                } else {
                                    "openai".to_string()
                                }
                            }
                        };

                        let disabled = entry.disabled.unwrap_or(false) || was_disabled_in_id;
                        let frac = entry
                            .quota_info
                            .as_ref()
                            .map(|q| {
                                q.remaining_fraction.unwrap_or_else(|| {
                                    if disabled || q.reset_time.is_some() {
                                        0.0
                                    } else {
                                        1.0
                                    }
                                })
                            })
                            .unwrap_or(if disabled { 0.0 } else { 1.0 });
                        let reset_time = entry.quota_info.as_ref().and_then(|q| q.reset_time.clone());

                        if !disabled && frac < min_fraction {
                            min_fraction = frac;
                        }
                        if let Some(rt) = &reset_time {
                            if let Ok(parsed_time) = DateTime::parse_from_rfc3339(rt) {
                                let now = Utc::now();
                                let dur = parsed_time.with_timezone(&Utc).signed_duration_since(now);
                                let minutes = dur.num_minutes().max(0);
                                let hours = minutes / 60;
                                let rem_min = minutes % 60;
                                nearest_reset = format!("in {}h {:02}m", hours, rem_min);
                            }
                        }

                        let notice = entry
                            .disabled_reason
                            .filter(|s| !s.is_empty())
                            .or_else(|| entry.tag_description.filter(|s| !s.is_empty()));

                        let is_image_gen = image_gen_set.contains(clean_id.as_str())
                            || clean_id.to_lowercase().contains("image");
                        let modality = if is_image_gen {
                            "image".to_string()
                        } else if web_search_set.contains(clean_id.as_str()) {
                            "search".to_string()
                        } else {
                            "chat".to_string()
                        };

                        let supports_thinking = entry
                            .supports_thinking
                            .unwrap_or(!is_image_gen);

                        let sort_order = recommended_order.get(&id).or_else(|| recommended_order.get(&clean_id)).copied().unwrap_or(usize::MAX);
                        let is_recommended_agent = recommended_order.contains_key(&id) || recommended_order.contains_key(&clean_id);

                        let raw_display = entry.display_name.unwrap_or_else(|| clean_id.clone());
                        let clean_display = raw_display
                            .strip_suffix(" (Disabled)")
                            .or_else(|| raw_display.strip_suffix(" (disabled)"))
                            .or_else(|| raw_display.strip_suffix("-disabled"))
                            .unwrap_or(&raw_display)
                            .to_string();

                        account_models.push(AccountModelStatus {
                            id: clean_id,
                            display_name: clean_display,
                            provider,
                            disabled,
                            remaining_fraction: frac,
                            reset_time,
                            supports_thinking,
                            supports_images: entry.supports_images.unwrap_or(false),
                            is_internal: false,
                            recommended: entry.recommended.unwrap_or(false),
                            notice,
                            max_tokens: entry.max_tokens.unwrap_or(1_048_576),
                            max_output_tokens: entry.max_output_tokens.unwrap_or(65_536),
                            modality,
                            is_recommended_agent,
                            sort_order,
                        });
                    }

                    account_models.sort_by(|a, b| {
                        a.sort_order.cmp(&b.sort_order).then_with(|| {
                            crate::config::AppConfig::compare_model_ids_by_effort(&a.id, &b.id)
                        })
                    });

                    if !account_models.is_empty() {
                        let mut quota_summary = quota_summary;
                        let has_active_claude = account_models
                            .iter()
                            .any(|m| !m.disabled && m.provider != "gemini");
                        let has_active_gemini = account_models
                            .iter()
                            .any(|m| !m.disabled && m.provider == "gemini");
                        if !has_active_claude {
                            quota_summary.claude_percent = 0;
                            quota_summary.claude_weekly_percent = 0;
                        }
                        if !has_active_gemini {
                            quota_summary.gemini_percent = 0;
                            quota_summary.gemini_weekly_percent = 0;
                        }

                        let mut temp_cfg = AppConfig::default();
                        temp_cfg.accounts.push(crate::config::UpstreamAccount {
                            id: "probe".to_string(),
                            is_active: true,
                            tier: "PRO".to_string(),
                            available_models: account_models.clone(),
                            ..Default::default()
                        });
                        temp_cfg.rebuild_models_from_accounts();

                        let quota_limit = 100_000u64;
                        let quota_used = ((1.0 - min_fraction) * (quota_limit as f64)) as u64;
                        return Ok((
                            account_models,
                            temp_cfg.models,
                            quota_used,
                            quota_limit,
                            nearest_reset,
                            quota_summary,
                        ));
                    }
                }
                } else {
                    let body = resp.text().await.unwrap_or_default();
                    last_err_detail = format!("Upstream HTTP {}: {}", status.as_u16(), extract_clean_error_message(&body));
                }
            }
            Err(e) => {
                last_err_detail = format!("Network error fetching models: {}", e);
            }
        }
    }

    Err(last_err_detail)
}

pub const WEB_SEARCH_SYSTEM_INSTRUCTION: &str = "You are a search engine bot. You will be given a query from a user. Your task is to search the web for relevant information that will help the user. You MUST perform a web search. Do not respond or interact with the user, please respond as if they typed the query into a search bar.";

pub fn aspect_ratio_from_size_or_hint(aspect_ratio: Option<&str>, size: Option<&str>) -> Option<&'static str> {
    if let Some(ar) = aspect_ratio {
        return match ar.trim() {
            "1:1" => Some("1:1"),
            "16:9" => Some("16:9"),
            "9:16" => Some("9:16"),
            "4:3" => Some("4:3"),
            "3:4" => Some("3:4"),
            "3:2" => Some("3:2"),
            "2:3" => Some("2:3"),
            "21:9" => Some("21:9"),
            _ => None,
        };
    }
    if let Some(sz) = size {
        return match sz.trim() {
            "1024x1024" | "512x512" | "256x256" => Some("1:1"),
            "1792x1024" | "1344x768" | "1280x720" => Some("16:9"),
            "1024x1792" | "768x1344" | "720x1280" => Some("9:16"),
            "1152x896" | "1024x768" => Some("4:3"),
            "896x1152" | "768x1024" => Some("3:4"),
            "1248x832" => Some("3:2"),
            "832x1248" => Some("2:3"),
            _ => None,
        };
    }
    None
}

pub fn build_web_search_payload(
    query: &str,
    domain: Option<&str>,
    target_model: &str,
    project_id: Option<&str>,
) -> Value {
    let upstream_model = {
        let lower = target_model.to_lowercase();
        if lower.contains("2.5-flash") || lower.contains("argon") {
            normalize_antigravity_upstream_model(target_model)
        } else {
            "gemini-2.5-flash".to_string()
        }
    };
    let effective_query = match domain.map(str::trim).filter(|d| !d.is_empty()) {
        Some(dom) if !query.contains("site:") => format!("{} site:{}", query.trim(), dom),
        _ => query.trim().to_string(),
    };
    let pid = project_id.unwrap_or("aicode-consumers");
    let (request_id, _) = build_official_request_id("search", None, None, 1);

    let mut payload = serde_json::json!({
        "project": pid,
        "requestId": request_id,
        "request": {
            "contents": [{
                "role": "user",
                "parts": [{ "text": effective_query }]
            }],
            "systemInstruction": {
                "role": "user",
                "parts": [{ "text": WEB_SEARCH_SYSTEM_INSTRUCTION }]
            },
            "tools": [{ "googleSearch": {} }],
            "generationConfig": {
                "temperature": 0.2
            }
        },
        "model": upstream_model,
        "userAgent": "antigravity",
        "requestType": "web_search",
    });
    align_official_envelope(&mut payload);
    payload
}

pub fn extract_grounding_info(actual: &Value) -> (Vec<String>, Vec<Value>, String) {
    let mut search_queries: Vec<String> = Vec::new();
    let mut results: Vec<Value> = Vec::new();
    let mut seen_urls = std::collections::HashSet::new();

    if let Some(candidates) = actual.get("candidates").and_then(|c| c.as_array()) {
        for cand in candidates {
            if let Some(gm) = cand.get("groundingMetadata") {
                if let Some(queries) = gm.get("webSearchQueries").and_then(|q| q.as_array()) {
                    for q in queries {
                        if let Some(qs) = q.as_str() {
                            if !search_queries.iter().any(|existing| existing == qs) {
                                search_queries.push(qs.to_string());
                            }
                        }
                    }
                }

                // Map chunk index -> snippet texts from groundingSupports
                let mut chunk_snippets: std::collections::HashMap<usize, Vec<String>> =
                    std::collections::HashMap::new();
                if let Some(supports) = gm.get("groundingSupports").and_then(|s| s.as_array()) {
                    for sup in supports {
                        let snippet = sup
                            .pointer("/segment/text")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .trim();
                        if !snippet.is_empty() {
                            if let Some(indices) =
                                sup.get("groundingChunkIndices").and_then(|i| i.as_array())
                            {
                                for idx in indices {
                                    if let Some(u) = idx.as_u64() {
                                        chunk_snippets
                                            .entry(u as usize)
                                            .or_default()
                                            .push(snippet.to_string());
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(chunks) = gm.get("groundingChunks").and_then(|c| c.as_array()) {
                    for (idx, chunk) in chunks.iter().enumerate() {
                        if let Some(web) = chunk.get("web") {
                            let url = web
                                .get("uri")
                                .or_else(|| web.get("url"))
                                .and_then(|u| u.as_str())
                                .unwrap_or("")
                                .trim();
                            let title = web
                                .get("title")
                                .and_then(|t| t.as_str())
                                .unwrap_or(url)
                                .trim();
                            if !url.is_empty() && seen_urls.insert(url.to_string()) {
                                let snippet = chunk_snippets
                                    .get(&idx)
                                    .map(|v| v.join(" "))
                                    .unwrap_or_default();
                                results.push(serde_json::json!({
                                    "index": results.len() + 1,
                                    "title": title,
                                    "url": url,
                                    "snippet": snippet
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut md = String::new();
    if !results.is_empty() {
        md.push_str("\n\n### Sources\n");
        for item in &results {
            let idx = item.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
            let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("Source");
            let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
            md.push_str(&format!("{}. [{}]({})\n", idx, title, url));
        }
    }

    (search_queries, results, md)
}

fn sanitize_gemini_schema(val: &mut Value) {
    match val {
        Value::Object(map) => {
            for key in [
                "exclusiveMinimum",
                "exclusiveMaximum",
                "$schema",
                "$id",
                "$defs",
                "definitions",
                "additionalProperties",
                "propertyNames",
                "patternProperties",
                "examples",
                "readOnly",
                "writeOnly",
                "deprecated",
            ] {
                map.remove(key);
            }
            if let Some(const_val) = map.remove("const") {
                map.insert("enum".to_string(), Value::Array(vec![const_val]));
            }
            if let Some(Value::Array(types)) = map.get("type").cloned() {
                if let Some(first_non_null) = types
                    .into_iter()
                    .find(|t| t.as_str() != Some("null"))
                {
                    map.insert("type".to_string(), first_non_null);
                }
            }
            for v in map.values_mut() {
                sanitize_gemini_schema(v);
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                sanitize_gemini_schema(v);
            }
        }
        _ => {}
    }
}

pub fn build_antigravity_payload(
    req: &OpenAIChatRequest,
    target_model: &str,
    project_id: Option<&str>,
    reasoning_effort: Option<ReasoningEffort>,
) -> Value {
    build_antigravity_payload_with_meta(req, target_model, project_id, reasoning_effort, None, None)
}

pub fn build_antigravity_payload_with_meta(
    req: &OpenAIChatRequest,
    target_model: &str,
    project_id: Option<&str>,
    reasoning_effort: Option<ReasoningEffort>,
    _platform_override: Option<&str>,
    _ide_version_override: Option<&str>,
) -> Value {
    let upstream_model = normalize_antigravity_upstream_model(target_model);
    let lower_target = target_model.to_lowercase();
    let is_image_request = lower_target.contains("image") || upstream_model.contains("image");
    let is_web_search_model =
        lower_target.contains("web-search") || lower_target.contains("google-search");
    let mut contents: Vec<Value> = Vec::new();
    let mut system_parts = Vec::new();

    for msg in &req.messages {
        if msg.role == "tool" {
            let call_id = msg.tool_call_id.clone().unwrap_or_default();
            let name = msg
                .name
                .clone()
                .or_else(|| get_tool_name_for_call_id(&call_id))
                .unwrap_or_else(|| "tool".to_string());
            let content_str = match &msg.content {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };

            let tool_part = if let Some((_sig, tool_name)) = get_thought_signature_and_name(&call_id) {
                let res_obj = serde_json::from_str::<Value>(&content_str)
                    .unwrap_or_else(|_| serde_json::json!({ "output": content_str }));
                serde_json::json!({
                    "functionResponse": {
                        "name": tool_name,
                        "response": { "result": res_obj },
                        "id": call_id
                    }
                })
            } else {
                serde_json::json!({
                    "text": format!("[Tool result for {}: {}]", name, content_str)
                })
            };

            // Merge with preceding user message if present (Gemini requires grouping consecutive user/tool responses)
            if let Some(last) = contents.last_mut() {
                if last.get("role").and_then(|r| r.as_str()) == Some("user") {
                    if let Some(parts) = last.get_mut("parts").and_then(|p| p.as_array_mut()) {
                        parts.push(tool_part);
                        continue;
                    }
                }
            }

            contents.push(serde_json::json!({
                "role": "user",
                "parts": [tool_part]
            }));
            continue;
        }

        let mut msg_parts = Vec::new();
        match &msg.content {
            Value::Null => {}
            Value::String(s) => {
                if !s.is_empty() {
                    msg_parts.push(serde_json::json!({ "text": s }));
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
                    if item_type == "text" {
                        if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
                            msg_parts.push(serde_json::json!({ "text": t }));
                        }
                    } else if item_type == "image_url" || item_type == "image" {
                        let mut found_img = false;
                        // Format A: OpenAI image_url object or string
                        let url_str = item.get("image_url").and_then(|u| {
                            if let Some(s) = u.as_str() {
                                Some(s)
                            } else {
                                u.get("url").and_then(|s| s.as_str())
                            }
                        });

                        if let Some(img_url) = url_str {
                            if let Some(rest) = img_url.strip_prefix("data:") {
                                if let Some((mime, b64)) = rest.split_once(";base64,") {
                                    let clean_b64 = b64.replace(['\r', '\n', ' '], "");
                                    msg_parts.push(serde_json::json!({
                                        "inlineData": {
                                            "mimeType": mime.trim(),
                                            "data": clean_b64
                                        }
                                    }));
                                    found_img = true;
                                }
                            }
                        }

                        // Format B: Claude source block inside OpenAI
                        if !found_img {
                            if let Some(source) = item.get("source") {
                                let media_type = source
                                    .get("media_type")
                                    .and_then(|m| m.as_str())
                                    .unwrap_or("image/png");
                                if let Some(b64) = source.get("data").and_then(|d| d.as_str()) {
                                    let clean_b64 = b64.replace(['\r', '\n', ' '], "");
                                    msg_parts.push(serde_json::json!({
                                        "inlineData": {
                                            "mimeType": media_type,
                                            "data": clean_b64
                                        }
                                    }));
                                }
                            }
                        }
                    }
                }
            }
            other => {
                msg_parts.push(serde_json::json!({ "text": other.to_string() }));
            }
        }

        if msg.role == "system" || msg.role == "developer" {
            system_parts.extend(msg_parts);
        } else {
            let role = if msg.role == "assistant" {
                "model"
            } else {
                "user"
            };
            if msg.role == "assistant" {
                if let Some(tool_calls) = &msg.tool_calls {
                    for tc in tool_calls {
                        let fn_obj = tc.get("function").unwrap_or(tc);
                        let name = fn_obj
                            .get("name")
                            .and_then(|n| n.as_str())
                            .unwrap_or("tool");
                        let args_val = fn_obj
                            .get("arguments")
                            .and_then(|a| {
                                if let Some(s) = a.as_str() {
                                    serde_json::from_str::<Value>(s).ok()
                                } else {
                                    Some(a.clone())
                                }
                            })
                            .unwrap_or(serde_json::json!({}));
                        let id = tc.get("id").and_then(|i| i.as_str()).unwrap_or("");
                        let args_str = serde_json::to_string(&args_val).unwrap_or_default();

                        if let Some(sig) = get_thought_signature(id) {
                            msg_parts.push(serde_json::json!({
                                "thoughtSignature": sig,
                                "functionCall": {
                                    "name": name,
                                    "args": args_val,
                                    "id": id
                                }
                            }));
                        } else {
                            // Without thoughtSignature, Google Antigravity rejects functionCall with
                            // 400 Bad Request: "Function call is missing a thought_signature in functionCall parts".
                            // Formatting historical call as text preserves context for the model while returning 200 OK cleanly.
                            msg_parts.push(serde_json::json!({
                                "text": format!("[Called tool {}({})]", name, args_str)
                            }));
                        }
                    }
                }
            }
            if msg_parts.is_empty() {
                msg_parts.push(serde_json::json!({ "text": " " }));
            }

            // Merge with preceding message if same role
            if let Some(last) = contents.last_mut() {
                if last.get("role").and_then(|r| r.as_str()) == Some(role) {
                    if let Some(parts) = last.get_mut("parts").and_then(|p| p.as_array_mut()) {
                        parts.extend(msg_parts);
                        continue;
                    }
                }
            }

            contents.push(serde_json::json!({
                "role": role,
                "parts": msg_parts
            }));
        }
    }

    if contents.is_empty() {
        contents.push(serde_json::json!({
            "role": "user",
            "parts": [{ "text": "Hello" }]
        }));
    }

    let mut gen_config = serde_json::json!({});
    if let Some(temp) = req.temperature {
        gen_config["temperature"] = serde_json::json!(temp);
    }
    let max_output_tok = req
        .max_completion_tokens
        .or(req.max_tokens)
        .unwrap_or(65536);
    gen_config["maxOutputTokens"] = serde_json::json!(max_output_tok);

    // Configure image generation options when targeting Gemini Flash Image
    if is_image_request {
        gen_config["responseModalities"] = serde_json::json!(["TEXT", "IMAGE"]);
        let ar_hint = req
            .extra
            .get("aspect_ratio")
            .or_else(|| req.extra.get("aspectRatio"))
            .and_then(|v| v.as_str());
        let size_hint = req.extra.get("size").and_then(|v| v.as_str());
        if let Some(ar) = aspect_ratio_from_size_or_hint(ar_hint, size_hint) {
            gen_config["imageConfig"] = serde_json::json!({ "aspectRatio": ar });
        }
    }

    // Configure thinking / reasoning according to model architecture and user selection
    if !is_image_request && !is_web_search_model {
        match reasoning_effort {
            Some(ReasoningEffort::Off) => {
                if target_model.contains("argon") {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "thinkingLevel": "OFF",
                        "thinkingBudget": 0
                    });
                } else {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "thinkingBudget": 0
                    });
                }
            }
            Some(ReasoningEffort::Low) => {
                if target_model.contains("argon")
                    || (target_model.contains("gemini") && !target_model.contains("2.5"))
                {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingLevel": "LOW"
                    });
                } else if target_model.contains("flash") {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingBudget": 1000
                    });
                } else {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingBudget": 1024
                    });
                }
            }
            Some(ReasoningEffort::Medium) => {
                if target_model.contains("argon")
                    || (target_model.contains("gemini") && !target_model.contains("2.5"))
                {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingLevel": "MEDIUM"
                    });
                } else if target_model.contains("flash") {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingBudget": 4000
                    });
                } else {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingBudget": 4096
                    });
                }
            }
            Some(ReasoningEffort::High) => {
                if target_model.contains("argon")
                    || (target_model.contains("gemini") && !target_model.contains("2.5"))
                {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingLevel": "HIGH"
                    });
                } else if target_model.contains("flash") {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingBudget": -1
                    });
                } else {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "includeThoughts": true,
                        "thinkingBudget": 16384
                    });
                }
            }
            None => {
                if target_model.contains("argon") {
                    if target_model.ends_with("-low") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingLevel": "LOW" });
                    } else if target_model.ends_with("-high") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingLevel": "HIGH" });
                    } else if target_model.ends_with("-medium") || target_model == "gemini-4-argon" {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingLevel": "MEDIUM" });
                    }
                } else if target_model.contains("flash") {
                    if target_model.ends_with("-low") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingBudget": 1000 });
                    } else if target_model.ends_with("-medium") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingBudget": 4000 });
                    } else if target_model.ends_with("-high") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingBudget": -1 });
                    }
                } else if target_model.contains("claude") {
                    if target_model.ends_with("-low") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingBudget": 1024 });
                    } else if target_model.ends_with("-medium") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingBudget": 4096 });
                    } else if target_model.ends_with("-high") {
                        gen_config["thinkingConfig"] =
                            serde_json::json!({ "includeThoughts": true, "thinkingBudget": 16384 });
                    }
                }
            }
        }
    }

    // Enforce maxOutputTokens > thinkingBudget for Claude and reasoning models
    if let Some(budget) = gen_config
        .get("thinkingConfig")
        .and_then(|tc| tc.get("thinkingBudget"))
        .and_then(|b| b.as_i64())
    {
        if budget > 0 {
            let current_max = gen_config
                .get("maxOutputTokens")
                .and_then(|m| m.as_i64())
                .unwrap_or(0);
            if current_max <= budget {
                gen_config["maxOutputTokens"] = serde_json::json!(budget + 1024);
            }
            if upstream_model.contains("claude") {
                if let Some(obj) = gen_config.as_object_mut() {
                    obj.remove("temperature");
                }
            }
        }
    }

    let mut inner_request = serde_json::json!({
        "contents": contents,
        "generationConfig": gen_config
    });

    // Map OpenAI tools to Gemini functionDeclarations and googleSearch grounding
    let mut function_declarations = Vec::new();
    let mut enable_google_search = is_web_search_model;
    let tools_list = req
        .tools
        .as_ref()
        .or_else(|| req.extra.get("tools").and_then(|t| t.as_array()));
    if let Some(tools) = tools_list {
        for t in tools {
            let t_type = t.get("type").and_then(|s| s.as_str()).unwrap_or("");
            if t_type == "web_search"
                || t_type == "web_search_preview"
                || t_type == "web_search_2025_03_05"
                || t_type == "google_search"
                || t.get("googleSearch").is_some()
                || t.get("google_search").is_some()
            {
                enable_google_search = true;
                continue;
            }
            let fn_obj = if t_type == "function" {
                t.get("function").unwrap_or(t)
            } else {
                t
            };
            if let Some(name) = fn_obj.get("name").and_then(|n| n.as_str()) {
                let desc = fn_obj
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("");
                let mut params = fn_obj
                    .get("parameters")
                    .cloned()
                    .unwrap_or(serde_json::json!({
                        "type": "object",
                        "properties": {}
                    }));
                sanitize_gemini_schema(&mut params);
                function_declarations.push(serde_json::json!({
                    "name": name,
                    "description": desc,
                    "parameters": params
                }));
            }
        }
    }
    if !is_image_request {
        let mut gemini_tools: Vec<Value> = Vec::new();
        if !function_declarations.is_empty() {
            gemini_tools.push(serde_json::json!({
                "functionDeclarations": function_declarations
            }));
        }
        if enable_google_search {
            gemini_tools.push(serde_json::json!({
                "googleSearch": {}
            }));
        }
        if !gemini_tools.is_empty() {
            inner_request["tools"] = serde_json::json!(gemini_tools);
        }
    }

    if !is_image_request {
        if !system_parts.is_empty() {
            inner_request["systemInstruction"] = serde_json::json!({
                "role": "user",
                "parts": system_parts
            });
        } else if is_web_search_model {
            inner_request["systemInstruction"] = serde_json::json!({
                "role": "user",
                "parts": [{ "text": WEB_SEARCH_SYSTEM_INSTRUCTION }]
            });
        }
    }

    let pid = project_id.unwrap_or("aicode-consumers");
    let prefix = if is_web_search_model { "search" } else { "agent" };
    let turn = inner_request
        .get("contents")
        .and_then(|c| c.as_array())
        .map(|arr| arr.iter().filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user")).count() as u32)
        .unwrap_or(1)
        .max(1);
    let (request_id, _) = build_official_request_id(prefix, None, None, turn);
    let request_type = if is_image_request {
        "image_gen"
    } else if is_web_search_model {
        "web_search"
    } else {
        "agent"
    };

    let mut payload = serde_json::json!({
        "project": pid,
        "requestId": request_id,
        "request": inner_request,
        "model": upstream_model,
        "userAgent": "antigravity",
        "requestType": request_type,
    });
    align_official_envelope(&mut payload);
    payload
}

/// Folds `request.systemInstruction` into `request.contents` as a leading user turn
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
    wrapped_parts.push(serde_json::json!({ "text": "[System Instructions]" }));
    wrapped_parts.extend(sys_parts);
    wrapped_parts.push(serde_json::json!({ "text": "[End System Instructions]\n" }));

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

pub fn build_antigravity_payload_from_claude(
    req: &Value,
    target_model: &str,
    project_id: Option<&str>,
    reasoning_effort: Option<ReasoningEffort>,
) -> Value {
    build_antigravity_payload_from_claude_with_meta(
        req,
        target_model,
        project_id,
        reasoning_effort,
        None,
        None,
    )
}

pub fn build_antigravity_payload_from_claude_with_meta(
    req: &Value,
    target_model: &str,
    project_id: Option<&str>,
    reasoning_effort: Option<ReasoningEffort>,
    _platform_override: Option<&str>,
    _ide_version_override: Option<&str>,
) -> Value {
    let upstream_model = normalize_antigravity_upstream_model(target_model);
    let lower_target = target_model.to_lowercase();
    let is_image_request = lower_target.contains("image") || upstream_model.contains("image");
    let is_web_search_model =
        lower_target.contains("web-search") || lower_target.contains("google-search");
    let mut contents: Vec<Value> = Vec::new();
    let mut system_parts = Vec::new();

    // 1. Extract system instructions
    if let Some(sys) = req.get("system") {
        if let Some(s) = sys.as_str() {
            system_parts.push(serde_json::json!({ "text": s }));
        } else if let Some(arr) = sys.as_array() {
            for item in arr {
                if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                    system_parts.push(serde_json::json!({ "text": t }));
                }
            }
        }
    }

    // 2. Extract messages
    if let Some(msgs) = req.get("messages").and_then(|m| m.as_array()) {
        for msg in msgs {
            let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
            let gemini_role = if role == "assistant" { "model" } else { "user" };

            let mut parts = Vec::new();

            if let Some(content_str) = msg.get("content").and_then(|c| c.as_str()) {
                parts.push(serde_json::json!({ "text": content_str }));
            } else if let Some(content_arr) = msg.get("content").and_then(|c| c.as_array()) {
                for block in content_arr {
                    let b_type = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
                    if b_type == "text" {
                        if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                            parts.push(serde_json::json!({ "text": t }));
                        }
                    } else if b_type == "image" {
                        if let Some(source) = block.get("source") {
                            let media_type = source
                                .get("media_type")
                                .and_then(|m| m.as_str())
                                .unwrap_or("image/png");
                            let b64_data =
                                source.get("data").and_then(|d| d.as_str()).unwrap_or("");
                            if !b64_data.is_empty() {
                                parts.push(serde_json::json!({
                                    "inlineData": {
                                        "mimeType": media_type,
                                        "data": b64_data
                                    }
                                }));
                            }
                        }
                    } else if b_type == "thinking" {
                        if let Some(th) = block.get("thinking").and_then(|v| v.as_str()) {
                            parts.push(serde_json::json!({ "thought": true, "text": th }));
                        }
                    } else if b_type == "tool_use" {
                        let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("tool");
                        let input = block.get("input").cloned().unwrap_or(serde_json::json!({}));
                        let id = block.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        if let Some(sig) = get_thought_signature(id) {
                            parts.push(serde_json::json!({
                                "thoughtSignature": sig,
                                "functionCall": {
                                    "name": name,
                                    "args": input,
                                    "id": id
                                }
                            }));
                        } else {
                            parts.push(serde_json::json!({
                                "text": format!("[Called tool {}({})]", name, input)
                            }));
                        }
                    } else if b_type == "tool_result" {
                        let tool_use_id = block
                            .get("tool_use_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let result_content = block
                            .get("content")
                            .cloned()
                            .unwrap_or(serde_json::json!("success"));
                        if get_thought_signature(tool_use_id).is_some() {
                            let tool_name = get_tool_name_for_call_id(tool_use_id)
                                .unwrap_or_else(|| "tool".to_string());
                            parts.push(serde_json::json!({
                                "functionResponse": {
                                    "name": tool_name,
                                    "response": { "result": result_content },
                                    "id": tool_use_id
                                }
                            }));
                        } else {
                            let tool_name = get_tool_name_for_call_id(tool_use_id)
                                .unwrap_or_else(|| "tool".to_string());
                            parts.push(serde_json::json!({
                                "text": format!("[Tool result for {}: {}]", tool_name, result_content)
                            }));
                        }
                    }
                }
            }

            if !parts.is_empty() {
                contents.push(serde_json::json!({
                    "role": gemini_role,
                    "parts": parts
                }));
            }
        }
    }

    if contents.is_empty() {
        contents.push(serde_json::json!({
            "role": "user",
            "parts": [{ "text": "Hello" }]
        }));
    }

    // 3. Generation config
    let mut gen_config = serde_json::json!({});
    if let Some(max_tok) = req
        .get("max_completion_tokens")
        .or_else(|| req.get("max_tokens"))
        .and_then(|v| v.as_u64())
    {
        gen_config["maxOutputTokens"] = serde_json::json!(max_tok);
    } else {
        gen_config["maxOutputTokens"] = serde_json::json!(65536);
    }

    if !is_image_request {
        match reasoning_effort {
            Some(ReasoningEffort::Off) => {
                if target_model.contains("argon") {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "thinkingLevel": "OFF",
                        "thinkingBudget": 0
                    });
                } else {
                    gen_config["thinkingConfig"] = serde_json::json!({
                        "thinkingBudget": 0
                    });
                }
            }
            Some(ReasoningEffort::Low) => {
                if target_model.contains("argon")
                    || (target_model.contains("gemini") && !target_model.contains("2.5"))
                {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingLevel": "LOW" });
                } else if target_model.contains("flash") {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": 1000 });
                } else {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": 1024 });
                }
            }
            Some(ReasoningEffort::Medium) => {
                if target_model.contains("argon")
                    || (target_model.contains("gemini") && !target_model.contains("2.5"))
                {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingLevel": "MEDIUM" });
                } else if target_model.contains("flash") {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": 4000 });
                } else {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": 4096 });
                }
            }
            Some(ReasoningEffort::High) => {
                if target_model.contains("argon")
                    || (target_model.contains("gemini") && !target_model.contains("2.5"))
                {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingLevel": "HIGH" });
                } else if target_model.contains("flash") {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": -1 });
                } else {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": 16384 });
                }
            }
            None => {
                if let Some(th) = req.get("thinking") {
                    if th.get("type").and_then(|t| t.as_str()) == Some("enabled") {
                        let budget = th
                            .get("budget_tokens")
                            .and_then(|b| b.as_u64())
                            .unwrap_or(4096)
                            .max(1024);
                        gen_config["thinkingConfig"] = serde_json::json!({
                            "includeThoughts": true,
                            "thinkingBudget": budget
                        });
                    }
                } else if target_model.contains("argon") {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingLevel": "MEDIUM" });
                } else if target_model.ends_with("-high") {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": -1 });
                } else if target_model.ends_with("-medium") {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": 4000 });
                } else if target_model.ends_with("-low") {
                    gen_config["thinkingConfig"] =
                        serde_json::json!({ "includeThoughts": true, "thinkingBudget": 1000 });
                }
            }
        }
    }

    if !gen_config
        .as_object()
        .is_some_and(|obj| obj.contains_key("thinkingConfig"))
    {
        if let Some(temp) = req.get("temperature").and_then(|v| v.as_f64()) {
            gen_config["temperature"] = serde_json::json!(temp);
        }
    }

    // Enforce maxOutputTokens > thinkingBudget for Claude and reasoning models
    if let Some(budget) = gen_config
        .get("thinkingConfig")
        .and_then(|tc| tc.get("thinkingBudget"))
        .and_then(|b| b.as_i64())
    {
        if budget > 0 {
            let current_max = gen_config
                .get("maxOutputTokens")
                .and_then(|m| m.as_i64())
                .unwrap_or(0);
            if current_max <= budget {
                gen_config["maxOutputTokens"] = serde_json::json!(budget + 1024);
            }
            if upstream_model.contains("claude") {
                if let Some(obj) = gen_config.as_object_mut() {
                    obj.remove("temperature");
                }
            }
        }
    }

    let mut inner_request = serde_json::json!({
        "contents": contents,
        "generationConfig": gen_config
    });

    // Map Claude tools to Gemini functionDeclarations and googleSearch grounding
    let mut function_declarations = Vec::new();
    let mut enable_google_search = is_web_search_model;
    if let Some(tools) = req.get("tools").and_then(|t| t.as_array()) {
        for t in tools {
            let t_type = t.get("type").and_then(|s| s.as_str()).unwrap_or("");
            if t_type.starts_with("web_search")
                || t_type == "google_search"
                || t.get("googleSearch").is_some()
            {
                enable_google_search = true;
                continue;
            }
            if let Some(name) = t.get("name").and_then(|n| n.as_str()) {
                let desc = t.get("description").and_then(|d| d.as_str()).unwrap_or("");
                let mut params = t
                    .get("input_schema")
                    .or_else(|| t.get("parameters"))
                    .cloned()
                    .unwrap_or(serde_json::json!({
                        "type": "object",
                        "properties": {}
                    }));
                sanitize_gemini_schema(&mut params);
                function_declarations.push(serde_json::json!({
                    "name": name,
                    "description": desc,
                    "parameters": params
                }));
            }
        }
    }
    if !is_image_request {
        let mut gemini_tools: Vec<Value> = Vec::new();
        if !function_declarations.is_empty() {
            gemini_tools.push(serde_json::json!({
                "functionDeclarations": function_declarations
            }));
        }
        if enable_google_search {
            gemini_tools.push(serde_json::json!({
                "googleSearch": {}
            }));
        }
        if !gemini_tools.is_empty() {
            inner_request["tools"] = serde_json::json!(gemini_tools);
        }
    }

    if !is_image_request {
        if !system_parts.is_empty() {
            inner_request["systemInstruction"] = serde_json::json!({
                "role": "user",
                "parts": system_parts
            });
        } else if is_web_search_model {
            inner_request["systemInstruction"] = serde_json::json!({
                "role": "user",
                "parts": [{ "text": WEB_SEARCH_SYSTEM_INSTRUCTION }]
            });
        }
    }

    let pid = project_id.unwrap_or("aicode-consumers");
    let prefix = if is_web_search_model { "search" } else { "agent" };
    let turn = inner_request
        .get("contents")
        .and_then(|c| c.as_array())
        .map(|arr| arr.iter().filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user")).count() as u32)
        .unwrap_or(1)
        .max(1);
    let (request_id, _) = build_official_request_id(prefix, None, None, turn);
    let request_type = if is_image_request {
        "image_gen"
    } else if is_web_search_model {
        "web_search"
    } else {
        "agent"
    };

    let mut payload = serde_json::json!({
        "project": pid,
        "requestId": request_id,
        "request": inner_request,
        "model": upstream_model,
        "userAgent": "antigravity",
        "requestType": request_type,
    });
    align_official_envelope(&mut payload);
    payload
}

pub fn convert_antigravity_response_to_claude(raw: &Value, model: &str) -> Value {
    let actual = raw.get("response").unwrap_or(raw);
    let mut text_parts = String::new();
    let mut thinking_parts = String::new();
    let mut tool_use_blocks: Vec<Value> = Vec::new();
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
                        tool_use_blocks.push(serde_json::json!({
                            "type": "tool_use",
                            "id": call_id,
                            "name": name,
                            "input": args_val
                        }));
                    } else if let Some(txt) = part.get("text").and_then(|t| t.as_str()) {
                        if is_thought {
                            thinking_parts.push_str(txt);
                        } else {
                            text_parts.push_str(txt);
                        }
                    } else if let Some(inline) = part.get("inlineData") {
                        let mime = inline
                            .get("mimeType")
                            .and_then(|m| m.as_str())
                            .unwrap_or("image/png");
                        if let Some(b64) = inline.get("data").and_then(|d| d.as_str()) {
                            text_parts.push_str(&format!("[Generated Image: {} bytes, {}]\n![Generated Image](data:{};base64,{})", b64.len(), mime, mime, b64));
                        }
                    }
                }
            }
        }
    }

    let mut content_blocks = Vec::new();
    if !thinking_parts.is_empty() {
        content_blocks.push(serde_json::json!({
            "type": "thinking",
            "thinking": thinking_parts
        }));
    }
    if !text_parts.is_empty() || tool_use_blocks.is_empty() {
        content_blocks.push(serde_json::json!({
            "type": "text",
            "text": text_parts
        }));
    }
    content_blocks.extend(tool_use_blocks.iter().cloned());

    let stop_reason = if !tool_use_blocks.is_empty() {
        "tool_use"
    } else if finish_reason_raw == Some("MAX_TOKENS") {
        "max_tokens"
    } else {
        "end_turn"
    };

    let mut prompt_tok = 50;
    let mut cand_tok = 150;
    let mut cached_tok = 0;
    if let Some(usage) = actual.get("usageMetadata") {
        if let Some(pt) = usage.get("promptTokenCount").and_then(|v| v.as_u64()) {
            prompt_tok = pt;
        }
        if let Some(ct) = usage.get("candidatesTokenCount").and_then(|v| v.as_u64()) {
            cand_tok = ct;
        }
        if let Some(cct) = usage.get("cachedContentTokenCount").and_then(|v| v.as_u64()) {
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

    if let Some(candidates) = actual.get("candidates").and_then(|c| c.as_array()) {
        for candidate in candidates {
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
                            full_text.push_str(&format!("[Generated Image: {} bytes, {}]\n![Generated Image](data:{};base64,{})", b64.len(), mime, mime, b64));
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

    let finish_reason = if !tool_calls.is_empty() {
        Some("tool_calls".to_string())
    } else {
        Some("stop".to_string())
    };

    let mut prompt_tok = 50;
    let mut cand_tok = 150;
    let mut cached_tok = 0;
    if let Some(usage) = actual.get("usageMetadata") {
        if let Some(pt) = usage.get("promptTokenCount").and_then(|v| v.as_u64()) {
            prompt_tok = pt;
        }
        if let Some(ct) = usage.get("candidatesTokenCount").and_then(|v| v.as_u64()) {
            cand_tok = ct;
        }
        if let Some(cct) = usage.get("cachedContentTokenCount").and_then(|v| v.as_u64()) {
            cached_tok = cct;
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
                reasoning_tokens: 0,
                audio_tokens: 0,
                accepted_prediction_tokens: 0,
                rejected_prediction_tokens: 0,
            }),
            prompt_cache_hit_tokens: if cached_tok > 0 { Some(cached_tok) } else { None },
            prompt_cache_miss_tokens: if cached_tok > 0 { Some(prompt_tok.saturating_sub(cached_tok)) } else { None },
        }),
    }
}
