use crate::config::AppConfig;
use crate::proxy::fingerprint::apply_fingerprint;
use crate::proxy::stats::ProxyStats;
use crate::proxy::stream::StreamLoggingContext;
use axum::body::Body;
pub mod headers;
pub use headers::*;
pub mod openai_handler;
use openai_handler::chat_completions;
pub mod claude_handler;
use claude_handler::claude_messages;
pub mod diagnostics;
pub use diagnostics::*;
#[cfg(feature = "web-admin")]
pub mod admin_ui;
mod account_sync;
pub use account_sync::sync_account_quota_and_models;
pub mod images_handler;
use images_handler::images_generations;
pub mod responses_handler;
use responses_handler::responses_endpoint;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;
use tower_http::cors::CorsLayer;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<parking_lot::RwLock<AppConfig>>,
    pub stats: Arc<ProxyStats>,
    pub balancer: Arc<crate::proxy::balancer::LoadBalancer>,
    pub http_client: wreq::Client,
    pub cfg_version: Arc<std::sync::atomic::AtomicU64>,
    pub proxy_clients: Arc<parking_lot::RwLock<std::collections::HashMap<String, wreq::Client>>>,
}

pub fn resolve_tls_profile_idx(tls_profile: &str, _account_id: &str) -> usize {
    match tls_profile.trim().to_ascii_lowercase().as_str() {
        "chrome134" => 0,
        "chrome135" => 1,
        "chrome136" => 2,
        // Neutral non-browser BoringSSL profile by default to avoid browser JA3/H2 + non-browser UA conflicts
        _ => usize::MAX,
    }
}

impl AppState {
    pub fn get_client_for_account(
        &self,
        account: &crate::config::UpstreamAccount,
    ) -> Result<wreq::Client, wreq::Error> {
        let p_trim = account.proxy_url.as_deref().unwrap_or("").trim();
        let tls_profile = self.config.read().spoof_tls_profile.trim().to_string();
        let cache_key = format!("{}|{}|{}", account.id, p_trim, tls_profile);
        {
            let r = self.proxy_clients.read();
            if let Some(c) = r.get(&cache_key) {
                return Ok(c.clone());
            }
        }
        let profile_idx = resolve_tls_profile_idx(&tls_profile, &account.id);

        let client = build_gfe_wreq_client(profile_idx, account.proxy_url.as_deref())?;
        let mut cache = self.proxy_clients.write();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(cache_key, client.clone());
        Ok(client)
    }
}

pub(crate) fn proxy_client_error(state: &AppState) -> Response {
    let cfg = state.config.read();
    let message = format_amr_error_message("Invalid account proxy configuration", StatusCode::BAD_GATEWAY, &cfg.language, cfg.standardized_error_handling);
    (StatusCode::BAD_GATEWAY, Json(json!({"error": {"message": message, "type": "proxy_error", "code": 502}}))).into_response()
}

pub fn build_gfe_wreq_client(
    profile_idx: usize,
    proxy_url: Option<&str>,
) -> Result<wreq::Client, wreq::Error> {
    let mut builder = wreq::Client::builder()
        .tcp_nodelay(true)
        .connect_timeout(std::time::Duration::from_secs(10))
        .tcp_keepalive(Some(std::time::Duration::from_secs(30)))
        // Google GFE silently drops idle TCP connections after 20-30s
        .pool_idle_timeout(Some(std::time::Duration::from_secs(15)))
        .pool_max_idle_per_host(10)
        // Allow long thinking/reasoning streams (1h) while connect_timeout catches dead endpoints in 10s
        .timeout(std::time::Duration::from_secs(3600));

    match profile_idx {
        0 => builder = builder.emulation(wreq_util::Emulation::Chrome134),
        1 => builder = builder.emulation(wreq_util::Emulation::Chrome135),
        2 => builder = builder.emulation(wreq_util::Emulation::Chrome136),
        _ => {}
    }

    if let Some(p) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        builder = builder.proxy(wreq::Proxy::all(p)?);
    }
    builder.build()
}

fn refresh_singleflight_lock(account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<
        parking_lot::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    > = std::sync::OnceLock::new();
    let map = LOCKS.get_or_init(|| parking_lot::Mutex::new(std::collections::HashMap::new()));
    let mut guard = map.lock();
    if guard.len() >= 64 {
        guard.retain(|_, v| Arc::strong_count(v) > 1);
    }
    guard
        .entry(account_id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn configured_hub_user_agent(state: &AppState) -> String {
    let cfg = state.config.read();
    crate::proxy::antigravity::get_official_hub_user_agent_with_meta(
        Some(cfg.resolved_platform()),
        Some(&cfg.spoof_ide_version),
        Some(&cfg.spoof_arch),
    )
}

pub fn is_non_retryable_auth_block(status: StatusCode, body: &str) -> bool {
    if status != StatusCode::FORBIDDEN
        && status != StatusCode::SERVICE_UNAVAILABLE
        && status != StatusCode::UNAUTHORIZED
    {
        return false;
    }
    let upper = body.to_uppercase();
    upper.contains("VALIDATION_REQUIRED")
        || upper.contains("SUBSCRIPTION_REQUIRED")
        || upper.contains("ACCOUNT_DISABLED")
        || upper.contains("PERMISSION_DENIED")
        || upper.contains("TOS_VIOLATION")
        || upper.contains("TERMS OF SERVICE")
        || upper.contains("SERVICE HAS BEEN DISABLED")
        || upper.contains("SUBMIT AN APPEAL")
}

/// Immediately disables an account on fatal 401/403/ban responses across all endpoints,
/// clears its session pins, resets its health ladder, and persists the disabled state.
pub(crate) fn mark_account_auth_error(
    state: &AppState,
    account: &crate::config::UpstreamAccount,
    status: StatusCode,
    error_msg: &str,
) {
    log::warn!(
        "Upstream account auth failed / disabled for {}: {}",
        account.name,
        error_msg
    );
    let helpful_err = if account.refresh_token.is_none() {
        "Google OAuth access token (ya29...) has expired. Please Login via Browser to obtain a persistent session.".to_string()
    } else {
        format!("HTTP {}: {}", status.as_u16(), error_msg)
    };
    {
        let mut cfg = state.config.write();
        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == account.id) {
            acc.status = "ERROR".to_string();
            acc.is_active = false;
            acc.error_message = Some(helpful_err.clone());
        }
        if cfg.notify_on_errors {
            crate::notify_error_throttled(
                "AMR Account Error",
                &format!("Account {} disabled ({}): {}", account.name, status.as_u16(), helpful_err),
            );
        }
    }
    AppConfig::save_in_background(&state.config);
    state.balancer.clear_session_bindings(&account.id);
    state.balancer.reset_health(&account.id);
    state
        .cfg_version
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Marks matching model(s) on an account as 0% quota until `reset_secs` in `AppConfig`
/// so both the balancer and UI immediately reflect upstream quota exhaustion without
/// routing new automatic requests there before the expected reset time.
pub(crate) fn mark_model_quota_exhausted_in_config(
    state: &AppState,
    account_id: &str,
    target_model: Option<&str>,
    reset_secs: u64,
) {
    let reset_iso = (chrono::Utc::now() + chrono::Duration::seconds(reset_secs as i64))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut updated = false;
    {
        let mut cfg = state.config.write();
        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == account_id) {
            if let Some(m_id) = target_model {
                let canon = AppConfig::canonical_catalog_id(m_id);
                for am in &mut acc.available_models {
                    let am_canon = AppConfig::canonical_catalog_id(&am.id);
                    if am.id.eq_ignore_ascii_case(m_id) || am_canon.eq_ignore_ascii_case(&canon) {
                        am.remaining_fraction = 0.0;
                        am.reset_time = Some(reset_iso.clone());
                        updated = true;
                    }
                }
            }
            if updated {
                cfg.rebuild_models_from_accounts();
            }
        }
    }
    if updated {
        AppConfig::save_in_background(&state.config);
        state
            .cfg_version
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Unified upstream failure handler across OpenAI / Claude / Gemini / Images / Audio handlers.
/// Returns `true` if the failure was classified as an auth/credential block (`401`/`403`/`ToS`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_upstream_failure_and_lockout(
    state: &AppState,
    account: &crate::config::UpstreamAccount,
    target_model: Option<&str>,
    status: StatusCode,
    err_text: &str,
    error_msg: &str,
    initial_is_auth: bool,
    is_non_retryable_auth: bool,
    cooldown_429: bool,
    cooldown_secs: u64,
    cooldown_jitter: u8,
    auto_rotate_fp: bool,
) -> bool {
    let is_429 = status == StatusCode::TOO_MANY_REQUESTS;
    let mut is_auth_error = initial_is_auth;

    if is_429 && cooldown_429 {
        let retry_hint = crate::proxy::balancer::LoadBalancer::parse_retry_delay_secs(err_text);
        if crate::proxy::balancer::LoadBalancer::is_quota_exhaustion_body(err_text) {
            let lock_secs = retry_hint.unwrap_or_else(|| cooldown_secs.max(300));
            state.balancer.record_quota_exhausted(
                &account.id,
                target_model,
                lock_secs,
                Some(&format!("HTTP 429: {}", error_msg)),
            );
            mark_model_quota_exhausted_in_config(state, &account.id, target_model, lock_secs);
        } else {
            state.balancer.record_rate_limit_hit(
                &account.id,
                429,
                cooldown_secs,
                cooldown_jitter,
                Some(&format!("HTTP 429: {}", error_msg)),
                retry_hint,
            );
        }
        if auto_rotate_fp {
            {
                let mut cfg = state.config.write();
                if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == account.id) {
                    acc.device_profile = Some(crate::config::DeviceProfile::generate());
                }
            }
            AppConfig::save_in_background(&state.config);
        }
    } else if is_auth_error || is_non_retryable_auth {
        is_auth_error = true;
        state.balancer.clear_session_bindings(&account.id);
        state.balancer.update_failure_reason(
            &account.id,
            status.as_u16(),
            &format!("HTTP {}: Auth failed ({})", status.as_u16(), error_msg),
        );
    } else if status.is_server_error() {
        let parsed_hint = crate::proxy::balancer::LoadBalancer::parse_retry_delay_secs(err_text);
        let effective_hint = if status == StatusCode::SERVICE_UNAVAILABLE {
            Some(parsed_hint.unwrap_or(30).max(30))
        } else {
            parsed_hint
        };
        state.balancer.record_rate_limit_hit(
            &account.id,
            status.as_u16(),
            cooldown_secs,
            cooldown_jitter,
            Some(&format!("HTTP {}: {}", status.as_u16(), error_msg)),
            effective_hint,
        );
    }

    if is_auth_error
        || error_msg.contains("invalid_grant")
        || error_msg.contains("PERMISSION_DENIED")
    {
        mark_account_auth_error(state, account, status, error_msg);
    }

    is_auth_error
}

/// Parses either a direct JSON upstream response or a sequence of SSE `data:` chunks into a
/// single merged Antigravity `Value` so non-streaming mappers preserve all `parts`, `functionCall`s,
/// `thoughtSignature`s, and final `usageMetadata`.
pub(crate) fn lazy_pretty_json<T: serde::Serialize>(state: &AppState, val: &T) -> String {
    if state.stats.logging_enabled.load(std::sync::atomic::Ordering::Relaxed) {
        serde_json::to_string_pretty(val).unwrap_or_default()
    } else {
        String::new()
    }
}

pub(crate) fn merge_sse_or_json_response(body_text: &str) -> Value {
    if let Ok(direct_val) = serde_json::from_str::<Value>(body_text.trim()) {
        return direct_val;
    }
    let mut merged_parts: Vec<Value> = Vec::new();
    let mut last_actual: Option<Value> = None;
    for line in body_text.lines() {
        if let Some(data) = line.strip_prefix("data:").map(str::trim_start) {
            let trimmed = data.trim();
            if trimmed == "[DONE]" {
                break;
            }
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                let actual = val.get("response").unwrap_or(&val).clone();
                if let Some(parts) = actual
                    .get("candidates")
                    .and_then(|c| c.as_array())
                    .and_then(|c| c.first())
                    .and_then(|c| c.get("content"))
                    .and_then(|c| c.get("parts"))
                    .and_then(|p| p.as_array())
                {
                    merged_parts.extend(parts.iter().cloned());
                }
                last_actual = Some(actual);
            }
        }
    }
    if let Some(mut actual) = last_actual {
        if !merged_parts.is_empty() {
            if let Some(c0) = actual
                .get_mut("candidates")
                .and_then(|c| c.as_array_mut())
                .and_then(|c| c.first_mut())
            {
                c0["content"]["parts"] = Value::Array(merged_parts);
            }
        }
        return actual;
    }
    serde_json::json!({})
}

pub(crate) async fn refresh_account_token_and_save(
    state: &AppState,
    account: &crate::config::UpstreamAccount,
) -> Option<String> {
    let lock = refresh_singleflight_lock(&account.id);
    let _singleflight = lock.lock().await;

    // Check if another concurrent task already refreshed the token while we waited
    {
        let cfg = state.config.read();
        if let Some(current) = cfg.accounts.iter().find(|a| a.id == account.id) {
            if !current.api_key.is_empty() && current.api_key != account.api_key {
                return Some(current.api_key.clone());
            }
        }
    }

    let rt = account.refresh_token.as_deref()?;
    let client = state.get_client_for_account(account).ok()?;
    let ua = configured_hub_user_agent(state);
    let tok_res = crate::proxy::antigravity::refresh_token_with_ua(&client, rt, Some(&ua))
        .await
        .ok()?;
    let fresh_token = tok_res.access_token;
    {
        let mut cfg = state.config.write();
        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == account.id) {
            acc.api_key = fresh_token.clone();
            if tok_res.refresh_token.is_some() {
                acc.refresh_token = tok_res.refresh_token;
            }
            acc.status = "ACTIVE".to_string();
            acc.error_message = None;
        }
    }
    AppConfig::save_async(&state.config).await;
    state
        .cfg_version
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Some(fresh_token)
}

/// Sends an upstream request and, on HTTP 429, folds `systemInstruction` into `contents`
/// once to bypass upstream WAF rejections of third-party agent system prompts.
async fn post_upstream_with_waf_retry(
    client: &wreq::Client,
    endpoint_url: &str,
    headers: wreq::header::HeaderMap,
    payload_json: &mut Value,
    allow_waf_fold: bool,
) -> Result<wreq::Response, wreq::Error> {
    let resp = client
        .post(endpoint_url)
        .headers(headers.clone())
        .json(payload_json)
        .send()
        .await?;
    if allow_waf_fold
        && resp.status() == StatusCode::TOO_MANY_REQUESTS
        && !resp.headers().contains_key("retry-after")
        && crate::proxy::antigravity::fold_system_instruction_into_contents(payload_json)
    {
        let jitter_ms = 250 + (chrono::Utc::now().timestamp_subsec_millis() as u64 % 300);
        tokio::time::sleep(std::time::Duration::from_millis(jitter_ms)).await;
        log::info!(
            "[WAF-429] Folding systemInstruction into contents and retrying {} (after {}ms)",
            endpoint_url,
            jitter_ms
        );
        return client
            .post(endpoint_url)
            .headers(headers)
            .json(payload_json)
            .send()
            .await;
    }
    Ok(resp)
}

#[allow(clippy::too_many_arguments)]
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn run_with_optional_admin_log(
    state: &AppState,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().as_str().to_string();
    let is_mgmt = (path.starts_with("/admin/api/") || path.starts_with("/api/v1/"))
        && path != "/api/v1/health";
    if !is_mgmt || !state.config.read().log_web_admin_requests {
        return next.run(req).await;
    }
    let t0 = std::time::Instant::now();
    let resp = next.run(req).await;
    let status = resp.status().as_u16();
    let lat = t0.elapsed().as_millis() as u64;
    state.stats.record_detailed_request(
        &method,
        &path,
        "web-admin",
        status,
        0,
        lat,
        "WebAdmin",
        "-",
        "",
        "",
        "",
        None,
    );
    resp
}

async fn require_master_api_key(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path();
    if (path == "/" || path == "/admin" || path == "/admin/" || path.starts_with("/admin/api/"))
        && !state.config.read().web_admin_enabled
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if req.method() == axum::http::Method::OPTIONS
        || path == "/"
        || path == "/health"
        || path == "/health/"
        || path == "/api/v1/health"
        || path == "/assets/Unbounded.ttf"
        || path == "/assets/logo.png"
        || path == "/oauth/callback"
        || path == "/oauth/status"
        || path == "/admin"
        || path == "/admin/"
        || path == "/admin/api/login"
        || path == "/admin/api/logout"
    {
        return next.run(req).await;
    }

    let (expected_key, bound_host) = {
        let cfg = state.config.read();
        (
            cfg.master_api_key.trim().to_string(),
            cfg.host.trim().to_ascii_lowercase(),
        )
    };
    let is_mgmt = path.starts_with("/admin/api/") || path.starts_with("/api/v1/");
    if expected_key.is_empty() {
        let is_loopback = matches!(bound_host.as_str(), "127.0.0.1" | "::1" | "localhost" | "");
        if is_loopback && !is_mgmt {
            return next.run(req).await;
        }
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": {
                    "message": "AMR Master API Key is required when proxy is bound to a non-loopback address.",
                    "type": "authentication_error",
                    "code": "master_key_required"
                }
            })),
        )
            .into_response();
    }

    #[cfg(feature = "web-admin")]
    if is_mgmt && admin_ui::has_valid_session(req.headers(), &state.config.read()) {
        if !matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD)
            && !session_request_origin_matches(req.headers(), &state.config.read().base_url)
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        return run_with_optional_admin_log(&state, req, next).await;
    }

    let headers = req.headers();
    let mut provided_key: Option<&str> = None;

    if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        let trimmed = auth.trim();
        if let Some(bearer) = trimmed.strip_prefix("Bearer ").or_else(|| trimmed.strip_prefix("bearer ")) {
            provided_key = Some(bearer.trim());
        }
    }
    if provided_key.is_none() {
        if let Some(k) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
            provided_key = Some(k.trim());
        }
    }
    if provided_key.is_none() {
        if let Some(k) = headers.get("x-goog-api-key").and_then(|v| v.to_str().ok()) {
            provided_key = Some(k.trim());
        }
    }

    if let Some(k) = provided_key {
        if constant_time_eq(k.as_bytes(), expected_key.as_bytes()) {
            return run_with_optional_admin_log(&state, req, next).await;
        }
    }

    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": {
                "message": "Invalid or missing AMR Master API Key.",
                "type": "authentication_error",
                "code": "invalid_api_key"
            }
        })),
    )
        .into_response()
}

// Browser session cookies are also sent to same-site subdomains. Require an exact
// origin match for mutations when a browser supplies Origin.
#[cfg(feature = "web-admin")]
fn session_request_origin_matches(headers: &axum::http::HeaderMap, base_url: &str) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Some(origin) = origin.to_str().ok().and_then(|value| url::Url::parse(value).ok()) else {
        return false;
    };
    if !matches!(origin.scheme(), "http" | "https") || !origin.username().is_empty() || origin.password().is_some() {
        return false;
    }
    let expected = if base_url.trim().is_empty() {
        headers.get(header::HOST).and_then(|value| value.to_str().ok())
            .and_then(|host| url::Url::parse(&format!("{}://{}", origin.scheme(), host)).ok())
    } else {
        url::Url::parse(base_url.trim()).ok()
    };
    expected.is_some_and(|expected| origin.origin() == expected.origin())
}

fn is_allowed_local_origin(origin: &str) -> bool {
    const EXACT_PREFIXES: &[&str] = &[
        "http://localhost",
        "https://localhost",
        "http://127.0.0.1",
        "https://127.0.0.1",
        "http://[::1]",
        "https://[::1]",
        "tauri://localhost",
    ];
    EXACT_PREFIXES.iter().any(|&p| {
        origin == p || origin.strip_prefix(p).is_some_and(|rest| rest.starts_with(':'))
    })
}

fn is_allowed_origin(origin: &str, base_url: &str) -> bool {
    if is_allowed_local_origin(origin) {
        return true;
    }
    if let Ok(parsed_base) = url::Url::parse(base_url.trim()) {
        if let Ok(parsed_origin) = url::Url::parse(origin.trim()) {
            return parsed_base.scheme() == parsed_origin.scheme()
                && parsed_base.host_str() == parsed_origin.host_str()
                && parsed_base.port_or_known_default() == parsed_origin.port_or_known_default();
        }
    }
    false
}

fn base_path_from_url(base_url: &str) -> Option<String> {
    let parsed = url::Url::parse(base_url.trim()).ok()?;
    let trimmed = parsed.path().trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "/" {
        None
    } else if trimmed.starts_with('/') {
        Some(trimmed.to_string())
    } else {
        Some(format!("/{}", trimmed))
    }
}

pub fn create_proxy_router(state: AppState) -> Router {
    let base_url_for_cors = state.config.read().base_url.clone();
    let base_path = base_path_from_url(&base_url_for_cors);
    let cors_cfg = Arc::clone(&state.config);
    let inner = Router::new()
        .route("/health", get(health_check))
        .route("/health/", get(health_check))
        .route("/v1/models", get(list_models))
        .route("/v1/models/", get(list_models))
        .route("/models", get(list_models))
        .route("/models/", get(list_models))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/chat/completions/", post(chat_completions))
        .route("/chat/completions", post(chat_completions))
        .route("/chat/completions/", post(chat_completions))
        .route("/v1/responses", post(responses_endpoint))
        .route("/v1/responses/", post(responses_endpoint))
        .route("/responses", post(responses_endpoint))
        .route("/responses/", post(responses_endpoint))
        .route("/v1/images/generations", post(images_generations))
        .route("/v1/images/generations/", post(images_generations))
        .route("/images/generations", post(images_generations))
        .route("/images/generations/", post(images_generations))
        .route("/v1/messages", post(claude_messages))
        .route("/v1/messages/", post(claude_messages))
        .route("/v1/audio/transcriptions", post(crate::proxy::audio::handle_audio_transcriptions))
        .route("/v1/audio/transcriptions/", post(crate::proxy::audio::handle_audio_transcriptions))
        .route("/audio/transcriptions", post(crate::proxy::audio::handle_audio_transcriptions))
        .route("/audio/transcriptions/", post(crate::proxy::audio::handle_audio_transcriptions))
        // Model Context Protocol (MCP) Endpoints
        .route("/mcp", post(crate::proxy::mcp::mcp_handler))
        .route("/mcp/", post(crate::proxy::mcp::mcp_handler))
        .route("/v1/mcp", post(crate::proxy::mcp::mcp_handler))
        .route("/v1/mcp/", post(crate::proxy::mcp::mcp_handler))
        // Google Gemini Native Protocol Endpoints
        .route("/v1beta/models", get(list_gemini_models))
        .route("/v1beta/models/", get(list_gemini_models))
        .route("/v1beta/models/{*model_action}", post(gemini_content))
        .route(
            "/v1/dashboard/billing/subscription",
            get(billing_subscription),
        )
        .route(
            "/v1/dashboard/billing/subscription/",
            get(billing_subscription),
        )
        .route("/dashboard/billing/subscription", get(billing_subscription))
        .route(
            "/dashboard/billing/subscription/",
            get(billing_subscription),
        )
        .route("/v1/dashboard/billing/usage", get(billing_usage))
        .route("/v1/dashboard/billing/usage/", get(billing_usage))
        .route("/dashboard/billing/usage", get(billing_usage))
        .route("/dashboard/billing/usage/", get(billing_usage))
        .route("/v1/usage", get(billing_usage))
        .route("/v1/usage/", get(billing_usage))
        .route("/usage", get(billing_usage))
        .route("/usage/", get(billing_usage))
        .route("/api/v1/health", get(health_check))
        .route("/oauth/callback", get(oauth_callback))
        .route("/oauth/status", get(oauth_status));

    #[cfg(feature = "web-admin")]
    let inner = inner
        .route("/", get(admin_ui::admin_page))
        .route("/assets/Unbounded.ttf", get(admin_ui::asset_font_unbounded))
        .route("/assets/logo.png", get(admin_ui::asset_logo))
        .route("/admin", get(admin_ui::admin_page))
        .route("/admin/", get(|| async { axum::response::Redirect::temporary("../admin") }))
        .route("/admin/api/login", post(admin_ui::admin_login))
        .route("/admin/api/logout", post(admin_ui::admin_logout))
        .route("/admin/api/status", get(admin_ui::admin_status))
        .route("/admin/api/settings", post(admin_ui::admin_update_settings))
        .route("/admin/api/accounts/{id}/toggle", post(admin_ui::admin_toggle_account))
        .route("/admin/api/accounts/{id}/refresh", post(admin_ui::admin_refresh_account))
        .route("/admin/api/accounts/{id}/delete", post(admin_ui::admin_delete_account))
        .route("/admin/api/accounts/add", post(admin_ui::admin_add_account))
        .route("/admin/api/accounts/refresh-all", post(admin_ui::admin_refresh_all_accounts))
        .route("/admin/api/oauth/start", post(admin_ui::admin_oauth_start))
        .route("/admin/api/oauth/complete", post(admin_ui::admin_oauth_complete))
        .route("/admin/api/models/{id}/toggle", post(admin_ui::admin_toggle_model))
        .route("/admin/api/models/{id}/diagnose", post(admin_ui::admin_diagnose_model))
        .route("/admin/api/logs/{id}", get(admin_ui::admin_log_details))
        .route("/admin/api/logs/clear", post(admin_ui::admin_clear_logs))
        .route("/admin/api/stats/reset", post(admin_ui::admin_reset_stats))
        .route("/admin/api/check-updates", post(admin_ui::admin_check_updates))
        // Full Management & Stats REST API (/api/v1/*)
        .route("/api/v1/stats", get(admin_ui::admin_api_stats))
        .route("/api/v1/accounts", get(admin_ui::admin_api_accounts))
        .route("/api/v1/accounts/{id}/toggle", post(admin_ui::admin_toggle_account))
        .route("/api/v1/accounts/{id}/refresh", post(admin_ui::admin_refresh_account))
        .route("/api/v1/accounts/{id}", axum::routing::delete(admin_ui::admin_delete_account))
        .route("/api/v1/models", get(admin_ui::admin_api_models))
        .route("/api/v1/models/{id}/toggle", post(admin_ui::admin_toggle_model))
        .route("/api/v1/models/{id}/diagnose", post(admin_ui::admin_diagnose_model))
        .route("/api/v1/logs", get(admin_ui::admin_api_logs).delete(admin_ui::admin_clear_logs))
        .route("/api/v1/settings", get(admin_ui::admin_api_settings).patch(admin_ui::admin_update_settings));

    let inner = inner
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_master_api_key,
        ))
        .layer(
            CorsLayer::new()
                .allow_origin(tower_http::cors::AllowOrigin::predicate(move |origin, _| {
                    let base = cors_cfg.read().base_url.clone();
                    is_allowed_origin(origin.to_str().unwrap_or(""), &base)
                }))
                .allow_methods(tower_http::cors::Any)
                .allow_headers(tower_http::cors::Any),
        )
        .layer(axum::extract::DefaultBodyLimit::max(100 * 1024 * 1024))
        .with_state(state);

    if let Some(prefix) = base_path {
        Router::new()
            .nest(&prefix, inner.clone())
            .merge(inner)
    } else {
        inner
    }
}

/// Local-only router used for desktop OAuth while the proxy is stopped.
pub fn create_oauth_callback_router(state: AppState) -> Router {
    Router::new()
        .route("/oauth/callback", get(local_oauth_callback))
        .route("/oauth/status", get(oauth_status))
        .with_state(state)
}

async fn local_oauth_callback(
    State(state): State<AppState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    complete_oauth_callback(state, params, true).await
}

async fn oauth_callback(
    State(state): State<AppState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    complete_oauth_callback(state, params, false).await
}

#[derive(Clone)]
enum OAuthJobStatus {
    Pending,
    Done(String),
    Error(String),
}

fn oauth_jobs_map() -> &'static parking_lot::RwLock<std::collections::HashMap<String, OAuthJobStatus>> {
    static MAP: std::sync::OnceLock<parking_lot::RwLock<std::collections::HashMap<String, OAuthJobStatus>>> =
        std::sync::OnceLock::new();
    MAP.get_or_init(|| parking_lot::RwLock::new(std::collections::HashMap::new()))
}

async fn oauth_status(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(st) = params.get("state").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Json(json!({"status": "error", "error": "Missing state"})).into_response();
    };
    let job = oauth_jobs_map().read().get(st).cloned();
    match job {
        Some(OAuthJobStatus::Pending) => Json(json!({"status": "pending"})).into_response(),
        Some(OAuthJobStatus::Done(email)) => Json(json!({"status": "done", "email": email})).into_response(),
        Some(OAuthJobStatus::Error(err)) => Json(json!({"status": "error", "error": err})).into_response(),
        None => {
            if crate::proxy::antigravity::is_oauth_state_recently_completed(st) {
                Json(json!({"status": "done", "email": ""})).into_response()
            } else {
                Json(json!({"status": "error", "error": "Unknown or expired OAuth state"})).into_response()
            }
        }
    }
}

async fn complete_oauth_callback(
    state: AppState,
    params: std::collections::HashMap<String, String>,
    local: bool,
) -> Response {
    let (port, base_url) = {
        let cfg = state.config.read();
        (cfg.port, cfg.base_url.trim().trim_end_matches('/').to_string())
    };
    let redirect_uri = if !local && !base_url.is_empty() {
        format!("{}/oauth/callback", base_url)
    } else {
        format!("http://127.0.0.1:{}/oauth/callback", port)
    };

    let Some(oauth_state) = params.get("state").filter(|s| !s.trim().is_empty()).cloned() else {
        return (
            StatusCode::BAD_REQUEST,
            axum::response::Html(
                "<!DOCTYPE html><html><body style='background:#09090b;color:#f87171;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh'><h2>OAuth Error: missing state parameter</h2></body></html>".to_string()
            ),
        )
            .into_response();
    };
    if !crate::proxy::antigravity::consume_oauth_state(&oauth_state) {
        if crate::proxy::antigravity::is_oauth_state_recently_completed(&oauth_state) {
            return axum::response::Html(
                "<!DOCTYPE html><html><body style='background:#09090b;color:#4ade80;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh'><h2>Account Already Connected — you can close this tab</h2></body></html>".to_string()
            ).into_response();
        }
        return (
            StatusCode::BAD_REQUEST,
            axum::response::Html(
                "<!DOCTYPE html><html><body style='background:#09090b;color:#f87171;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh'><h2>OAuth Error: invalid or expired state</h2></body></html>".to_string()
            ),
        )
            .into_response();
    }

    let Some(code) = params.get("code").filter(|c| !c.trim().is_empty()).cloned() else {
        return (
            StatusCode::BAD_REQUEST,
            axum::response::Html(
                "<!DOCTYPE html><html><body style='background:#09090b;color:#f87171;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh'><h2>OAuth Error: missing authorization code</h2></body></html>".to_string()
            ),
        )
            .into_response();
    };

    {
        let mut jobs = oauth_jobs_map().write();
        if jobs.len() > 128 {
            jobs.retain(|_, status| matches!(status, OAuthJobStatus::Pending));
            if jobs.len() > 256 {
                jobs.clear();
            }
        }
        jobs.insert(oauth_state.clone(), OAuthJobStatus::Pending);
    }

    let state_bg = state.clone();
    let oauth_state_bg = oauth_state.clone();
    tokio::spawn(async move {
        let ua = configured_hub_user_agent(&state_bg);
        let tls_profile = state_bg.config.read().spoof_tls_profile.clone();
        let oauth_client = wreq::Client::builder()
            .tcp_nodelay(true)
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| {
                build_gfe_wreq_client(resolve_tls_profile_idx(&tls_profile, "oauth"), None)
                    .unwrap_or_else(|_| state_bg.http_client.clone())
            });

        let token_resp = match crate::proxy::antigravity::exchange_code_with_ua(
            &oauth_client,
            &code,
            &redirect_uri,
            Some(&ua),
        )
        .await
        {
            Ok(t) => t,
            Err(e) => {
                log::warn!("OAuth exchange error: {}", e);
                oauth_jobs_map()
                    .write()
                    .insert(oauth_state_bg, OAuthJobStatus::Error(e));
                return;
            }
        };

        let access_token = token_resp.access_token;
        let refresh_token_opt = token_resp.refresh_token;
        let jwt_email = token_resp
            .id_token
            .as_deref()
            .and_then(crate::proxy::antigravity::extract_email_from_jwt);

        let (email, (project_id_opt, tier_opt)) = if let Some(e) = jwt_email {
            let pt = crate::proxy::antigravity::fetch_project_and_optional_tier_with_ua(
                &oauth_client,
                &access_token,
                Some(&ua),
            )
            .await;
            (e, pt)
        } else {
            let (u_res, pt) = tokio::join!(
                crate::proxy::antigravity::fetch_user_info_with_ua(
                    &oauth_client,
                    &access_token,
                    Some(&ua),
                ),
                crate::proxy::antigravity::fetch_project_and_optional_tier_with_ua(
                    &oauth_client,
                    &access_token,
                    Some(&ua),
                )
            );
            let e = u_res
                .map(|i| i.email)
                .unwrap_or_else(|_| "antigravity.user@gmail.com".to_string());
            (e, pt)
        };

        let (acc_models, models, quota_used, quota_limit, quota_reset, detailed_quota) =
            match crate::proxy::antigravity::fetch_account_models_and_quota_with_ua(
                &oauth_client,
                &access_token,
                project_id_opt.as_deref(),
                Some(&ua),
            )
            .await
            {
                Ok(res) => (res.0, Some(res.1), res.2, res.3, res.4, res.5),
                Err(_) => {
                    let det = crate::proxy::antigravity::fetch_user_quota_summary_with_ua(
                        &oauth_client,
                        &access_token,
                        Some(&ua),
                    )
                    .await;
                    (Vec::new(), None, 0, 100_000, "in 4h 00m".to_string(), det)
                }
            };
        let tier = crate::proxy::antigravity::refine_tier_from_models(
            tier_opt.as_deref().unwrap_or("UNKNOWN"),
            &acc_models,
            detailed_quota.claude_percent,
        );

        {
            let mut cfg = state_bg.config.write();
            if let Some(existing) = cfg.accounts.iter_mut().find(|a| a.name == email) {
                existing.api_key = access_token;
                if refresh_token_opt.is_some() {
                    existing.refresh_token = refresh_token_opt;
                }
                if project_id_opt.is_some() {
                    existing.project_id = project_id_opt;
                }
                if tier != "UNKNOWN" {
                    existing.tier = tier.clone();
                }
                existing.available_models = acc_models;
                existing.quota_used = quota_used;
                existing.quota_limit = quota_limit;
                existing.quota_reset = quota_reset;
                existing.claude_percent = detailed_quota.claude_percent;
                existing.claude_reset = detailed_quota.claude_reset;
                existing.claude_weekly_percent = detailed_quota.claude_weekly_percent;
                existing.claude_weekly_reset = detailed_quota.claude_weekly_reset;
                existing.gemini_percent = detailed_quota.gemini_percent;
                existing.gemini_reset = detailed_quota.gemini_reset;
                existing.gemini_weekly_percent = detailed_quota.gemini_weekly_percent;
                existing.gemini_weekly_reset = detailed_quota.gemini_weekly_reset;
                existing.status = "ACTIVE".to_string();
                existing.error_message = None;
                existing.is_active = true;
                existing.auto_disabled_by_quota_reserve = false;
                cfg.active_account_id = Some(existing.id.clone());
            } else {
                let new_id = format!("acc-{}", uuid::Uuid::new_v4().simple());
                cfg.accounts.push(crate::config::UpstreamAccount {
                    id: new_id.clone(),
                    name: email.clone(),
                    provider: "antigravity".to_string(),
                    base_url: "https://api.anthropic.com".to_string(),
                    api_key: access_token,
                    refresh_token: refresh_token_opt,
                    project_id: project_id_opt,
                    fingerprint: "Google Antigravity Client (1.107.0)".to_string(),
                    tier: tier.clone(),
                    quota_used,
                    quota_limit,
                    quota_reset,
                    claude_percent: detailed_quota.claude_percent,
                    claude_reset: detailed_quota.claude_reset,
                    claude_weekly_percent: detailed_quota.claude_weekly_percent,
                    claude_weekly_reset: detailed_quota.claude_weekly_reset,
                    gemini_percent: detailed_quota.gemini_percent,
                    gemini_reset: detailed_quota.gemini_reset,
                    gemini_weekly_percent: detailed_quota.gemini_weekly_percent,
                    gemini_weekly_reset: detailed_quota.gemini_weekly_reset,
                    status: "ACTIVE".to_string(),
                    error_message: None,
                    is_active: true,
                    added_at: Some(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    ),
                    device_profile: Some(crate::config::DeviceProfile::generate()),
                    proxy_url: None,
                    available_models: acc_models,
                    auto_disabled_by_quota_reserve: false,
                });
                cfg.active_account_id = Some(new_id.clone());
            }
            if !cfg.accounts.iter().all(|a| a.available_models.is_empty()) {
                cfg.rebuild_models_from_accounts();
            } else if let Some(m) = models {
                cfg.models = m;
            }
        }
        crate::config::AppConfig::save_async(&state_bg.config).await;
        state_bg
            .cfg_version
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        crate::proxy::antigravity::mark_oauth_state_completed(&oauth_state_bg);
        oauth_jobs_map()
            .write()
            .insert(oauth_state_bg, OAuthJobStatus::Done(email.clone()));

        let synced_account_id = state_bg
            .config
            .read()
            .accounts
            .iter()
            .find(|a| a.name == email)
            .map(|a| a.id.clone());
        if let Some(acc_id) = synced_account_id {
            let _ = run_account_health_check(&state_bg, &acc_id).await;
        }
    });

    axum::response::Html(format!(
        r#"<!DOCTYPE html>
<html>
<head>
    <meta charset="utf-8">
    <title>AMR — Connecting Account</title>
    <style>
        body {{ background: #09090b; color: #fafafa; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; display: flex; align-items: center; justify-content: center; height: 100vh; margin: 0; }}
        .card {{ background: #18181b; border: 1px solid #27272a; border-radius: 10px; padding: 32px; max-width: 440px; width: 90%; text-align: center; }}
        .spinner {{ width: 32px; height: 32px; border: 3px solid #27272a; border-top-color: #4ade80; border-radius: 50%; margin: 0 auto 14px auto; animation: spin 0.7s linear infinite; }}
        @keyframes spin {{ to {{ transform: rotate(360deg); }} }}
        h2 {{ color: #fafafa; margin: 0 0 10px 0; font-size: 20px; }}
        h2.ok {{ color: #4ade80; }}
        h2.err {{ color: #f87171; }}
        p {{ color: #a1a1aa; font-size: 13px; line-height: 1.5; margin: 6px 0; }}
        .badge {{ display: inline-block; background: #27272a; color: #fafafa; padding: 4px 10px; border-radius: 4px; font-size: 12px; font-weight: 700; margin-top: 12px; }}
        .hidden {{ display: none; }}
    </style>
</head>
<body>
    <div class="card">
        <div id="spin" class="spinner"></div>
        <h2 id="title">Connecting Account...</h2>
        <p id="desc">Finalizing OAuth session and syncing account with AMR.</p>
        <p id="sub" class="hidden"></p>
        <div class="badge">AMR v{}</div>
    </div>
    <script>
        const st = {};
        async function poll() {{
            try {{
                const r = await fetch('/oauth/status?state=' + encodeURIComponent(st));
                const d = await r.json();
                if (d.status === 'done') {{
                    document.getElementById('spin').classList.add('hidden');
                    const t = document.getElementById('title');
                    t.textContent = 'Account Connected';
                    t.className = 'ok';
                    document.getElementById('desc').innerHTML = d.email ? ('Authorized as <strong>' + d.email.replace(/[<>&"]/g, '') + '</strong>') : 'Account successfully added.';
                    const sub = document.getElementById('sub');
                    sub.textContent = 'You can close this tab and return to the application.';
                    sub.classList.remove('hidden');
                    document.title = 'AMR — Account Connected';
                    return;
                }}
                if (d.status === 'error') {{
                    document.getElementById('spin').classList.add('hidden');
                    const t = document.getElementById('title');
                    t.textContent = 'OAuth Failed';
                    t.className = 'err';
                    document.getElementById('desc').textContent = d.error || 'Failed to connect account.';
                    document.title = 'AMR — OAuth Failed';
                    return;
                }}
            }} catch (_) {{}}
            setTimeout(poll, 150);
        }}
        poll();
    </script>
</body>
</html>"#,
        env!("CARGO_PKG_VERSION"),
        serde_json::to_string(&oauth_state).unwrap_or_else(|_| "\"\"".to_string())
    ))
    .into_response()
}

async fn health_check() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({"status": "ok", "service": "AMR", "version": env!("CARGO_PKG_VERSION")})),
    )
}

async fn billing_subscription(State(state): State<AppState>) -> Response {
    if !state.config.read().enable_billing_emulation {
        return StatusCode::NOT_FOUND.into_response();
    }

    let hard_limit = 1000.0f64;
    let resp = json!({
        "object": "billing_subscription",
        "has_payment_method": true,
        "canceled": false,
        "currency": "USD",
        "access_until": 1893456000,
        "soft_limit": 800.0,
        "hard_limit": hard_limit,
        "system_hard_limit": hard_limit,
        "soft_limit_usd": 800.0,
        "hard_limit_usd": hard_limit,
        "system_hard_limit_usd": hard_limit,
        "plan": {
            "title": "AMR Enterprise Unlimited",
            "id": "enterprise"
        },
        "account_name": "AMR User"
    });

    Json(resp).into_response()
}

async fn billing_usage(State(state): State<AppState>) -> Response {
    if !state.config.read().enable_billing_emulation {
        return StatusCode::NOT_FOUND.into_response();
    }

    let total_tokens = state
        .stats
        .total_tokens
        .load(std::sync::atomic::Ordering::Relaxed);
    let total_cost_cents = ((total_tokens as f64 / 1_000_000.0) * 50.0).round() as u64;

    let resp = json!({
        "object": "list",
        "total_usage": total_cost_cents,
        "total_tokens": total_tokens,
        "daily_costs": []
    });

    Json(resp).into_response()
}

async fn list_models(State(state): State<AppState>) -> impl IntoResponse {
    let models = state.config.read().get_broadcast_models();
    Json(json!({
        "object": "list",
        "data": models
    }))
}

async fn list_gemini_models(State(state): State<AppState>) -> impl IntoResponse {
    let cfg = state.config.read();
    let gemini_list = crate::proxy::mappers::gemini::build_gemini_models_list(&cfg);
    Json(gemini_list)
}

async fn gemini_content(
    State(state): State<AppState>,
    axum::extract::Path(model_action): axum::extract::Path<String>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let start_time = Instant::now();

    // Parse model_action: e.g. "gemini-3.8-flash:generateContent", ":streamGenerateContent", or ":countTokens"
    let clean_path = model_action.trim_start_matches('/');
    let (raw_model, is_stream, is_count_tokens) = if let Some(idx) = clean_path.find(':') {
        let (m, action) = clean_path.split_at(idx);
        let action_clean = action.trim_start_matches(':');
        (
            m.to_string(),
            action_clean.contains("stream"),
            action_clean.eq_ignore_ascii_case("countTokens"),
        )
    } else {
        (clean_path.to_string(), false, false)
    };

    let requested_model = raw_model.trim_start_matches("models/").to_string();

    if is_count_tokens {
        let est = (payload.to_string().chars().count() as u64).div_ceil(4).max(1);
        return Json(json!({ "totalTokens": est })).into_response();
    }

    if !state.config.read().is_model_enabled(&requested_model) {
        let (lang, standardized, raw) = {
            let c = state.config.read();
            (
                c.language.clone(),
                c.standardized_error_handling,
                model_rejection_message(&c, &requested_model),
            )
        };
        let msg = format_amr_error_message(&raw, StatusCode::FORBIDDEN, &lang, standardized);
        state.stats.record_detailed_request(
            "POST",
            &format!("/v1beta/{}", clean_path),
            &requested_model,
            403,
            0,
            0,
            "Dispatcher",
            "",
            "",
            &payload.to_string(),
            &msg,
            Some(&msg),
        );
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": {
                    "code": 403,
                    "message": msg,
                    "status": "PERMISSION_DENIED"
                }
            })),
        )
            .into_response();
    }

    let header_session = headers
        .get("x-session-id")
        .or_else(|| headers.get("session-id"))
        .or_else(|| headers.get("conversation-id"))
        .and_then(|h| h.to_str().ok());

    let session_id = format!("gemini-{}", header_session.unwrap_or("default"));

    let (
        platform_str,
        ide_ver,
        lock_prod,
        cooldown_429,
        cooldown_secs,
        cooldown_jitter,
        auto_rotate_fp,
        failover_enabled,
        max_accounts,
        max_concurrent,
        pacing_ms,
        spoof_arch,
        waf_fold_retry,
    ) = {
        let cfg = state.config.read();
        (
            cfg.resolved_platform(),
            cfg.spoof_ide_version.clone(),
            cfg.lock_production_endpoints,
            cfg.cooldown_on_429,
            cfg.cooldown_duration_secs,
            cfg.cooldown_jitter_percent,
            cfg.auto_rotate_fp_on_limit,
            cfg.failover_on_429,
            cfg.accounts.len(),
            cfg.max_concurrent_per_account,
            cfg.request_pacing_ms,
            cfg.spoof_arch.clone(),
            cfg.waf_429_fold_retry,
        )
    };

    let max_attempts = if failover_enabled {
        max_accounts.clamp(1, 8)
    } else {
        1
    };
    let mut excluded_ids: Vec<String> = Vec::new();
    let mut last_status = StatusCode::BAD_GATEWAY;
    let mut last_err = "No response from upstream".to_string();

    for attempt in 0..max_attempts {
        let selected_account = {
            let cfg = state.config.read();
            state.balancer.select_account_excluding(
                &cfg,
                &requested_model,
                Some(&session_id),
                &excluded_ids,
            )
        };

        let account = match selected_account {
            Ok(acc) if !acc.api_key.is_empty() => acc,
            Ok(_) => {
                let err_msg = "Active upstream account has empty API token in AMR.";
                state.stats.record_detailed_request(
                    "POST",
                    &format!("/v1beta/{}", clean_path),
                    &requested_model,
                    502,
                    0,
                    0,
                    "Dispatcher",
                    "",
                    "",
                    &payload.to_string(),
                    err_msg,
                    Some(err_msg),
                );
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({
                        "error": {
                            "code": 502,
                            "message": err_msg,
                            "status": "UNAVAILABLE"
                        }
                    })),
                )
                    .into_response();
            }
            Err(e) => {
                if attempt > 0 {
                    break;
                }
                let status = match e {
                    crate::proxy::balancer::RoutingError::NoAccounts => {
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                    crate::proxy::balancer::RoutingError::ModelNotAvailable { .. } => {
                        StatusCode::NOT_FOUND
                    }
                    _ => StatusCode::TOO_MANY_REQUESTS,
                };
                let (lang, standardized) = {
                    let c = state.config.read();
                    (c.language.clone(), c.standardized_error_handling)
                };
                let raw = format!("{}", e);
                let msg = format_amr_error_message(&raw, status, &lang, standardized);
                state.stats.record_detailed_request(
                    "POST",
                    &format!("/v1beta/{}", clean_path),
                    &requested_model,
                    status.as_u16(),
                    0,
                    0,
                    "Dispatcher",
                    "",
                    "",
                    &payload.to_string(),
                    &msg,
                    Some(&msg),
                );
                return (
                    status,
                    Json(json!({
                        "error": {
                            "code": status.as_u16(),
                            "message": msg,
                            "status": match status {
                                StatusCode::SERVICE_UNAVAILABLE => "UNAVAILABLE",
                                StatusCode::NOT_FOUND => "NOT_FOUND",
                                _ => "RESOURCE_EXHAUSTED",
                            }
                        }
                    })),
                )
                    .into_response();
            }
        };
        excluded_ids.push(account.id.clone());

        let (target_model, _) =
            crate::proxy::router::resolve_model_with_effort(&requested_model, &account, None);

        let _slot_guard = state
            .balancer
            .acquire_account_slot(&account.id, max_concurrent, pacing_ms)
            .await;

        let mut payload_json = crate::proxy::mappers::gemini::build_antigravity_from_gemini(
            &payload,
            &target_model,
            account.project_id.as_deref(),
        );

        let client = match state.get_client_for_account(&account) {
            Ok(client) => client,
            Err(_) => return proxy_client_error(&state),
        };

        let is_chat = !crate::proxy::antigravity::is_image_generation_model(&target_model)
            && target_model != "web-search";
        let use_stream_endpoint = is_stream || is_chat;
        let endpoints: &[&str] = if use_stream_endpoint {
            if lock_prod {
                &crate::proxy::antigravity::STREAM_ENDPOINTS[..1]
            } else {
                &crate::proxy::antigravity::STREAM_ENDPOINTS[..]
            }
        } else if lock_prod {
            &crate::proxy::antigravity::GENERATE_ENDPOINTS[..1]
        } else {
            &crate::proxy::antigravity::GENERATE_ENDPOINTS[..]
        };

        let mut req_token = account.api_key.clone();
        let mut res_opt = None;
        let mut hit_429 = false;
        let mut hit_auth = false;
        let mut hit_server_or_net = false;

        for &endpoint_url in endpoints {
            let mut headers_to_use = if use_stream_endpoint {
                build_upstream_headers(
                    &req_token,
                    platform_str,
                    &ide_ver,
                    &spoof_arch,
                    &target_model,
                )
            } else {
                build_upstream_headers_json(
                    &req_token,
                    platform_str,
                    &ide_ver,
                    &spoof_arch,
                    &target_model,
                )
            };
            apply_user_project_header(&mut headers_to_use, account.project_id.as_deref());
            crate::proxy::antigravity::bind_request_id_to_session(&mut payload_json, &account.id);

            match post_upstream_with_waf_retry(
                &client,
                endpoint_url,
                headers_to_use,
                &mut payload_json,
                waf_fold_retry,
            )
            .await
            {
                Ok(res) => {
                    let s = res.status();
                    if s.is_success() {
                        res_opt = Some(res);
                        break;
                    } else if s == StatusCode::TOO_MANY_REQUESTS {
                        let err_body = res.text().await.unwrap_or_default();
                        let clean =
                            crate::proxy::antigravity::extract_clean_error_message(&err_body);
                        last_status = StatusCode::TOO_MANY_REQUESTS;
                        last_err = format!("HTTP 429: {}", clean);
                        hit_429 = true;
                        record_upstream_failure_and_lockout(
                            &state,
                            &account,
                            Some(&target_model),
                            StatusCode::TOO_MANY_REQUESTS,
                            &err_body,
                            &clean,
                            false,
                            false,
                            cooldown_429,
                            cooldown_secs,
                            cooldown_jitter,
                            auto_rotate_fp,
                        );
                        break;
                    } else if s == StatusCode::UNAUTHORIZED || s == StatusCode::FORBIDDEN {
                        state.balancer.clear_probing(&account.id);
                        let mut pre_err_body: Option<String> = None;
                        if s == StatusCode::FORBIDDEN {
                            let err_body = res.text().await.unwrap_or_default();
                            if is_non_retryable_auth_block(s, &err_body) {
                                last_status = s;
                                last_err = format!("HTTP {}: {}", s.as_u16(), err_body);
                                hit_auth = true;
                                let clean = crate::proxy::antigravity::extract_clean_error_message(&err_body);
                                mark_account_auth_error(&state, &account, s, &clean);
                                break;
                            }
                            pre_err_body = Some(err_body);
                        }
                        if account.refresh_token.is_some() {
                            if let Some(fresh) = refresh_account_token_and_save(&state, &account).await {
                                req_token = fresh;

                                let mut retry_headers = if use_stream_endpoint {
                                    build_upstream_headers(
                                        &req_token,
                                        platform_str,
                                        &ide_ver,
                                        &spoof_arch,
                                        &target_model,
                                    )
                                } else {
                                    build_upstream_headers_json(
                                        &req_token,
                                        platform_str,
                                        &ide_ver,
                                        &spoof_arch,
                                        &target_model,
                                    )
                                };
                                apply_user_project_header(&mut retry_headers, account.project_id.as_deref());

                                match client
                                    .post(endpoint_url)
                                    .headers(retry_headers)
                                    .json(&payload_json)
                                    .send()
                                    .await
                                {
                                    Ok(retry_res) => {
                                        let rs = retry_res.status();
                                        if rs.is_success() {
                                            res_opt = Some(retry_res);
                                            break;
                                        }
                                        let err_b = retry_res.text().await.unwrap_or_default();
                                        last_status = rs;
                                        last_err = format!("HTTP {}: {}", rs.as_u16(), err_b);
                                        if rs == StatusCode::TOO_MANY_REQUESTS {
                                            hit_429 = true;
                                            let clean = crate::proxy::antigravity::extract_clean_error_message(&err_b);
                                            record_upstream_failure_and_lockout(
                                                &state,
                                                &account,
                                                Some(&target_model),
                                                rs,
                                                &err_b,
                                                &clean,
                                                false,
                                                false,
                                                cooldown_429,
                                                cooldown_secs,
                                                cooldown_jitter,
                                                auto_rotate_fp,
                                            );
                                            break;
                                        } else if rs == StatusCode::UNAUTHORIZED
                                            || rs == StatusCode::FORBIDDEN
                                        {
                                            hit_auth = true;
                                            let clean = crate::proxy::antigravity::extract_clean_error_message(&err_b);
                                            mark_account_auth_error(&state, &account, rs, &clean);
                                            break;
                                        } else if rs.is_server_error() {
                                            hit_server_or_net = true;
                                            state.balancer.record_rate_limit_hit(
                                                &account.id,
                                                rs.as_u16(),
                                                cooldown_secs,
                                                cooldown_jitter,
                                                Some(&last_err),
                                                None,
                                            );
                                        }
                                    }
                                    Err(e) => {
                                        hit_server_or_net = true;
                                        last_status = StatusCode::BAD_GATEWAY;
                                        last_err = format!("Network error on retry: {}", e);
                                    }
                                }
                            } else {
                                last_status = s;
                                last_err = match pre_err_body {
                                    Some(b) if !b.is_empty() => format!("HTTP {}: {}", s.as_u16(), b),
                                    _ => format!("HTTP {}: Authentication failed (token refresh failed)", s.as_u16()),
                                };
                                hit_auth = true;
                                let clean = crate::proxy::antigravity::extract_clean_error_message(&last_err);
                                mark_account_auth_error(&state, &account, s, &clean);
                                break;
                            }
                        } else {
                            last_status = s;
                            last_err = match pre_err_body {
                                Some(b) if !b.is_empty() => format!("HTTP {}: {}", s.as_u16(), b),
                                _ => format!("HTTP {}: Authentication failed", s.as_u16()),
                            };
                            hit_auth = true;
                            let clean = crate::proxy::antigravity::extract_clean_error_message(&last_err);
                            mark_account_auth_error(&state, &account, s, &clean);
                            break;
                        }
                    } else {
                        state.balancer.clear_probing(&account.id);
                        let err_body = res.text().await.unwrap_or_default();
                        last_status = s;
                        last_err = format!("HTTP {}: {}", s.as_u16(), err_body);
                        if is_non_retryable_auth_block(s, &err_body) {
                            hit_auth = true;
                            let clean = crate::proxy::antigravity::extract_clean_error_message(&err_body);
                            mark_account_auth_error(&state, &account, s, &clean);
                            break;
                        } else if s == StatusCode::UNAUTHORIZED || s == StatusCode::FORBIDDEN {
                            hit_auth = true;
                            break;
                        } else if s.is_server_error() {
                            hit_server_or_net = true;
                            let parsed_hint =
                                crate::proxy::balancer::LoadBalancer::parse_retry_delay_secs(&err_body);
                            let effective_hint = if s == StatusCode::SERVICE_UNAVAILABLE {
                                Some(parsed_hint.unwrap_or(30).max(30))
                            } else {
                                parsed_hint
                            };
                            state.balancer.record_rate_limit_hit(
                                &account.id,
                                s.as_u16(),
                                cooldown_secs,
                                cooldown_jitter,
                                Some(&last_err),
                                effective_hint,
                            );
                            break;
                        }
                    }
                }
                Err(e) => {
                    state.balancer.clear_probing(&account.id);
                    hit_server_or_net = true;
                    last_err = format!("Network error: {}", e);
                }
            }
        }

        if let Some(res) = res_opt {
            state.balancer.record_success(&account.id);

            if is_stream {
                let _stream_id = format!("gemini_{}", uuid::Uuid::new_v4().simple());
                let log_ctx = StreamLoggingContext {
                    stats: state.stats.clone(),
                    method: "POST",
                    path: "/v1beta/models (stream)",
                    model: requested_model.clone(),
                    account_name: account.name.clone(),
                    reasoning_effort: "default".to_string(),
                    request_headers: "Content-Type: application/json; Accept: text/event-stream"
                        .to_string(),
                    request_body: lazy_pretty_json(&state, &payload),
                    start_time,
                };

                let mapped_stream = crate::proxy::stream::pass_through_stream(
                    Box::pin(res.bytes_stream()),
                    Some(log_ctx),
                );

                let resp = Response::builder()
                    .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                    .header(header::CACHE_CONTROL, "no-cache, no-transform")
                    .header(header::CONNECTION, "keep-alive")
                    .body(Body::from_stream(crate::proxy::stream::attach_slot_guard(
                        mapped_stream,
                        _slot_guard,
                    )))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                return resp;
            } else {
                let body_text = res.text().await.unwrap_or_default();
                let lat = start_time.elapsed().as_millis() as u64;

                let merged = merge_sse_or_json_response(&body_text);
                let parsed_json = if merged.as_object().is_none_or(|m| m.is_empty()) {
                    None
                } else {
                    Some(merged)
                };

                let (in_tok, out_tok, think_tok, cached_tok) = parsed_json
                    .as_ref()
                    .and_then(|v| v.get("response").unwrap_or(v).get("usageMetadata"))
                    .map(|u| {
                        (
                            u.get("promptTokenCount").and_then(|x| x.as_u64()).unwrap_or(0),
                            u.get("candidatesTokenCount").and_then(|x| x.as_u64()).unwrap_or(0),
                            u.get("thoughtsTokenCount").and_then(|x| x.as_u64()).unwrap_or(0),
                            u.get("cachedContentTokenCount").and_then(|x| x.as_u64()).unwrap_or(0),
                        )
                    })
                    .unwrap_or((0, 0, 0, 0));

                if let Some(val) = parsed_json {
                    state.stats.record_detailed_request_full(
                        "POST",
                        "/v1beta/models:generateContent",
                        &requested_model,
                        200,
                        in_tok.saturating_add(out_tok).saturating_add(think_tok),
                        in_tok,
                        out_tok,
                        cached_tok,
                        lat,
                        &account.name,
                        "",
                        "",
                        "",
                        "",
                        None,
                    );
                    let actual = val.get("response").unwrap_or(&val);
                    return Json(actual.clone()).into_response();
                } else {
                    let (lang, standardized) = {
                        let c = state.config.read();
                        (c.language.clone(), c.standardized_error_handling)
                    };
                    let err_msg = format_amr_error_message(
                        "Empty or invalid JSON response from upstream Gemini endpoint",
                        StatusCode::BAD_GATEWAY,
                        &lang,
                        standardized,
                    );
                    state.stats.record_detailed_request(
                        "POST",
                        "/v1beta/models:generateContent",
                        &requested_model,
                        502,
                        0,
                        lat,
                        &account.name,
                        "",
                        "",
                        "",
                        &body_text,
                        Some(&err_msg),
                    );
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({ "error": { "code": 502, "message": err_msg, "status": "BAD_GATEWAY" } })),
                    )
                        .into_response();
                }
            }
        }

        if (hit_429 || hit_auth || hit_server_or_net) && failover_enabled {
            continue;
        }
        break;
    }

    let (lang, standardized) = {
        let c = state.config.read();
        (c.language.clone(), c.standardized_error_handling)
    };
    let formatted_msg = format_amr_error_message(&last_err, last_status, &lang, standardized);

    (
        last_status,
        Json(json!({
            "error": {
                "code": last_status.as_u16(),
                "message": formatted_msg,
                "status": if last_status == StatusCode::TOO_MANY_REQUESTS { "RESOURCE_EXHAUSTED" } else { "UNAVAILABLE" }
            }
        })),
    ).into_response()
}

pub fn configured_ua_for_config(cfg: &AppConfig) -> String {
    crate::proxy::antigravity::get_official_hub_user_agent_with_meta(
        Some(cfg.resolved_platform()),
        Some(&cfg.spoof_ide_version),
        Some(&cfg.spoof_arch),
    )
}

