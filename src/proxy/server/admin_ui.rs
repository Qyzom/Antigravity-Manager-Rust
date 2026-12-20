use super::{configured_hub_user_agent, sync_account_quota_and_models, AppState};
use crate::config::{AppConfig, CacheAffinityMode, DeviceProfile, RoutingStrategy, UpstreamAccount};
use axum::{
    extract::{ConnectInfo, Path, Query, State},
    Extension,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    Json,
};
use parking_lot::RwLock;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const SESSION_TTL: Duration = Duration::from_secs(24 * 3600);
const MAX_SESSIONS: usize = 128;
const LOGIN_WINDOW: Duration = Duration::from_secs(60);
const MAX_LOGIN_ATTEMPTS: u32 = 10;
const MAX_LOGIN_SOURCES: usize = 4096;

fn admin_html() -> &'static str {
    static HTML: OnceLock<String> = OnceLock::new();
    HTML.get_or_init(|| {
        let pages = concat!(
            include_str!("web_ui/pages/dashboard.html"),
            "\n",
            include_str!("web_ui/pages/accounts.html"),
            "\n",
            include_str!("web_ui/pages/models.html"),
            "\n",
            include_str!("web_ui/pages/proxy.html"),
            "\n",
            include_str!("web_ui/pages/spoofing.html"),
            "\n",
            include_str!("web_ui/pages/logs.html"),
            "\n",
            include_str!("web_ui/pages/stats.html"),
            "\n",
            include_str!("web_ui/pages/docs.html"),
            "\n",
            include_str!("web_ui/pages/settings.html"),
        );
        include_str!("web_ui/shell.html")
            .replace("/*CSS*/", include_str!("web_ui/styles.css"))
            .replace("/*PAGES*/", pages)
            .replace("/*JS*/", include_str!("web_ui/app.js"))
    })
}

struct AdminSession {
    expires: Instant,
    credentials: String,
}

static ADMIN_SESSIONS: OnceLock<RwLock<HashMap<String, AdminSession>>> = OnceLock::new();

fn sessions_map() -> &'static RwLock<HashMap<String, AdminSession>> {
    ADMIN_SESSIONS.get_or_init(|| RwLock::new(HashMap::new()))
}

fn allow_login_attempt(ip: std::net::IpAddr) -> bool {
    static ATTEMPTS: OnceLock<RwLock<HashMap<std::net::IpAddr, (Instant, u32)>>> = OnceLock::new();
    let mut attempts = ATTEMPTS.get_or_init(|| RwLock::new(HashMap::new())).write();
    let now = Instant::now();
    attempts.retain(|_, (started, _)| now.duration_since(*started) < LOGIN_WINDOW);
    if attempts.len() >= MAX_LOGIN_SOURCES && !attempts.contains_key(&ip) {
        return false;
    }
    let entry = attempts.entry(ip).or_insert((now, 0));
    if entry.1 >= MAX_LOGIN_ATTEMPTS {
        return false;
    }
    entry.1 += 1;
    true
}

fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    if let Some(tok) = headers.get("x-amr-session").and_then(|v| v.to_str().ok()) {
        let t = tok.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            let trimmed = part.trim();
            if let Some(val) = trimmed.strip_prefix("amr_session=") {
                let t = val.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

pub fn has_valid_session(headers: &HeaderMap, cfg: &AppConfig) -> bool {
    let Some(token) = extract_session_token(headers) else {
        return false;
    };
    let now = Instant::now();
    let map = sessions_map().read();
    map.get(&token)
        .is_some_and(|session| session.expires > now && session.credentials == cfg.admin_session_fingerprint())
}

fn create_session(cfg: &AppConfig) -> String {
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let now = Instant::now();
    let mut map = sessions_map().write();
    map.retain(|_, session| session.expires > now);
    if map.len() >= MAX_SESSIONS {
        if let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, session)| session.expires)
            .map(|(k, _)| k.clone())
        {
            map.remove(&oldest_key);
        }
    }
    map.insert(token.clone(), AdminSession { expires: now + SESSION_TTL, credentials: cfg.admin_session_fingerprint() });
    token
}

pub(super) async fn admin_page(State(state): State<AppState>) -> Response {
    if !state.config.read().web_admin_enabled {
        return (
            StatusCode::NOT_FOUND,
            "Web Admin UI is disabled. Set web_admin_enabled=true or AMR_WEB_ADMIN=true.",
        )
            .into_response();
    }
    let mut resp = Html(admin_html()).into_response();
    let hdrs = resp.headers_mut();
    hdrs.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'",
        ),
    );
    hdrs.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    hdrs.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("DENY"),
    );
    hdrs.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, max-age=0"),
    );
    resp
}

#[derive(Debug, Deserialize)]
pub(super) struct LoginRequest {
    pub password: String,
}

pub(super) async fn admin_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    Json(body): Json<LoginRequest>,
) -> Response {
    // Do not trust forwarding headers: a reverse proxy is responsible for
    // per-client rate limiting when multiple clients share its address.
    let ip = peer.map(|Extension(ConnectInfo(addr))| addr.ip())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    if !allow_login_attempt(ip) {
        return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": "Too many login attempts. Try again later."}))).into_response();
    }
    let token = {
        let cfg = state.config.read();
        if !cfg.web_admin_enabled {
            return StatusCode::NOT_FOUND.into_response();
        }
        if cfg.master_api_key.trim().is_empty() {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "Configure a non-empty Master API Key before using Web Admin"})),
            ).into_response();
        }
        if cfg.admin_password_hash.trim().is_empty() || !cfg.verify_admin_password(&body.password) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "Invalid credentials"})),
            ).into_response();
        }
        create_session(&cfg)
    };
    let is_https = {
        let cfg = state.config.read();
        cfg.base_url.trim().to_ascii_lowercase().starts_with("https://")
    } || headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"));
    let secure_attr = if is_https { "; Secure" } else { "" };
    let cookie = format!(
        "amr_session={}; Path=/; HttpOnly; SameSite=Strict{}; Max-Age={}",
        token,
        secure_attr,
        SESSION_TTL.as_secs()
    );
    let mut resp = Json(json!({"ok": true})).into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

pub(super) async fn admin_logout(headers: HeaderMap) -> Response {
    if let Some(token) = extract_session_token(&headers) {
        sessions_map().write().remove(&token);
    }
    let mut resp = Json(json!({"ok": true})).into_response();
    if let Ok(hv) = HeaderValue::from_str(
        "amr_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
    ) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

fn settings_snapshot(cfg: &AppConfig) -> Value {
        let mut value = json!({
            "language": cfg.language,
            "base_url": cfg.base_url,
            "request_type_mode": cfg.request_type_mode,
            "routing_strategy_index": cfg.routing_strategy.to_index(),
            "cache_affinity_mode_index": cfg.cache_affinity_mode.to_index(),
            "failover_on_429": cfg.failover_on_429,
            "quota_protection_threshold": cfg.quota_protection_threshold,
            "request_timeout_secs": cfg.request_timeout_secs,
            "heartbeat_interval_secs": cfg.heartbeat_interval_secs,
            "group_reasoning_clones": cfg.group_reasoning_clones,
            "show_experimental_models": cfg.show_experimental_models,
            "hide_unavailable_models": cfg.hide_unavailable_models,
            "mcp_enabled": cfg.mcp_enabled,
            "standardized_error_handling": cfg.standardized_error_handling,
            "enable_billing_emulation": cfg.enable_billing_emulation,
        });
        if let Some(m) = value.as_object_mut() {
            m.insert("lock_production_endpoints".into(), json!(cfg.lock_production_endpoints));
            m.insert("cooldown_on_429".into(), json!(cfg.cooldown_on_429));
            m.insert("cooldown_duration_secs".into(), json!(cfg.cooldown_duration_secs));
            m.insert("cooldown_jitter_percent".into(), json!(cfg.cooldown_jitter_percent));
            m.insert("spoof_platform".into(), json!(cfg.spoof_platform));
            m.insert("spoof_ide_version".into(), json!(cfg.spoof_ide_version));
            m.insert("spoof_arch".into(), json!(cfg.spoof_arch));
            m.insert("spoof_tls_profile".into(), json!(cfg.spoof_tls_profile));
            m.insert("auto_rotate_fp_on_limit".into(), json!(cfg.auto_rotate_fp_on_limit));
            m.insert("max_concurrent_per_account".into(), json!(cfg.max_concurrent_per_account));
            m.insert("request_pacing_ms".into(), json!(cfg.request_pacing_ms));
            m.insert("spoof_sanitize_client_markers".into(), json!(cfg.spoof_sanitize_client_markers));
            m.insert("waf_429_fold_retry".into(), json!(cfg.waf_429_fold_retry));
            m.insert("spoof_anthropic_beta".into(), json!(cfg.spoof_anthropic_beta));
            m.insert("spoof_claude_max_tokens".into(), json!(cfg.spoof_claude_max_tokens));
            m.insert("spoof_session_id_fnv".into(), json!(cfg.spoof_session_id_fnv));
            m.insert("spoof_thinking_signature".into(), json!(cfg.spoof_thinking_signature));
            m.insert("spoof_strip_billing_markers".into(), json!(cfg.spoof_strip_billing_markers));
            m.insert("spoof_sanitize_prompt_contents".into(), json!(cfg.spoof_sanitize_prompt_contents));
            m.insert("spoof_sanitizer_replacement".into(), json!(cfg.spoof_sanitizer_replacement));
            m.insert("spoof_custom_sanitizer_markers".into(), json!(cfg.spoof_custom_sanitizer_markers));
            m.insert("spoof_hub_cl".into(), json!(cfg.spoof_hub_cl));
            m.insert("spoof_datacollection_opt_in".into(), json!(cfg.spoof_datacollection_opt_in));
            m.insert("spoof_custom_user_agent".into(), json!(cfg.spoof_custom_user_agent));
            m.insert("spoof_inject_official_labels".into(), json!(cfg.spoof_inject_official_labels));
            m.insert("spoof_sanitize_tool_schemas".into(), json!(cfg.spoof_sanitize_tool_schemas));
            m.insert("spoof_max_images_per_request".into(), json!(cfg.spoof_max_images_per_request));
            m.insert("thinking_off_to_low".into(), json!(cfg.thinking_off_to_low));
            m.insert("quota_show_hundredths".into(), json!(cfg.quota_show_hundredths));
            m.insert("quota_view_mode".into(), json!(cfg.quota_view_mode));
            m.insert("hide_sidebar_brand".into(), json!(cfg.hide_sidebar_brand));
            m.insert("show_logs_tab".into(), json!(cfg.show_logs_tab));
            m.insert("show_stats_tab".into(), json!(cfg.show_stats_tab));
            m.insert("dash_show_metrics".into(), json!(cfg.dash_show_metrics));
            m.insert("dash_show_claude_quota".into(), json!(cfg.dash_show_claude_quota));
            m.insert("dash_show_gemini_quota".into(), json!(cfg.dash_show_gemini_quota));
            m.insert("dash_show_nearest_reset".into(), json!(cfg.dash_show_nearest_reset));
            m.insert("log_web_admin_requests".into(), json!(cfg.log_web_admin_requests));
            m.insert("request_type_mode".into(), json!(cfg.request_type_mode));
            m.insert("default_reasoning_mode".into(), json!(cfg.default_reasoning_mode));
            m.insert("mcp_search_max_results".into(), json!(cfg.mcp_search_max_results));
            m.insert("notify_on_errors".into(), json!(cfg.notify_on_errors));
            m.insert("notify_on_updates".into(), json!(cfg.notify_on_updates));
            m.insert("notify_on_low_quota".into(), json!(cfg.notify_on_low_quota));
            m.insert("notify_quota_threshold".into(), json!(cfg.notify_quota_threshold));
            m.insert("notify_quota_scope".into(), json!(cfg.notify_quota_scope));
            m.insert("active_account_refresh_mins".into(), json!(cfg.active_account_refresh_mins));
            m.insert("pool_account_refresh_mins".into(), json!(cfg.pool_account_refresh_mins));
            m.insert("cadence_jitter_percent".into(), json!(cfg.cadence_jitter_percent));
            m.insert("animate_ui_numbers".into(), json!(cfg.animate_ui_numbers));
            m.insert("auto_quota_reserve_enabled".into(), json!(cfg.auto_quota_reserve_enabled));
            m.insert("max_log_entries".into(), json!(cfg.max_log_entries));
        }
        value
}

#[derive(Debug, Deserialize)]
pub(super) struct StatusQuery {
    pub range: Option<i32>,
}

pub(super) async fn admin_status(
    State(state): State<AppState>,
    Query(q): Query<StatusQuery>,
) -> Response {
    let cfg = state.config.read().clone();
    if !cfg.web_admin_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }

    let range_idx = q.range.unwrap_or(0).clamp(0, 3);
    let (all_reqs, _, _) = state.stats.get_metrics();
    let (_, _, _, balancer_hit_rate, _) = state.balancer.get_metrics();
    let rs = state.stats.get_stats_for_range(range_idx, balancer_hit_rate);
    let mem_str = crate::sys_metrics::get_process_memory_string();

    let effective_base_url = if !cfg.base_url.trim().is_empty() {
        cfg.base_url.trim().trim_end_matches('/').to_string()
    } else {
        let host_disp = if cfg.host == "0.0.0.0" || cfg.host == "::" {
            "127.0.0.1"
        } else {
            cfg.host.as_str()
        };
        format!("http://{}:{}", host_disp, cfg.port)
    };

    let accounts: Vec<Value> = cfg
        .accounts
        .iter()
        .map(|a| {
            let is_active_sel = cfg.active_account_id.as_deref() == Some(a.id.as_str());
            let (h_stage, _, rem_opt) = state.balancer.get_health_status(&a.id);
            let live_status = if !a.is_active || a.status == "ERROR" || a.status == "DISABLED" {
                a.status.clone()
            } else {
                match h_stage {
                    crate::proxy::balancer::HealthStage::Healthy => a.status.clone(),
                    crate::proxy::balancer::HealthStage::SoftPause => {
                        format!("PAUSE ({}s)", rem_opt.unwrap_or(3))
                    }
                    crate::proxy::balancer::HealthStage::Backoff => {
                        format!("BACKOFF ({}s)", rem_opt.unwrap_or(15))
                    }
                    crate::proxy::balancer::HealthStage::Cooldown => {
                        format!("COOLDOWN ({}s)", rem_opt.unwrap_or(60))
                    }
                    crate::proxy::balancer::HealthStage::Quarantine => {
                        format!("QUARANTINE ({}s)", rem_opt.unwrap_or(300))
                    }
                    crate::proxy::balancer::HealthStage::Probing => "PROBING (1 TRY)".to_string(),
                }
            };
            json!({
                "id": a.id,
                "name": a.name,
                "provider": a.provider,
                "tier": a.tier,
                "status": live_status,
                "raw_status": a.status,
                "cooldown_remaining_secs": rem_opt.unwrap_or(0),
                "proxy_url": a.proxy_url,
                "is_active": a.is_active,
                "is_selected": is_active_sel,
                "claude_percent": a.claude_percent,
                "claude_reset": a.claude_reset,
                "claude_weekly_percent": a.claude_weekly_percent,
                "claude_weekly_reset": a.claude_weekly_reset,
                "gemini_percent": a.gemini_percent,
                "gemini_reset": a.gemini_reset,
                "gemini_weekly_percent": a.gemini_weekly_percent,
                "gemini_weekly_reset": a.gemini_weekly_reset,
                "error_message": a.error_message,
                "models_count": a.available_models.len(),
            })
        })
        .collect();

    let models: Vec<Value> = cfg
        .models
        .iter()
        .filter(|m| cfg.is_model_visible_in_catalog(m))
        .map(|m| {
            let mut breakdown = Vec::new();
            for acc in &cfg.accounts {
                if let Some(am) = acc.available_models.iter().find(|am| {
                    let clean = am.id.strip_suffix("-disabled").unwrap_or(&am.id);
                    let (base, _) = AppConfig::strip_effort_suffix(clean);
                    am.id == m.id || clean == m.id || (cfg.group_reasoning_clones && base == m.id)
                }) {
                    let st = if !acc.is_active {
                        "disabled".to_string()
                    } else if am.disabled || am.remaining_fraction <= 0.0 {
                        "0% (exhausted)".to_string()
                    } else {
                        format!("{}% quota", (am.remaining_fraction * 100.0).round() as i32)
                    };
                    breakdown.push(format!("{}: {}", acc.name, st));
                }
            }
            json!({
                "id": m.id,
                "display_name": m.display_name,
                "provider": m.provider,
                "tier": m.tier,
                "is_enabled": m.is_enabled,
                "supports_thinking": m.supports_thinking,
                "availability_status": m.availability_status,
                "quota_percent": m.quota_percent,
                "notice": m.notice,
                "available_accounts_count": m.available_accounts_count,
                "accounts_breakdown": breakdown.join("\n"),
                "max_tokens": m.max_tokens,
                "max_output_tokens": m.max_output_tokens,
            })
        })
        .collect();

    let max_logs = cfg.max_log_entries.max(50);
    let logs_ver = state
        .stats
        .logs_version
        .load(std::sync::atomic::Ordering::Relaxed);
    let stats_ver = state
        .stats
        .stats_version
        .load(std::sync::atomic::Ordering::Relaxed);
    let logs: Vec<Value> = state
        .stats
        .get_recent_log_summaries(max_logs)
        .into_iter()
        .map(|l| {
            json!({
                "id": l.id,
                "time": l.time,
                "method": l.method,
                "path": l.path,
                "model": l.model,
                "status": l.status,
                "tokens": l.tokens,
                "latency_ms": l.latency_ms,
                "account": l.account,
                "reasoning_effort": l.reasoning_effort,
                "error_message": l.error_msg,
            })
        })
        .collect();

    let stats_json = json!({
        "range": range_idx,
        "all_requests": all_reqs,
        "total_requests": rs.total_requests,
        "successful_requests": rs.successful_requests,
        "error_requests": rs.error_requests,
        "total_tokens": rs.total_tokens,
        "prompt_tokens": rs.prompt_tokens,
        "completion_tokens": rs.completion_tokens,
        "thinking_tokens": rs.thinking_tokens,
        "avg_latency_ms": rs.avg_latency_ms,
        "max_latency_ms": rs.max_latency_ms,
        "p50_latency_ms": rs.p50_latency_ms,
        "p95_latency_ms": rs.p95_latency_ms,
        "p99_latency_ms": rs.p99_latency_ms,
        "claude_pct": rs.claude_pct,
        "gemini_pct": rs.gemini_pct,
        "cache_hit_rate": rs.cache_hit_rate,
        "mcp_total": state.stats.mcp_total_calls.load(std::sync::atomic::Ordering::Relaxed),
        "mcp_search": state.stats.mcp_search_calls.load(std::sync::atomic::Ordering::Relaxed),
        "mcp_fetch": state.stats.mcp_fetch_calls.load(std::sync::atomic::Ordering::Relaxed),
        "catalog_refreshes": state.stats.catalog_refreshes.load(std::sync::atomic::Ordering::Relaxed),
    });

    let settings_json = settings_snapshot(&cfg);

    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "cfg_version": state.cfg_version.load(std::sync::atomic::Ordering::Relaxed),
        "stats_version": stats_ver,
        "logs_version": logs_ver,
        "host": cfg.host,
        "port": cfg.port,
        "base_url": cfg.base_url,
        "effective_base_url": effective_base_url,
        "nearest_resets": {
            "claude": cfg.nearest_claude_reset(),
            "claude_weekly": cfg.nearest_claude_weekly_reset(),
            "gemini": cfg.nearest_gemini_reset(),
            "gemini_weekly": cfg.nearest_gemini_weekly_reset(),
        },
        "master_api_key": cfg.master_api_key,
        "master_key_from_env": std::env::var("AMR_MASTER_API_KEY").is_ok(),
        "admin_password_from_env": std::env::var("AMR_ADMIN_PASSWORD").is_ok(),
        "has_admin_password": !cfg.admin_password_hash.is_empty(),
        "memory": mem_str,
        "stats": stats_json,
        "settings": settings_json,
        "accounts": accounts,
        "models": models,
        "logs": logs,
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
pub(super) struct AdminSettingsUpdate {
    pub language: Option<String>,
    pub base_url: Option<String>,
    pub new_admin_password: Option<String>,
    pub regenerate_master_key: Option<bool>,
    pub reset_spoofing_defaults: Option<bool>,
    pub request_type_mode: Option<String>,
    pub routing_strategy_index: Option<i32>,
    pub cache_affinity_mode_index: Option<i32>,
    pub failover_on_429: Option<bool>,
    pub quota_protection_threshold: Option<u8>,
    pub request_timeout_secs: Option<u64>,
    pub heartbeat_interval_secs: Option<u64>,
    pub group_reasoning_clones: Option<bool>,
    pub show_experimental_models: Option<bool>,
    pub hide_unavailable_models: Option<bool>,
    pub notify_on_errors: Option<bool>,
    pub notify_on_updates: Option<bool>,
    pub notify_on_low_quota: Option<bool>,
    pub notify_quota_threshold: Option<u8>,
    pub notify_quota_scope: Option<String>,
    pub mcp_enabled: Option<bool>,
    pub mcp_search_max_results: Option<u32>,
    pub default_reasoning_mode: Option<String>,
    pub standardized_error_handling: Option<bool>,
    pub enable_billing_emulation: Option<bool>,
    pub lock_production_endpoints: Option<bool>,
    pub cooldown_on_429: Option<bool>,
    pub cooldown_duration_secs: Option<u64>,
    pub cooldown_jitter_percent: Option<u8>,
    pub spoof_platform: Option<String>,
    pub spoof_ide_version: Option<String>,
    pub spoof_arch: Option<String>,
    pub spoof_tls_profile: Option<String>,
    pub auto_rotate_fp_on_limit: Option<bool>,
    pub max_concurrent_per_account: Option<u32>,
    pub request_pacing_ms: Option<u64>,
    pub spoof_sanitize_client_markers: Option<bool>,
    pub waf_429_fold_retry: Option<bool>,
    pub spoof_anthropic_beta: Option<bool>,
    pub spoof_claude_max_tokens: Option<u32>,
    pub spoof_session_id_fnv: Option<bool>,
    pub spoof_thinking_signature: Option<bool>,
    pub spoof_strip_billing_markers: Option<bool>,
    pub spoof_sanitize_prompt_contents: Option<bool>,
    pub spoof_sanitizer_replacement: Option<String>,
    pub spoof_custom_sanitizer_markers: Option<String>,
    pub spoof_hub_cl: Option<String>,
    pub spoof_datacollection_opt_in: Option<bool>,
    pub spoof_custom_user_agent: Option<String>,
    pub spoof_inject_official_labels: Option<bool>,
    pub spoof_sanitize_tool_schemas: Option<bool>,
    pub spoof_max_images_per_request: Option<u32>,
    pub thinking_off_to_low: Option<bool>,
    pub quota_show_hundredths: Option<bool>,
    pub quota_view_mode: Option<String>,
    pub hide_sidebar_brand: Option<bool>,
    pub show_logs_tab: Option<bool>,
    pub show_stats_tab: Option<bool>,
    pub dash_show_metrics: Option<bool>,
    pub dash_show_claude_quota: Option<bool>,
    pub dash_show_gemini_quota: Option<bool>,
    pub dash_show_nearest_reset: Option<bool>,
    pub log_web_admin_requests: Option<bool>,
    pub active_account_refresh_mins: Option<u32>,
    pub pool_account_refresh_mins: Option<u32>,
    pub cadence_jitter_percent: Option<u8>,
    pub animate_ui_numbers: Option<bool>,
    pub auto_quota_reserve_enabled: Option<bool>,
    pub max_log_entries: Option<usize>,
}

pub(super) async fn admin_update_settings(
    State(state): State<AppState>,
    Json(body): Json<AdminSettingsUpdate>,
) -> Response {
    let mut need_rebuild_models = false;
    {
        let mut cfg = state.config.write();

        if body.reset_spoofing_defaults == Some(true) {
            let def = AppConfig::default();
            cfg.lock_production_endpoints = def.lock_production_endpoints;
            cfg.spoof_anthropic_beta = def.spoof_anthropic_beta;
            cfg.spoof_session_id_fnv = def.spoof_session_id_fnv;
            cfg.spoof_thinking_signature = def.spoof_thinking_signature;
            cfg.spoof_claude_max_tokens = def.spoof_claude_max_tokens;
            cfg.spoof_platform = def.spoof_platform;
            cfg.spoof_ide_version = def.spoof_ide_version;
            cfg.spoof_arch = def.spoof_arch;
            cfg.spoof_tls_profile = def.spoof_tls_profile;
            cfg.request_type_mode = def.request_type_mode;
            cfg.waf_429_fold_retry = def.waf_429_fold_retry;
            cfg.spoof_sanitize_client_markers = def.spoof_sanitize_client_markers;
            cfg.cooldown_on_429 = def.cooldown_on_429;
            cfg.cooldown_duration_secs = def.cooldown_duration_secs;
            cfg.cooldown_jitter_percent = def.cooldown_jitter_percent;
            cfg.auto_rotate_fp_on_limit = def.auto_rotate_fp_on_limit;
            cfg.max_concurrent_per_account = def.max_concurrent_per_account;
            cfg.request_pacing_ms = def.request_pacing_ms;
            cfg.thinking_off_to_low = def.thinking_off_to_low;
            cfg.spoof_strip_billing_markers = def.spoof_strip_billing_markers;
            cfg.spoof_sanitize_prompt_contents = def.spoof_sanitize_prompt_contents;
            cfg.spoof_sanitizer_replacement = def.spoof_sanitizer_replacement;
            cfg.spoof_custom_sanitizer_markers = def.spoof_custom_sanitizer_markers;
            cfg.spoof_hub_cl = def.spoof_hub_cl;
            cfg.spoof_datacollection_opt_in = def.spoof_datacollection_opt_in;
            cfg.spoof_custom_user_agent = def.spoof_custom_user_agent;
            cfg.spoof_inject_official_labels = def.spoof_inject_official_labels;
            cfg.spoof_sanitize_tool_schemas = def.spoof_sanitize_tool_schemas;
            cfg.spoof_max_images_per_request = def.spoof_max_images_per_request;
        }

        if let Some(lang) = body.language {
            cfg.language = crate::i18n::Language::from_str_code(&lang)
                .to_str_code()
                .to_string();
        }
        if let Some(base) = body.base_url {
            cfg.base_url = base.trim().trim_end_matches('/').to_string();
        }
        if let Some(pw) = body.new_admin_password {
            if std::env::var("AMR_ADMIN_PASSWORD").is_err() {
                let trimmed = pw.trim();
                if !trimmed.is_empty() {
                    cfg.admin_password_hash = AppConfig::hash_admin_password(trimmed);
                }
            }
        }
        if body.regenerate_master_key == Some(true) && std::env::var("AMR_MASTER_API_KEY").is_err() {
            cfg.master_api_key = format!(
                "sk-amr-{}",
                uuid::Uuid::new_v4().simple()
            );
        }
        if let Some(rt) = body.request_type_mode {
            let norm = match rt.trim().to_ascii_lowercase().as_str() {
                "standard" => "standard",
                "none" => "none",
                _ => "agent",
            };
            cfg.request_type_mode = norm.to_string();
        }
        if let Some(idx) = body.routing_strategy_index {
            cfg.routing_strategy = RoutingStrategy::from_index(idx);
        }
        if let Some(idx) = body.cache_affinity_mode_index {
            cfg.cache_affinity_mode = CacheAffinityMode::from_index(idx);
        }
        if let Some(v) = body.failover_on_429 {
            cfg.failover_on_429 = v;
        }
        if let Some(v) = body.quota_protection_threshold {
            cfg.quota_protection_threshold = v.min(99);
            if cfg.apply_quota_reserve_all() {
                need_rebuild_models = true;
            }
        }
        if let Some(v) = body.request_timeout_secs {
            cfg.request_timeout_secs = v.clamp(10, 3600);
        }
        if let Some(v) = body.heartbeat_interval_secs {
            cfg.heartbeat_interval_secs = v.clamp(1, 300);
        }
        if let Some(v) = body.group_reasoning_clones {
            if cfg.group_reasoning_clones != v {
                cfg.group_reasoning_clones = v;
                need_rebuild_models = true;
            }
        }
        if let Some(v) = body.show_experimental_models {
            if cfg.show_experimental_models != v {
                cfg.show_experimental_models = v;
                need_rebuild_models = true;
            }
        }
        if let Some(v) = body.notify_on_errors {
            cfg.notify_on_errors = v;
        }
        if let Some(v) = body.notify_on_updates {
            cfg.notify_on_updates = v;
        }
        if let Some(v) = body.notify_on_low_quota {
            cfg.notify_on_low_quota = v;
        }
        if let Some(v) = body.notify_quota_threshold {
            cfg.notify_quota_threshold = v.clamp(1, 99);
        }
        if let Some(v) = body.notify_quota_scope {
            cfg.notify_quota_scope = if v == "overall" {
                "overall".to_string()
            } else {
                "active".to_string()
            };
        }
        if let Some(v) = body.hide_unavailable_models {
            if cfg.hide_unavailable_models != v {
                cfg.hide_unavailable_models = v;
                need_rebuild_models = true;
            }
        }
        if let Some(v) = body.mcp_enabled {
            cfg.mcp_enabled = v;
        }
        if let Some(v) = body.mcp_search_max_results {
            cfg.mcp_search_max_results = v.clamp(1, 20);
        }
        if let Some(v) = body.default_reasoning_mode {
            let norm = match v.trim().to_ascii_lowercase().as_str() {
                "low" => "low",
                "medium" => "medium",
                "high" => "high",
                _ => "off",
            };
            cfg.default_reasoning_mode = norm.to_string();
        }
        if let Some(v) = body.standardized_error_handling {
            cfg.standardized_error_handling = v;
        }
        if let Some(v) = body.enable_billing_emulation {
            cfg.enable_billing_emulation = v;
        }
        if let Some(v) = body.lock_production_endpoints {
            cfg.lock_production_endpoints = v;
        }
        if let Some(v) = body.cooldown_on_429 {
            cfg.cooldown_on_429 = v;
        }
        if let Some(v) = body.cooldown_duration_secs {
            cfg.cooldown_duration_secs = v.clamp(10, 86400);
        }
        if let Some(v) = body.cooldown_jitter_percent {
            cfg.cooldown_jitter_percent = v.min(50);
        }
        if let Some(v) = body.spoof_platform {
            cfg.spoof_platform = v;
        }
        if let Some(v) = body.spoof_ide_version {
            cfg.spoof_ide_version = v;
        }
        if let Some(v) = body.spoof_arch {
            cfg.spoof_arch = v;
        }
        if let Some(v) = body.spoof_tls_profile {
            cfg.spoof_tls_profile = v;
        }
        if let Some(v) = body.auto_rotate_fp_on_limit {
            cfg.auto_rotate_fp_on_limit = v;
        }
        if let Some(v) = body.max_concurrent_per_account {
            cfg.max_concurrent_per_account = v.min(32);
        }
        if let Some(v) = body.request_pacing_ms {
            cfg.request_pacing_ms = v.min(10000);
        }
        if let Some(v) = body.spoof_sanitize_client_markers {
            cfg.spoof_sanitize_client_markers = v;
        }
        if let Some(v) = body.waf_429_fold_retry {
            cfg.waf_429_fold_retry = v;
        }
        if let Some(v) = body.spoof_anthropic_beta {
            cfg.spoof_anthropic_beta = v;
        }
        if let Some(v) = body.spoof_claude_max_tokens {
            cfg.spoof_claude_max_tokens = v.clamp(1024, 200000);
        }
        if let Some(v) = body.spoof_session_id_fnv {
            cfg.spoof_session_id_fnv = v;
        }
        if let Some(v) = body.spoof_thinking_signature {
            cfg.spoof_thinking_signature = v;
        }
        if let Some(v) = body.spoof_strip_billing_markers {
            cfg.spoof_strip_billing_markers = v;
        }
        if let Some(v) = body.spoof_sanitize_prompt_contents {
            cfg.spoof_sanitize_prompt_contents = v;
        }
        if let Some(v) = body.spoof_sanitizer_replacement {
            let trimmed = v.trim();
            cfg.spoof_sanitizer_replacement = if trimmed.is_empty() {
                "the IDE".to_string()
            } else {
                trimmed.to_string()
            };
        }
        if let Some(v) = body.spoof_custom_sanitizer_markers {
            cfg.spoof_custom_sanitizer_markers = v.trim().to_string();
        }
        if let Some(v) = body.spoof_hub_cl {
            cfg.spoof_hub_cl = v.trim().to_string();
        }
        if let Some(v) = body.spoof_datacollection_opt_in {
            cfg.spoof_datacollection_opt_in = v;
        }
        if let Some(v) = body.spoof_custom_user_agent {
            cfg.spoof_custom_user_agent = v.trim().to_string();
        }
        if let Some(v) = body.spoof_inject_official_labels {
            cfg.spoof_inject_official_labels = v;
        }
        if let Some(v) = body.spoof_sanitize_tool_schemas {
            cfg.spoof_sanitize_tool_schemas = v;
        }
        if let Some(v) = body.spoof_max_images_per_request {
            cfg.spoof_max_images_per_request = v.min(64);
        }
        if let Some(v) = body.thinking_off_to_low {
            cfg.thinking_off_to_low = v;
        }
        if let Some(v) = body.quota_show_hundredths {
            cfg.quota_show_hundredths = v;
        }
        if let Some(v) = body.quota_view_mode {
            let norm = match v.trim().to_ascii_lowercase().as_str() {
                "5hour" | "weekly" => v.trim().to_ascii_lowercase(),
                _ => "both".to_string(),
            };
            cfg.quota_view_mode = norm;
        }
        if let Some(v) = body.hide_sidebar_brand {
            cfg.hide_sidebar_brand = v;
        }
        if let Some(v) = body.show_logs_tab {
            // Controls sidebar visibility only; traffic logging stays enabled.
            cfg.show_logs_tab = v;
        }
        if let Some(v) = body.show_stats_tab {
            cfg.show_stats_tab = v;
        }
        if let Some(v) = body.dash_show_metrics {
            cfg.dash_show_metrics = v;
        }
        if let Some(v) = body.dash_show_claude_quota {
            cfg.dash_show_claude_quota = v;
        }
        if let Some(v) = body.dash_show_gemini_quota {
            cfg.dash_show_gemini_quota = v;
        }
        if let Some(v) = body.dash_show_nearest_reset {
            cfg.dash_show_nearest_reset = v;
        }
        if let Some(v) = body.log_web_admin_requests {
            cfg.log_web_admin_requests = v;
        }
        if let Some(v) = body.active_account_refresh_mins {
            cfg.active_account_refresh_mins = v.clamp(1, 1440);
        }
        if let Some(v) = body.pool_account_refresh_mins {
            cfg.pool_account_refresh_mins = v.clamp(1, 1440);
        }
        if let Some(v) = body.cadence_jitter_percent {
            cfg.cadence_jitter_percent = v.min(50);
        }
        if let Some(v) = body.animate_ui_numbers {
            cfg.animate_ui_numbers = v;
        }
        if let Some(v) = body.auto_quota_reserve_enabled {
            cfg.auto_quota_reserve_enabled = v;
            if cfg.apply_quota_reserve_all() {
                need_rebuild_models = true;
            }
        }
        if let Some(v) = body.max_log_entries {
            let clamped = v.clamp(10, 500);
            cfg.max_log_entries = clamped;
            state
                .stats
                .max_log_capacity
                .store(clamped, std::sync::atomic::Ordering::Relaxed);
            {
                let mut logs = state.stats.recent_logs.write();
                while logs.len() > clamped {
                    logs.pop_back();
                }
            }
            state
                .stats
                .logs_version
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }

        if need_rebuild_models {
            cfg.rebuild_models_from_accounts();
        }

        cfg.apply_runtime_spoofing();
    }

    AppConfig::save_async(&state.config).await;
    state
        .cfg_version
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Json(json!({"ok": true})).into_response()
}

pub(super) async fn admin_toggle_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let mut found = false;
    let mut now_active = false;
    {
        let mut cfg = state.config.write();
        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == id) {
            acc.is_active = !acc.is_active;
            now_active = acc.is_active;
            acc.auto_disabled_by_quota_reserve = false;
            acc.status = if acc.is_active {
                acc.error_message = None;
                "ACTIVE".to_string()
            } else {
                "DISABLED".to_string()
            };
            found = true;
        }
        if found {
            cfg.rebuild_models_from_accounts();
        }
    }
    if found {
        if now_active {
            state.balancer.reset_health(&id);
        }
        AppConfig::save_async(&state.config).await;
        state
            .cfg_version
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Json(json!({"ok": true})).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

pub(super) async fn admin_refresh_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    // Manual quota refresh is quota-only, matching the desktop UI: the old
    // sync+health join could stall the response for the full health-check
    // timeout (up to 12s) even after quota had already been updated.
    let ok = sync_account_quota_and_models(&state, &id, true, true).await;
    if ok {
        state.balancer.reset_health(&id);
    }
    Json(json!({"ok": ok})).into_response()
}

pub(super) async fn admin_refresh_all_accounts(State(state): State<AppState>) -> Response {
    let ids: Vec<String> = {
        let cfg = state.config.read();
        if !cfg.web_admin_enabled {
            return StatusCode::NOT_FOUND.into_response();
        }
        cfg.accounts.iter().map(|a| a.id.clone()).collect()
    };
    let mut refreshed = 0usize;
    for id in ids {
        if sync_account_quota_and_models(&state, &id, true, false).await {
            refreshed += 1;
            state.balancer.reset_health(&id);
        }
    }
    Json(json!({"ok": true, "refreshed": refreshed})).into_response()
}

#[derive(Debug, Deserialize)]
pub(super) struct AdminAddAccountRequest {
    pub token: String,
    pub proxy_url: Option<String>,
}

pub(super) async fn admin_add_account(
    State(state): State<AppState>,
    Json(body): Json<AdminAddAccountRequest>,
) -> Response {
    let token = body.token.trim().to_string();
    if token.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "Token is required"})),
        )
            .into_response();
    }
    let proxy_opt = body
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let new_id = format!("acc-{}", uuid::Uuid::new_v4().simple());
    let (ua, tls_prof, web_enabled) = {
        let cfg = state.config.read();
        (
            super::configured_ua_for_config(&cfg),
            cfg.spoof_tls_profile.clone(),
            cfg.web_admin_enabled,
        )
    };
    if !web_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }

    let profile_idx = super::resolve_tls_profile_idx(&tls_prof, &new_id);
    let http_client = match super::build_gfe_wreq_client(profile_idx, proxy_opt.as_deref()) {
        Ok(client) => client,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok": false, "error": format!("Invalid proxy configuration: {}", e)})),
            )
                .into_response();
        }
    };

    let mut access_token = token.clone();
    let mut refresh_token_opt = None;
    if token.starts_with("1//") {
        refresh_token_opt = Some(token.clone());
        match crate::proxy::antigravity::refresh_token_with_ua(&http_client, &token, Some(&ua))
            .await
        {
            Ok(tok_res) => {
                access_token = tok_res.access_token;
                if tok_res.refresh_token.is_some() {
                    refresh_token_opt = tok_res.refresh_token;
                }
            }
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok": false, "error": format!("Token exchange failed: {}", e)})),
                )
                    .into_response();
            }
        }
    }

    let user_info_res =
        crate::proxy::antigravity::fetch_user_info_with_ua(&http_client, &access_token, Some(&ua))
            .await;
    let (project_id, tier) = crate::proxy::antigravity::fetch_project_and_optional_tier_with_ua(
        &http_client,
        &access_token,
        Some(&ua),
    )
    .await;
    let quota_res = crate::proxy::antigravity::fetch_account_models_and_quota_with_ua(
        &http_client,
        &access_token,
        project_id.as_deref(),
        Some(&ua),
    )
    .await;

    let is_direct_key = access_token.starts_with("sk-");
    if !is_direct_key && user_info_res.is_err() && quota_res.is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "Invalid or expired token"})),
        )
            .into_response();
    }

    let email = match user_info_res {
        Ok(info) => info.email,
        Err(_) => {
            if access_token.starts_with("sk-ant") {
                "anthropic.direct@api".to_string()
            } else if access_token.starts_with("sk-") {
                "openai.direct@api".to_string()
            } else {
                format!(
                    "account-{}@antigravity",
                    &uuid::Uuid::new_v4().simple().to_string()[..6]
                )
            }
        }
    };

    let (acc_models, _fetched_models, quota_used, quota_limit, quota_reset, detailed_quota) =
        match quota_res {
            Ok(res) => (res.0, Some(res.1), res.2, res.3, res.4, res.5),
            Err(_) => {
                let det = crate::proxy::antigravity::fetch_user_quota_summary_with_ua(
                    &http_client,
                    &access_token,
                    Some(&ua),
                )
                .await;
                (Vec::new(), None, 0, 100_000, "in 4h 00m".to_string(), det)
            }
        };

    let tier = crate::proxy::antigravity::refine_tier_from_models(
        tier.as_deref().unwrap_or("UNKNOWN"),
        &acc_models,
        detailed_quota.claude_percent,
    );

    let now_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let new_acc = UpstreamAccount {
        id: new_id.clone(),
        name: email.clone(),
        provider: "antigravity".to_string(),
        base_url: "https://api.anthropic.com".to_string(),
        api_key: access_token,
        fingerprint: "Google Antigravity Client (1.107.0)".to_string(),
        tier,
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
        refresh_token: refresh_token_opt,
        project_id,
        is_active: true,
        added_at: Some(now_ts),
        device_profile: Some(DeviceProfile::generate()),
        proxy_url: proxy_opt,
        available_models: acc_models,
        auto_disabled_by_quota_reserve: false,
    };

    {
        let mut cfg = state.config.write();
        cfg.accounts.push(new_acc);
        if cfg.active_account_id.is_none() {
            cfg.active_account_id = Some(new_id.clone());
        }
        cfg.rebuild_models_from_accounts();
    }
    AppConfig::save_async(&state.config).await;
    state
        .cfg_version
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let _ = super::run_account_health_check(&state, &new_id).await;

    Json(json!({"ok": true, "id": new_id, "email": email})).into_response()
}

pub(super) async fn admin_log_details(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    if !state.config.read().web_admin_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    match state.stats.get_log_by_id(&id) {
        Some(l) => Json(json!({
            "id": l.id,
            "time": l.time,
            "method": l.method,
            "path": l.path,
            "model": l.model,
            "status": l.status,
            "tokens": l.tokens,
            "prompt_tokens": l.prompt_tokens,
            "completion_tokens": l.completion_tokens,
            "thinking_tokens": l.thinking_tokens,
            "latency_ms": l.latency_ms,
            "account": l.account,
            "reasoning_effort": l.reasoning_effort,
            "request_headers": l.request_headers,
            "request_body": l.request_body,
            "response_body": l.response_body,
            "error_message": l.error_msg,
        }))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(super) async fn admin_delete_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let removed = {
        let mut cfg = state.config.write();
        let before = cfg.accounts.len();
        cfg.accounts.retain(|a| a.id != id);
        let did_remove = cfg.accounts.len() < before;
        if did_remove {
            if cfg.active_account_id.as_deref() == Some(id.as_str()) {
                cfg.active_account_id = cfg.accounts.first().map(|a| a.id.clone());
            }
            cfg.rebuild_models_from_accounts();
        }
        did_remove
    };
    if removed {
        state.balancer.clear_session_bindings(&id);
        AppConfig::save_async(&state.config).await;
        state
            .cfg_version
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Json(json!({"ok": true})).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

pub(super) async fn admin_oauth_start(State(state): State<AppState>) -> Response {
    let (port, base_url, web_enabled) = {
        let cfg = state.config.read();
        (
            cfg.port,
            cfg.base_url.trim().trim_end_matches('/').to_string(),
            cfg.web_admin_enabled,
        )
    };
    if !web_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let redirect_uri = if !base_url.is_empty() {
        format!("{}/oauth/callback", base_url)
    } else {
        format!("http://127.0.0.1:{}/oauth/callback", port)
    };
    let auth_url = crate::proxy::antigravity::get_oauth_authorization_url_with_redirect(&redirect_uri);
    Json(json!({
        "auth_url": auth_url,
        "redirect_uri": redirect_uri,
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
pub(super) struct OAuthCompleteRequest {
    pub callback_url: String,
}

pub(super) async fn admin_oauth_complete(
    State(state): State<AppState>,
    Json(body): Json<OAuthCompleteRequest>,
) -> Response {
    let (port, base_url, web_enabled, tls_profile) = {
        let cfg = state.config.read();
        (
            cfg.port,
            cfg.base_url.trim().trim_end_matches('/').to_string(),
            cfg.web_admin_enabled,
            cfg.spoof_tls_profile.clone(),
        )
    };
    if !web_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }

    let raw = body.callback_url.trim();
    let parsed_url = match url::Url::parse(raw) {
        Ok(u) => u,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Invalid callback URL"})),
            )
                .into_response();
        }
    };
    let mut code = None;
    let mut oauth_state = None;
    for (k, v) in parsed_url.query_pairs() {
        if k == "code" {
            code = Some(v.to_string());
        } else if k == "state" {
            oauth_state = Some(v.to_string());
        }
    }
    let Some(code) = code.filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Missing 'code' parameter in callback URL"})),
        )
            .into_response();
    };
    let Some(oauth_state) = oauth_state.filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Missing 'state' parameter in callback URL"})),
        )
            .into_response();
    };

    if !crate::proxy::antigravity::consume_oauth_state(&oauth_state) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Invalid or expired OAuth state"})),
        )
            .into_response();
    }

    let redirect_uri = if !base_url.is_empty() {
        format!("{}/oauth/callback", base_url)
    } else {
        format!("http://127.0.0.1:{}/oauth/callback", port)
    };
    let ua = configured_hub_user_agent(&state);
    let client = super::build_gfe_wreq_client(super::resolve_tls_profile_idx(&tls_profile, "oauth"), None)
        .unwrap_or_else(|_| state.http_client.clone());

    let token_res = match crate::proxy::antigravity::exchange_code_with_ua(
        &client,
        &code,
        &redirect_uri,
        Some(&ua),
    )
    .await
    {
        Ok(t) => t,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": format!("Token exchange failed: {}", e)})),
            )
                .into_response();
        }
    };

    let email = crate::proxy::antigravity::fetch_user_info_with_ua(
        &client,
        &token_res.access_token,
        Some(&ua),
    )
    .await
    .map(|u| u.email)
    .unwrap_or_else(|_| "Google User".to_string());

    let (pid_opt, tier) = crate::proxy::antigravity::fetch_project_and_optional_tier_with_ua(
        &client,
        &token_res.access_token,
        Some(&ua),
    )
    .await;

    let now_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let acc_id = {
        let mut cfg = state.config.write();
        if let Some(existing) = cfg.accounts.iter_mut().find(|a| a.name == email) {
            existing.api_key = token_res.access_token.clone();
            if token_res.refresh_token.is_some() {
                existing.refresh_token = token_res.refresh_token.clone();
            }
            if pid_opt.is_some() {
                existing.project_id = pid_opt.clone();
            }
            if let Some(tier) = tier {
                existing.tier = tier;
            }
            existing.is_active = true;
            existing.status = "ACTIVE".to_string();
            existing.error_message = None;
            existing.id.clone()
        } else {
            let new_id = uuid::Uuid::new_v4().to_string();
            let acc = UpstreamAccount {
                id: new_id.clone(),
                name: email.clone(),
                provider: "antigravity".to_string(),
                base_url: "https://daily-cloudcode-pa.googleapis.com".to_string(),
                api_key: token_res.access_token,
                refresh_token: token_res.refresh_token,
                project_id: pid_opt,
                tier: tier.unwrap_or_else(|| "UNKNOWN".to_string()),
                added_at: Some(now_ts),
                device_profile: Some(DeviceProfile::generate()),
                ..Default::default()
            };
            cfg.accounts.push(acc);
            if cfg.active_account_id.is_none() {
                cfg.active_account_id = Some(new_id.clone());
            }
            new_id
        }
    };

    crate::proxy::antigravity::mark_oauth_state_completed(&oauth_state);
    sync_account_quota_and_models(&state, &acc_id, true, false).await;
    AppConfig::save_async(&state.config).await;
    state
        .cfg_version
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    Json(json!({"ok": true, "email": email, "id": acc_id})).into_response()
}

pub(super) async fn admin_toggle_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let found = {
        let mut cfg = state.config.write();
        let mut target_state = None;
        for m in &mut cfg.models {
            if m.id == id {
                m.is_enabled = !m.is_enabled;
                target_state = Some(m.is_enabled);
                break;
            }
        }
        if let Some(enabled) = target_state {
            for acc in &mut cfg.accounts {
                for am in &mut acc.available_models {
                    if am.id == id {
                        am.disabled = !enabled;
                    }
                }
            }
            cfg.rebuild_models_from_accounts();
            true
        } else {
            false
        }
    };
    if found {
        AppConfig::save_async(&state.config).await;
        state
            .cfg_version
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Json(json!({"ok": true})).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

pub(super) async fn admin_diagnose_model(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let (status_code, latency_ms, message) =
        crate::proxy::server::diagnostics::run_diagnostic_check(&state, &id).await;
    Json(json!({
        "status": status_code,
        "latency_ms": latency_ms,
        "message": message,
    }))
    .into_response()
}

pub(super) async fn admin_clear_logs(State(state): State<AppState>) -> Response {
    state.stats.clear_logs();
    Json(json!({"ok": true})).into_response()
}

pub(super) async fn admin_reset_stats(State(state): State<AppState>) -> Response {
    if !state.config.read().web_admin_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    state.stats.reset_stats();
    Json(json!({"ok": true})).into_response()
}

pub(super) async fn asset_font_unbounded() -> Response {
    const FONT: &[u8] = include_bytes!("../../../ui/fonts/Unbounded.ttf");
    (
        [
            (header::CONTENT_TYPE, "font/ttf"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        FONT,
    )
        .into_response()
}

pub(super) async fn asset_logo() -> Response {
    const LOGO: &[u8] = include_bytes!("../../../assets/logo.png");
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        LOGO,
    )
        .into_response()
}

pub(super) async fn admin_api_stats(
    State(state): State<AppState>,
    Query(q): Query<StatusQuery>,
) -> Response {
    let range_idx = q.range.unwrap_or(0).clamp(0, 3);
    let (all_reqs, _, _) = state.stats.get_metrics();
    let (_, _, _, balancer_hit_rate, _) = state.balancer.get_metrics();
    let rs = state.stats.get_stats_for_range(range_idx, balancer_hit_rate);
    Json(json!({
        "range": range_idx,
        "all_requests": all_reqs,
        "total_requests": rs.total_requests,
        "successful_requests": rs.successful_requests,
        "error_requests": rs.error_requests,
        "total_tokens": rs.total_tokens,
        "prompt_tokens": rs.prompt_tokens,
        "completion_tokens": rs.completion_tokens,
        "thinking_tokens": rs.thinking_tokens,
        "avg_latency_ms": rs.avg_latency_ms,
        "max_latency_ms": rs.max_latency_ms,
        "p50_latency_ms": rs.p50_latency_ms,
        "p95_latency_ms": rs.p95_latency_ms,
        "p99_latency_ms": rs.p99_latency_ms,
        "claude_pct": rs.claude_pct,
        "gemini_pct": rs.gemini_pct,
        "cache_hit_rate": rs.cache_hit_rate,
        "memory": crate::sys_metrics::get_process_memory_string(),
        "mcp": {
            "total": state.stats.mcp_total_calls.load(std::sync::atomic::Ordering::Relaxed),
            "search": state.stats.mcp_search_calls.load(std::sync::atomic::Ordering::Relaxed),
            "fetch": state.stats.mcp_fetch_calls.load(std::sync::atomic::Ordering::Relaxed),
        },
        "catalog_refreshes": state.stats.catalog_refreshes.load(std::sync::atomic::Ordering::Relaxed),
    }))
    .into_response()
}

pub(super) async fn admin_api_accounts(State(state): State<AppState>) -> Response {
    let cfg = state.config.read().clone();
    let accounts: Vec<Value> = cfg
        .accounts
        .iter()
        .map(|a| {
            let is_active_sel = cfg.active_account_id.as_deref() == Some(a.id.as_str());
            let (h_stage, _, rem_opt) = state.balancer.get_health_status(&a.id);
            let live_status = if !a.is_active || a.status == "ERROR" || a.status == "DISABLED" {
                a.status.clone()
            } else {
                match h_stage {
                    crate::proxy::balancer::HealthStage::Healthy => a.status.clone(),
                    crate::proxy::balancer::HealthStage::SoftPause => {
                        format!("PAUSE ({}s)", rem_opt.unwrap_or(3))
                    }
                    crate::proxy::balancer::HealthStage::Backoff => {
                        format!("BACKOFF ({}s)", rem_opt.unwrap_or(15))
                    }
                    crate::proxy::balancer::HealthStage::Cooldown => {
                        format!("COOLDOWN ({}s)", rem_opt.unwrap_or(60))
                    }
                    crate::proxy::balancer::HealthStage::Quarantine => {
                        format!("QUARANTINE ({}s)", rem_opt.unwrap_or(300))
                    }
                    crate::proxy::balancer::HealthStage::Probing => "PROBING (1 TRY)".to_string(),
                }
            };
            json!({
                "id": a.id,
                "name": a.name,
                "provider": a.provider,
                "tier": a.tier,
                "status": live_status,
                "raw_status": a.status,
                "cooldown_remaining_secs": rem_opt.unwrap_or(0),
                "proxy_url": a.proxy_url,
                "is_active": a.is_active,
                "is_selected": is_active_sel,
                "claude_percent": a.claude_percent,
                "claude_reset": a.claude_reset,
                "claude_weekly_percent": a.claude_weekly_percent,
                "claude_weekly_reset": a.claude_weekly_reset,
                "gemini_percent": a.gemini_percent,
                "gemini_reset": a.gemini_reset,
                "gemini_weekly_percent": a.gemini_weekly_percent,
                "gemini_weekly_reset": a.gemini_weekly_reset,
                "error_message": a.error_message,
                "models_count": a.available_models.len(),
            })
        })
        .collect();
    Json(json!({ "accounts": accounts })).into_response()
}

pub(super) async fn admin_api_models(State(state): State<AppState>) -> Response {
    let cfg = state.config.read().clone();
    let models: Vec<Value> = cfg
        .models
        .iter()
        .filter(|m| cfg.is_model_visible_in_catalog(m))
        .map(|m| {
            let mut breakdown = Vec::new();
            for acc in &cfg.accounts {
                if let Some(am) = acc.available_models.iter().find(|am| {
                    let clean = am.id.strip_suffix("-disabled").unwrap_or(&am.id);
                    let (base, _) = AppConfig::strip_effort_suffix(clean);
                    am.id == m.id || clean == m.id || (cfg.group_reasoning_clones && base == m.id)
                }) {
                    let st = if !acc.is_active {
                        "disabled".to_string()
                    } else if am.disabled || am.remaining_fraction <= 0.0 {
                        "0% (exhausted)".to_string()
                    } else {
                        format!("{}% quota", (am.remaining_fraction * 100.0).round() as i32)
                    };
                    breakdown.push(format!("{}: {}", acc.name, st));
                }
            }
            json!({
                "id": m.id,
                "display_name": m.display_name,
                "provider": m.provider,
                "tier": m.tier,
                "is_enabled": m.is_enabled,
                "supports_thinking": m.supports_thinking,
                "availability_status": m.availability_status,
                "quota_percent": m.quota_percent,
                "notice": m.notice,
                "available_accounts_count": m.available_accounts_count,
                "accounts_breakdown": breakdown.join("\n"),
                "max_tokens": m.max_tokens,
                "max_output_tokens": m.max_output_tokens,
            })
        })
        .collect();
    Json(json!({ "models": models })).into_response()
}

pub(super) async fn admin_api_logs(State(state): State<AppState>) -> Response {
    let logs: Vec<Value> = state
        .stats
        .get_recent_logs()
        .into_iter()
        .take(200)
        .map(|l| {
            json!({
                "id": l.id,
                "time": l.time,
                "method": l.method,
                "path": l.path,
                "model": l.model,
                "status": l.status,
                "tokens": l.tokens,
                "latency_ms": l.latency_ms,
                "account": l.account,
                "error_message": l.error_msg,
            })
        })
        .collect();
    Json(json!({ "logs": logs })).into_response()
}

pub(super) async fn admin_api_settings(State(state): State<AppState>) -> Response {
    let cfg = state.config.read().clone();
    let mut payload = settings_snapshot(&cfg);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("host".into(), json!(cfg.host));
        obj.insert("port".into(), json!(cfg.port));
    }
    Json(payload).into_response()
}

pub(super) async fn admin_check_updates(State(state): State<AppState>) -> Response {
    let resp = state
        .http_client
        .get("https://api.github.com/repos/Qyzom/Antigravity-Manager-Rust/releases/latest")
        .header("User-Agent", "AMR-Client")
        .send()
        .await;
    let current = env!("CARGO_PKG_VERSION");
    match resp {
        Ok(r) if r.status().is_success() => {
            if let Ok(json) = r.json::<Value>().await {
                if let Some(tag) = json.get("tag_name").and_then(|v| v.as_str()) {
                    let norm_tag = tag.trim_start_matches('v');
                    let parse = |s: &str| -> Vec<u32> {
                        s.split(|c: char| !c.is_ascii_digit())
                            .filter(|p| !p.is_empty())
                            .filter_map(|p| p.parse().ok())
                            .collect()
                    };
                    let has_update = parse(norm_tag) > parse(current);
                    return Json(json!({
                        "ok": true,
                        "current": format!("v{}", current),
                        "latest": tag,
                        "has_update": has_update,
                    }))
                    .into_response();
                }
            }
            Json(json!({
                "ok": true,
                "current": format!("v{}", current),
                "latest": format!("v{}", current),
                "has_update": false,
            }))
            .into_response()
        }
        _ => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": "Failed to reach GitHub releases API"})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod login_rate_limit_tests {
    use super::*;

    #[test]
    fn login_attempts_are_limited_per_peer() {
        let first = "192.0.2.201".parse().unwrap();
        let second = "192.0.2.202".parse().unwrap();
        for _ in 0..MAX_LOGIN_ATTEMPTS {
            assert!(allow_login_attempt(first));
        }
        assert!(!allow_login_attempt(first));
        assert!(allow_login_attempt(second));
    }
}
