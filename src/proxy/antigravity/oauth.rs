use super::{
    fetch_user_quota_summary_with_ua, get_google_client_id, get_google_client_secret,
    get_official_hub_user_agent, GOOGLE_AUTH_URL, GOOGLE_TOKEN_URL, GOOGLE_USERINFO_URL,
    LOAD_PROJECT_ENDPOINTS,
};
use serde::Deserialize;
use std::sync::OnceLock;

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

static OAUTH_STATES: OnceLock<
    parking_lot::Mutex<std::collections::VecDeque<(String, std::time::Instant)>>,
> = OnceLock::new();
const OAUTH_STATE_TTL_SECS: u64 = 600;

pub fn generate_oauth_state() -> String {
    let state = uuid::Uuid::new_v4().simple().to_string();
    let now = std::time::Instant::now();
    let q = OAUTH_STATES
        .get_or_init(|| parking_lot::Mutex::new(std::collections::VecDeque::new()));
    let mut guard = q.lock();
    guard.retain(|(_, created)| now.duration_since(*created).as_secs() < OAUTH_STATE_TTL_SECS);
    while guard.len() >= 32 {
        guard.pop_front();
    }
    guard.push_back((state.clone(), now));
    state
}

static COMPLETED_OAUTH_STATES: OnceLock<
    parking_lot::Mutex<std::collections::VecDeque<(String, std::time::Instant)>>,
> = OnceLock::new();

pub fn consume_oauth_state(state: &str) -> bool {
    let now = std::time::Instant::now();
    let q = OAUTH_STATES
        .get_or_init(|| parking_lot::Mutex::new(std::collections::VecDeque::new()));
    let mut guard = q.lock();
    guard.retain(|(_, created)| now.duration_since(*created).as_secs() < OAUTH_STATE_TTL_SECS);
    if let Some(pos) = guard.iter().position(|(s, _)| s == state) {
        guard.remove(pos);
        true
    } else {
        false
    }
}

pub fn mark_oauth_state_completed(state: &str) {
    let now = std::time::Instant::now();
    let q = COMPLETED_OAUTH_STATES
        .get_or_init(|| parking_lot::Mutex::new(std::collections::VecDeque::new()));
    let mut guard = q.lock();
    guard.retain(|(_, created)| now.duration_since(*created).as_secs() < OAUTH_STATE_TTL_SECS);
    while guard.len() >= 32 {
        guard.pop_front();
    }
    if !guard.iter().any(|(s, _)| s == state) {
        guard.push_back((state.to_string(), now));
    }
}

pub fn is_oauth_state_recently_completed(state: &str) -> bool {
    let now = std::time::Instant::now();
    let q = COMPLETED_OAUTH_STATES
        .get_or_init(|| parking_lot::Mutex::new(std::collections::VecDeque::new()));
    let mut guard = q.lock();
    guard.retain(|(_, created)| now.duration_since(*created).as_secs() < OAUTH_STATE_TTL_SECS);
    guard.iter().any(|(s, _)| s == state)
}

pub fn get_oauth_authorization_url(port: u16) -> String {
    let redirect_uri = format!("http://127.0.0.1:{}/oauth/callback", port);
    get_oauth_authorization_url_with_redirect(&redirect_uri)
}

pub fn get_oauth_authorization_url_with_redirect(redirect_uri: &str) -> String {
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
        url_encode(redirect_uri),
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

/// Classifies an account tier (`"FREE"`, `"PLUS"`, `"PRO"`, or `"PRO PROMO"`) from `loadCodeAssist` tier metadata.
pub fn classify_tier_from_info(
    paid_id: Option<&str>,
    paid_name: Option<&str>,
    current_id: Option<&str>,
    current_name: Option<&str>,
) -> String {
    fn is_promo_or_trial(s: &str) -> bool {
        let lower = s.to_lowercase();
        lower.contains("trial") || lower.contains("promo")
    }

    fn is_plus_tier(s: &str) -> bool {
        let lower = s.to_lowercase();
        lower.contains("g1-plus") || lower == "plus" || lower.contains("ai plus")
    }

    fn classify_pair(id: Option<&str>, name: Option<&str>) -> Option<String> {
        let parts: Vec<&str> = [id, name]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            return None;
        }
        if parts.iter().any(|s| is_promo_or_trial(s)) {
            return Some("PRO PROMO".to_string());
        }
        if parts.iter().any(|s| is_plus_tier(s)) {
            return Some("PLUS".to_string());
        }
        if parts.iter().any(|s| s.to_lowercase().contains("free")) {
            return Some("FREE".to_string());
        }
        Some("PRO".to_string())
    }

    let paid = classify_pair(paid_id, paid_name);
    let current = classify_pair(current_id, current_name);
    if paid.as_deref() != Some("PLUS") && current.as_deref() == Some("PRO PROMO") {
        return "PRO PROMO".to_string();
    }
    match paid {
        Some(tier) if tier != "FREE" => return tier,
        _ => {}
    }
    match current {
        Some(tier) if tier != "FREE" => return tier,
        _ => {}
    }
    "FREE".to_string()
}

/// Refines an account tier using fetched model catalog and Claude quota.
/// Trial/promo plans (e.g. Jio, Google AI Pro · Trial) omit Paid Pro Claude models.
pub fn refine_tier_from_models(
    tier: &str,
    models: &[crate::config::AccountModelStatus],
    claude_percent: i32,
) -> String {
    if tier.eq_ignore_ascii_case("PLUS") {
        return "PLUS".to_string();
    }
    if tier.eq_ignore_ascii_case("PRO PROMO") {
        return "PRO PROMO".to_string();
    }
    if claude_percent > 0 {
        return "PRO".to_string();
    }
    if tier == "PRO"
        && !models.is_empty()
        && !models
            .iter()
            .any(|m| m.id.to_lowercase().contains("claude"))
    {
        return "PRO PROMO".to_string();
    }
    tier.to_string()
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
    let (project_id, tier) = fetch_project_and_optional_tier_with_ua(client, access_token, user_agent_override).await;
    (project_id, tier.unwrap_or_else(|| "FREE".to_string()))
}

/// Returns no tier when upstream did not supply enough information to determine it.
pub async fn fetch_project_and_optional_tier_with_ua(
    client: &wreq::Client,
    access_token: &str,
    user_agent_override: Option<&str>,
) -> (Option<String>, Option<String>) {
    // Official 2.38.0 `loadCodeAssist` body: only `ideType` is set.
    let meta = serde_json::json!({
        "metadata": { "ideType": "ANTIGRAVITY" }
    });

    let mut project_id: Option<String> = None;
    let mut tier = "FREE".to_string();
    let mut loaded = false;
    let mut tier_metadata_present = false;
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
                    tier_metadata_present = [
                        data.paid_tier.as_ref().and_then(|t| t.id.as_deref()),
                        data.paid_tier.as_ref().and_then(|t| t.name.as_deref()),
                        data.current_tier.as_ref().and_then(|t| t.id.as_deref()),
                        data.current_tier.as_ref().and_then(|t| t.name.as_deref()),
                    ].into_iter().flatten().any(|value| !value.trim().is_empty());
                    tier = classify_tier_from_info(
                        data.paid_tier.as_ref().and_then(|t| t.id.as_deref()),
                        data.paid_tier.as_ref().and_then(|t| t.name.as_deref()),
                        data.current_tier.as_ref().and_then(|t| t.id.as_deref()),
                        data.current_tier.as_ref().and_then(|t| t.name.as_deref()),
                    );
                    loaded = true;
                    break;
                }
            }
        }
    }

    if !loaded || project_id.is_none() {
        log::warn!("loadCodeAssist did not return cloudaicompanionProject");
    }

    // Claude quota can identify PRO when metadata says FREE, but must not overwrite an explicit trial or PLUS tier.
    let quota_summary = fetch_user_quota_summary_with_ua(client, access_token, Some(&ua)).await;
    if quota_summary.claude_percent > 0 && !tier.eq_ignore_ascii_case("PLUS") && !tier.eq_ignore_ascii_case("PRO PROMO") {
        tier = "PRO".to_string();
    }

    let tier_known = tier_metadata_present || quota_summary.claude_percent > 0;
    (project_id, tier_known.then_some(tier))
}

