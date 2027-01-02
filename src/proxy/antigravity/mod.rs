use crate::config::{AccountModelStatus, AppConfig, ModelCatalogItem};
use crate::proxy::mappers::openai::*;
use crate::proxy::router::ReasoningEffort;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

pub mod headers;
pub mod oauth;
pub use oauth::*;
pub mod response;
pub mod sanitizer;
pub use response::*;
pub use sanitizer::*;
pub mod thought_cache;
pub use headers::*;
pub mod envelope;
pub use envelope::*;
pub use thought_cache::*;
pub mod model_meta;
pub use model_meta::*;

static REQUEST_TYPE_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets upstream `requestType` mode (`"agent"` = 0, `"standard"` = 1, `"none"` = 2).
pub fn set_request_type_mode(mode: &str) {
    let code = match mode.trim().to_ascii_lowercase().as_str() {
        "standard" => 1,
        "none" => 2,
        _ => 0,
    };
    REQUEST_TYPE_MODE.store(code, std::sync::atomic::Ordering::Relaxed);
}

pub fn configured_request_type_mode() -> Option<&'static str> {
    match REQUEST_TYPE_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some("standard"),
        2 => None,
        _ => Some("agent"),
    }
}

pub fn is_image_generation_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower.contains("image") || lower.contains("nano-banana")
}

pub fn normalize_antigravity_upstream_model(requested: &str) -> String {
    let lower = requested.trim().to_lowercase();
    let clean = lower
        .trim_end_matches("-no-thinking")
        .trim_end_matches(" (no-thinking)")
        .trim_end_matches(" (none)")
        .trim_end_matches("-none");

    // Effort-suffixed aliases are a local/UI convention; the official 2.38.0
    // resolver only knows `gemini-3.8-flash-tiered`. Collapse the aliases to the
    // real upstream id instead of forwarding names the server rejects.
    if clean == "gemini-3.8-flash-low"
        || clean == "gemini-3.8-flash (low)"
        || clean == "gemini-3.8-flash-medium"
        || clean == "gemini-3.8-flash (medium)"
        || clean == "gemini-3.8-flash-high"
        || clean == "gemini-3.8-flash (high)"
        || clean == "gemini-3.8-flash"
        || clean == "gemini-3.8-flash-tiered"
    {
        "gemini-3.8-flash-tiered".to_string()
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
    } else if clean.contains("nano-banana") {
        "gemini-nano-banana-3".to_string()
    } else if clean.contains("image") {
        "gemini-3.1-flash-image".to_string()
    } else if clean.contains("web-search")
        || clean.contains("google-search")
        || clean.contains("transcrib")
    {
        "gemini-2.5-flash".to_string()
    } else if clean.starts_with("gpt-oss")
        || clean.starts_with("gemini-helium-")
        || clean.starts_with("gemini-3-flash")
        || clean.starts_with("gemini-4-")
    {
        clean.to_string()
    } else if clean.starts_with("gemini-3.1-pro") || clean.starts_with("gemini-3-pro") {
        "gemini-4-hydrogen-tiered-high".to_string()
    } else if clean.contains("pro") {
        // No `gemini-2.5-pro` in the 2.38.0 catalog; use the official default agent model.
        "gemini-4-hydrogen-high".to_string()
    } else if matches!(
        clean,
        "gemini-2.5-flash" | "gemini-2.5-flash-lite" | "gemini-2.5-flash-thinking"
    ) {
        clean.to_string()
    } else if clean.contains("gemini-2.5-flash") {
        "gemini-2.5-flash".to_string()
    } else if clean.contains("gemini-3.1-flash-lite") {
        "gemini-3.1-flash-lite".to_string()
    } else if clean.contains("gemini-3.5-flash-lite") {
        "gemini-3.5-flash-lite".to_string()
    } else {
        // Official `defaultAgentModelId` in the 2.38.0 catalog.
        "gemini-4-hydrogen-high".to_string()
    }
}

fn is_generic_google_help_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("support.google.com/accounts/answer/")
}

fn find_validation_url_in_json(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            for key in ["validation_url", "validationUrl"] {
                if let Some(s) = map.get(key).and_then(|v| v.as_str()) {
                    let trimmed = s.trim();
                    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                        return Some(trimmed.to_string());
                    }
                }
            }
            if let Some(msg) = map.get("message").and_then(|v| v.as_str()) {
                if let Ok(inner) = serde_json::from_str::<Value>(msg) {
                    if let Some(found) = find_validation_url_in_json(&inner) {
                        return Some(found);
                    }
                }
            }
            for (k, v) in map {
                if k == "message" {
                    continue;
                }
                if let Some(found) = find_validation_url_in_json(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(find_validation_url_in_json),
        _ => None,
    }
}

/// Extracts the actionable account verification URL from an upstream error payload,
/// prioritizing structured `validation_url` / `validationUrl` fields over generic
/// `support.google.com/accounts/answer/...` help links.
pub fn extract_validation_url(raw: &str) -> Option<String> {
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        if let Some(url) = find_validation_url_in_json(&val) {
            return Some(url);
        }
    }
    let mut rest = raw;
    while let Some(idx) = rest.find("https://") {
        let slice = &rest[idx..];
        let end = slice
            .find(|c: char| {
                c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ']' || c == '>'
            })
            .unwrap_or(slice.len());
        let url = slice[..end].trim_end_matches(['.', ',', ';']);
        if url.len() > "https://".len() && !is_generic_google_help_url(url) {
            return Some(url.to_string());
        }
        rest = &slice[end..];
    }
    None
}

pub fn extract_clean_error_message(raw: &str) -> String {
    let mut base_msg = raw.to_string();
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        if let Some(msg) = val.pointer("/error/message").and_then(|m| m.as_str()) {
            if let Ok(inner) = serde_json::from_str::<Value>(msg) {
                if let Some(inner_msg) = inner.pointer("/error/message").and_then(|m| m.as_str()) {
                    base_msg = inner_msg.to_string();
                } else if let Some(inner_msg) = inner.get("message").and_then(|m| m.as_str()) {
                    base_msg = inner_msg.to_string();
                } else {
                    base_msg = msg.to_string();
                }
            } else {
                base_msg = msg.to_string();
            }
        } else if let Some(msg) = val.get("message").and_then(|m| m.as_str()) {
            base_msg = msg.to_string();
        }
    }
    if let Some(val_url) = extract_validation_url(raw) {
        if !base_msg.contains(&val_url) {
            return format!("{} (validation_url: {})", base_msg, val_url);
        }
    }
    base_msg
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
    /// Official `model` enum, e.g. `MODEL_PLACEHOLDER_M530`.
    model: Option<String>,
    /// Catalog reasoning level: 1 = LOW, 2 = MEDIUM, 3 = HIGH, 100 = XHIGH.
    #[serde(rename = "thinkingLevel")]
    thinking_level: Option<i32>,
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

#[derive(Debug, Clone, Default)]
pub struct DetailedQuotaInfo {
    pub claude_percent: i32,
    pub claude_reset: String,
    pub claude_reset_at: Option<i64>,
    pub claude_weekly_percent: i32,
    pub claude_weekly_reset: String,
    pub claude_weekly_reset_at: Option<i64>,
    pub gemini_percent: i32,
    pub gemini_reset: String,
    pub gemini_reset_at: Option<i64>,
    pub gemini_weekly_percent: i32,
    pub gemini_weekly_reset: String,
    pub gemini_weekly_reset_at: Option<i64>,
}

impl DetailedQuotaInfo {
    fn model_fraction(&self, gemini: bool, reported: Option<f64>, has_reset: bool) -> f64 {
        let fraction = match reported {
            Some(value) => value,
            None if has_reset => 0.0,
            None if gemini => self.gemini_percent.min(self.gemini_weekly_percent) as f64 / 100.0,
            None => self.claude_percent.min(self.claude_weekly_percent) as f64 / 100.0,
        };
        if fraction > 0.015 { fraction.min(1.0) } else { 0.0 }
    }
}

#[test]
fn missing_model_fraction_never_invents_full_quota() {
    let quota = DetailedQuotaInfo {
        gemini_percent: 67,
        gemini_weekly_percent: 21,
        ..Default::default()
    };
    assert_eq!(quota.model_fraction(true, None, false), 0.21);
    assert_eq!(quota.model_fraction(false, None, false), 0.0);
    assert_eq!(quota.model_fraction(true, None, true), 0.0);
    assert_eq!(quota.model_fraction(true, Some(0.015), false), 0.0);
    assert_eq!(quota.model_fraction(true, Some(1.0), false), 1.0);
}

pub async fn fetch_user_quota_summary_with_ua(
    client: &wreq::Client,
    access_token: &str,
    user_agent_override: Option<&str>,
) -> DetailedQuotaInfo {
    checked_quota_summary(client, access_token, user_agent_override).await.unwrap_or_default()
}

async fn checked_quota_summary(
    client: &wreq::Client,
    access_token: &str,
    user_agent_override: Option<&str>,
) -> Result<DetailedQuotaInfo, String> {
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
                    if data.groups.iter().all(|group| group.buckets.is_empty()) {
                        continue;
                    }
                    let mut claude_5h_frac = 1.0f64;
                    let mut claude_5h_reset = "4h 00m".to_string();
                    let mut claude_5h_reset_at: Option<i64> = None;
                    let mut claude_week_frac = 1.0f64;
                    let mut claude_week_reset = "7d 00h".to_string();
                    let mut claude_week_reset_at: Option<i64> = None;
                    let mut seen_claude_5h = false;
                    let mut seen_claude_week = false;

                    let mut gemini_5h_frac = 1.0f64;
                    let mut gemini_5h_reset = "4h 00m".to_string();
                    let mut gemini_5h_reset_at: Option<i64> = None;
                    let mut gemini_week_frac = 1.0f64;
                    let mut gemini_week_reset = "7d 00h".to_string();
                    let mut gemini_week_reset_at: Option<i64> = None;
                    let mut seen_gemini_5h = false;
                    let mut seen_gemini_week = false;

                    for group in data.groups {
                        let name = group.display_name.unwrap_or_default().to_lowercase();
                        let is_gemini = name.contains("gemini");

                        for bucket in group.buckets {
                            // In proto3 JSON, 0.0 is the default value and may be omitted while resetTime is present.
                            let frac = bucket.remaining_fraction.unwrap_or(0.0).clamp(0.0, 1.0);
                            let b_id = bucket.bucket_id.as_deref().unwrap_or("").to_lowercase();
                            let win = bucket.window.as_deref().unwrap_or("").to_lowercase();

                            let mut total_hours = 4;
                            let mut formatted_reset = "4h 00m".to_string();
                            let mut reset_at: Option<i64> = None;
                            if let Some(rt) = bucket.reset_time {
                                if let Ok(parsed_time) = DateTime::parse_from_rfc3339(&rt) {
                                    let utc_time = parsed_time.with_timezone(&Utc);
                                    reset_at = Some(utc_time.timestamp());
                                    let now = Utc::now();
                                    let dur = utc_time.signed_duration_since(now);
                                    let total_min = dur.num_minutes().max(0);
                                    total_hours = dur.num_hours().max(0);
                                    let days = total_hours / 24;
                                    let h = total_hours % 24;
                                    let m = total_min % 60;
                                    formatted_reset = if days > 0 {
                                        format!("{}d {:02}h", days, h)
                                    } else if h > 0 {
                                        format!("{}h {:02}m", h, m)
                                    } else {
                                        format!("{}m", m)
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
                                        gemini_week_reset_at = reset_at;
                                    } else if gemini_week_reset_at.is_none() {
                                        gemini_week_reset_at = reset_at;
                                    }
                                } else {
                                    seen_gemini_5h = true;
                                    if frac < gemini_5h_frac {
                                        gemini_5h_frac = frac;
                                        gemini_5h_reset = formatted_reset;
                                        gemini_5h_reset_at = reset_at;
                                    } else if gemini_5h_reset_at.is_none() {
                                        gemini_5h_reset_at = reset_at;
                                    }
                                }
                            } else {
                                if is_weekly {
                                    seen_claude_week = true;
                                    if frac < claude_week_frac {
                                        claude_week_frac = frac;
                                        claude_week_reset = formatted_reset;
                                        claude_week_reset_at = reset_at;
                                    } else if claude_week_reset_at.is_none() {
                                        claude_week_reset_at = reset_at;
                                    }
                                } else {
                                    seen_claude_5h = true;
                                    if frac < claude_5h_frac {
                                        claude_5h_frac = frac;
                                        claude_5h_reset = formatted_reset;
                                        claude_5h_reset_at = reset_at;
                                    } else if claude_5h_reset_at.is_none() {
                                        claude_5h_reset_at = reset_at;
                                    }
                                }
                            }
                        }
                    }

                    // Treat <= 1.5% (1% phantom remainder) as 0% exhausted so exhausted accounts
                    // are not routed into 429 quarantine loops.
                    let frac_to_pct = |f: f64| -> i32 {
                        if f <= 0.015 {
                            0
                        } else {
                            (f * 100.0).round() as i32
                        }
                    };

                    let c_pct = if seen_claude_5h {
                        frac_to_pct(claude_5h_frac)
                    } else if seen_claude_week {
                        frac_to_pct(claude_week_frac)
                    } else {
                        0
                    };
                    let c_week_pct = if seen_claude_week {
                        frac_to_pct(claude_week_frac)
                    } else {
                        c_pct
                    };
                    let g_pct = if seen_gemini_5h {
                        frac_to_pct(gemini_5h_frac)
                    } else if seen_gemini_week {
                        frac_to_pct(gemini_week_frac)
                    } else {
                        0
                    };
                    let g_week_pct = if seen_gemini_week {
                        frac_to_pct(gemini_week_frac)
                    } else {
                        g_pct
                    };
                    return Ok(DetailedQuotaInfo {
                        claude_percent: c_pct,
                        claude_reset: claude_5h_reset,
                        claude_reset_at: claude_5h_reset_at,
                        claude_weekly_percent: c_week_pct,
                        claude_weekly_reset: claude_week_reset,
                        claude_weekly_reset_at: claude_week_reset_at,
                        gemini_percent: g_pct,
                        gemini_reset: gemini_5h_reset,
                        gemini_reset_at: gemini_5h_reset_at,
                        gemini_weekly_percent: g_week_pct,
                        gemini_weekly_reset: gemini_week_reset,
                        gemini_weekly_reset_at: gemini_week_reset_at,
                    });
                }
            } else {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                if matches!(status.as_u16(), 401 | 403 | 429) || crate::proxy::server::is_non_retryable_auth_block(status, &body) {
                    return Err(format!("Upstream HTTP {}: {}", status.as_u16(), extract_clean_error_message(&body)));
                }
            }
        }
    }

    Err("Quota summary unavailable".to_string())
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
    let quota_summary = checked_quota_summary(client, access_token, user_agent_override).await?;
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
                        let mut min_reset_minutes: Option<i64> = None;
                        let mut nearest_reset = "4h 00m".to_string();
                        let mut catalog_entries: Vec<(String, OfficialModelMeta)> = Vec::new();

                        for (id, entry) in data.models {
                            // Register every catalog entry (including disabled/internal ones)
                            // so `labels.model_enum` and `generationConfig` can mirror the
                            // official client even before the user selects a model.
                            if let Some(enum_id) = entry.model.clone() {
                                catalog_entries.push((
                                    id.clone(),
                                    OfficialModelMeta {
                                        model_enum: enum_id,
                                        thinking_level: entry.thinking_level,
                                        max_output_tokens: entry.max_output_tokens,
                                    },
                                ));
                            }

                            let is_internal = entry.is_internal.unwrap_or(false)
                                || id.starts_with("chat_")
                                || id.starts_with("tab_");
                            if is_internal {
                                continue;
                            }

                            let (clean_id, was_disabled_in_id) =
                                if let Some(base) = id.strip_suffix("-disabled") {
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
                            let reset_time =
                                entry.quota_info.as_ref().and_then(|q| q.reset_time.clone());
                            let frac = if disabled {
                                0.0
                            } else {
                                quota_summary.model_fraction(
                                    provider == "gemini",
                                    entry.quota_info.as_ref().and_then(|q| q.remaining_fraction),
                                    reset_time.is_some(),
                                )
                            };

                            if !disabled && frac < min_fraction {
                                min_fraction = frac;
                            }
                            if let Some(rt) = &reset_time {
                                if let Ok(parsed_time) = DateTime::parse_from_rfc3339(rt) {
                                    let now = Utc::now();
                                    let dur =
                                        parsed_time.with_timezone(&Utc).signed_duration_since(now);
                                    let minutes = dur.num_minutes().max(0);
                                    if min_reset_minutes.is_none_or(|m| minutes < m) {
                                        min_reset_minutes = Some(minutes);
                                        let hours = minutes / 60;
                                        let rem_min = minutes % 60;
                                        nearest_reset = format!("{}h {:02}m", hours, rem_min);
                                    }
                                }
                            }

                            let notice = entry
                                .disabled_reason
                                .filter(|s| !s.is_empty())
                                .or_else(|| entry.tag_description.filter(|s| !s.is_empty()));

                            let is_image_gen = image_gen_set.contains(clean_id.as_str())
                                || is_image_generation_model(&clean_id);
                            let modality = if is_image_gen {
                                "image".to_string()
                            } else if web_search_set.contains(clean_id.as_str()) {
                                "search".to_string()
                            } else {
                                "chat".to_string()
                            };

                            let supports_thinking =
                                entry.supports_thinking.unwrap_or(!is_image_gen);

                            let sort_order = recommended_order
                                .get(&id)
                                .or_else(|| recommended_order.get(&clean_id))
                                .copied()
                                .unwrap_or(usize::MAX);
                            let is_recommended_agent = recommended_order.contains_key(&id)
                                || recommended_order.contains_key(&clean_id);

                            let raw_display =
                                entry.display_name.unwrap_or_else(|| clean_id.clone());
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
                                model_enum: entry.model.unwrap_or_default(),
                                thinking_level: entry.thinking_level,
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

                        // Keep the official enum/thinking-level/max-token snapshot in sync
                        // so outgoing envelopes use the same values as the real client.
                        if !catalog_entries.is_empty() {
                            set_official_model_catalog(catalog_entries);
                        }

                        if !account_models.is_empty() {
                            let mut quota_summary = quota_summary;
                            let has_active_claude = account_models
                                .iter()
                                .any(|m| !m.disabled && m.provider != "gemini" && m.remaining_fraction > 0.015);
                            let has_active_gemini = account_models
                                .iter()
                                .any(|m| !m.disabled && m.provider == "gemini" && m.remaining_fraction > 0.015);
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
                    last_err_detail = format!(
                        "Upstream HTTP {}: {}",
                        status.as_u16(),
                        extract_clean_error_message(&body)
                    );
                    if matches!(status.as_u16(), 401 | 403) || crate::proxy::server::is_non_retryable_auth_block(status, &body) {
                        break;
                    }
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
    let pid = project_id
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("aicode-consumers");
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

pub fn sanitize_gemini_schema(val: &mut Value) {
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
    let upstream_model = normalize_antigravity_upstream_model(target_model);
    let lower_target = target_model.to_lowercase();
    let is_image_request =
        is_image_generation_model(&lower_target) || is_image_generation_model(&upstream_model);
    let is_web_search_model =
        lower_target.contains("web-search") || lower_target.contains("google-search");
    let mut contents: Vec<Value> = Vec::new();
    let mut system_parts = Vec::new();

    let mut call_names = HashMap::new();
    for msg in &req.messages {
        if msg.role == "tool" {
            let call_id = msg.tool_call_id.clone().unwrap_or_default();
            let name = msg
                .name
                .clone()
                .or_else(|| call_names.get(call_id.as_str()).map(|s: &&str| s.to_string()))
                .or_else(|| get_tool_name_for_call_id(&call_id))
                .unwrap_or_else(|| "tool".to_string());
            let content_str = match &msg.content {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };

            if let Some((_sig, tool_name)) = get_thought_signature_and_name(&call_id) {
                // Official 2.38.0 emits the function response in its own `model`
                // role message with `response.output` (not `response.result`).
                contents.push(serde_json::json!({
                    "role": "model",
                    "parts": [{
                        "functionResponse": {
                            "id": call_id,
                            "name": tool_name,
                            "response": { "output": content_str }
                        }
                    }]
                }));
            } else {
                // No cached signature: keep the readable fallback, but as a normal
                // user-role text part so prompt semantics are preserved.
                contents.push(serde_json::json!({
                    "role": "user",
                    "parts": [{
                        "text": format!("[Tool result for {}: {}]", name, content_str)
                    }]
                }));
            }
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
                        if !id.is_empty() { call_names.insert(id, name); }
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
    if let Some(max_output_tok) = req.max_completion_tokens.or(req.max_tokens) {
        gen_config["maxOutputTokens"] = serde_json::json!(max_output_tok);
    }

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

    preserve_xhigh_level(&upstream_model, &mut gen_config);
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

    let pid = project_id
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("aicode-consumers");
    let prefix = if is_web_search_model {
        "search"
    } else {
        "agent"
    };
    let turn = inner_request
        .get("contents")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
                .count() as u32
        })
        .unwrap_or(1)
        .max(1);
    let (request_id, _) = build_official_request_id(prefix, None, None, turn);
    let request_type_opt: Option<&'static str> = if is_image_request {
        Some("image_gen")
    } else if is_web_search_model {
        Some("web_search")
    } else {
        configured_request_type_mode()
    };

    let mut payload = serde_json::json!({
        "project": pid,
        "requestId": request_id,
        "request": inner_request,
        "model": upstream_model,
        "userAgent": "antigravity",
    });
    if let Some(rt) = request_type_opt {
        payload["requestType"] = Value::String(rt.to_string());
    }
    align_official_envelope(&mut payload);
    payload
}

// The common effort enum maps both high and xhigh to High. Keep the catalog's
// numeric value for explicit xhigh variants in both chat adapters.
fn preserve_xhigh_level(model: &str, config: &mut Value) {
    if model.ends_with("-xhigh") && official_model_meta(model).is_some_and(|m| m.thinking_level == Some(100)) {
        config["thinkingConfig"] = thinking_config_for_level(100);
    }
}

pub fn build_antigravity_payload_from_claude(
    req: &Value,
    target_model: &str,
    project_id: Option<&str>,
    reasoning_effort: Option<ReasoningEffort>,
) -> Value {
    let upstream_model = normalize_antigravity_upstream_model(target_model);
    let lower_target = target_model.to_lowercase();
    let is_image_request =
        is_image_generation_model(&lower_target) || is_image_generation_model(&upstream_model);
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
                                    "id": tool_use_id,
                                    "name": tool_name,
                                    "response": { "output": result_content }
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
                // Official 2.38.0 carries functionResponse in a `model` role message.
                // Split mixed tool_result + text messages so functionResponse is always
                // emitted in a `model` turn, and merge adjacent same-role entries.
                let mut fr_parts = Vec::new();
                let mut other_parts = Vec::new();
                for p in parts {
                    if p.get("functionResponse").is_some() {
                        fr_parts.push(p);
                    } else {
                        other_parts.push(p);
                    }
                }
                let mut push_merged = |target_role: &str, new_parts: Vec<Value>| {
                    if new_parts.is_empty() {
                        return;
                    }
                    if let Some(last) = contents.last_mut() {
                        if last.get("role").and_then(|r| r.as_str()) == Some(target_role) {
                            if let Some(arr) = last.get_mut("parts").and_then(|p| p.as_array_mut()) {
                                arr.extend(new_parts);
                                return;
                            }
                        }
                    }
                    contents.push(serde_json::json!({
                        "role": target_role,
                        "parts": new_parts
                    }));
                };
                if !fr_parts.is_empty() {
                    push_merged("model", fr_parts);
                }
                if !other_parts.is_empty() {
                    let gemini_role = if role == "assistant" { "model" } else { "user" };
                    push_merged(gemini_role, other_parts);
                }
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

    preserve_xhigh_level(&upstream_model, &mut gen_config);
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

    let pid = project_id
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("aicode-consumers");
    let prefix = if is_web_search_model {
        "search"
    } else {
        "agent"
    };
    let turn = inner_request
        .get("contents")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
                .count() as u32
        })
        .unwrap_or(1)
        .max(1);
    let (request_id, _) = build_official_request_id(prefix, None, None, turn);
    let request_type_opt: Option<&'static str> = if is_image_request {
        Some("image_gen")
    } else if is_web_search_model {
        Some("web_search")
    } else {
        configured_request_type_mode()
    };

    let mut payload = serde_json::json!({
        "project": pid,
        "requestId": request_id,
        "request": inner_request,
        "model": upstream_model,
        "userAgent": "antigravity",
    });
    if let Some(rt) = request_type_opt {
        payload["requestType"] = Value::String(rt.to_string());
    }
    align_official_envelope(&mut payload);
    payload
}

