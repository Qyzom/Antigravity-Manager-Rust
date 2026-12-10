// Upstream HTTP header builders for Google Cloud Code Pa.
use std::sync::atomic::{AtomicBool, Ordering};

static SPOOF_ANTHROPIC_BETA: AtomicBool = AtomicBool::new(false);

pub fn set_spoof_anthropic_beta_enabled(enabled: bool) {
    SPOOF_ANTHROPIC_BETA.store(enabled, Ordering::Relaxed);
}

pub fn build_upstream_headers_with_accept(
    token: &str,
    platform_str: &str,
    ide_ver: &str,
    spoof_arch: &str,
    target_model: &str,
    _accept_header: &str,
) -> wreq::header::HeaderMap {
    let mut req_headers = wreq::header::HeaderMap::new();
    if let Ok(v) = format!("Bearer {}", token.trim()).parse() {
        req_headers.insert(wreq::header::AUTHORIZATION, v);
    }
    // The official 2.38.0 client sends no `Accept` header; it only advertises gzip.
    if let Ok(v) = "gzip".parse() {
        req_headers.insert(wreq::header::ACCEPT_ENCODING, v);
    }
    if let Ok(v) = "application/json".parse() {
        req_headers.insert(wreq::header::CONTENT_TYPE, v);
    }

    let ua = crate::proxy::antigravity::get_official_hub_user_agent_with_meta(
        Some(platform_str),
        Some(ide_ver),
        Some(spoof_arch),
    );
    if let Ok(v) = ua.parse() {
        req_headers.insert(wreq::header::USER_AGENT, v);
    }

    if SPOOF_ANTHROPIC_BETA.load(Ordering::Relaxed) && target_model.to_lowercase().contains("claude") {
        if let Ok(v) = "claude-code-20250219".parse() {
            req_headers.insert("anthropic-beta", v);
        }
    }

    req_headers
}

pub fn build_upstream_headers(
    token: &str,
    platform_str: &str,
    ide_ver: &str,
    spoof_arch: &str,
    target_model: &str,
) -> wreq::header::HeaderMap {
    build_upstream_headers_with_accept(
        token,
        platform_str,
        ide_ver,
        spoof_arch,
        target_model,
        "text/event-stream",
    )
}

pub fn build_upstream_headers_json(
    token: &str,
    platform_str: &str,
    ide_ver: &str,
    spoof_arch: &str,
    target_model: &str,
) -> wreq::header::HeaderMap {
    build_upstream_headers_with_accept(
        token,
        platform_str,
        ide_ver,
        spoof_arch,
        target_model,
        "application/json",
    )
}

/// Attaches `x-goog-user-project` ONLY for enterprise/custom GCP projects,
/// omitting it for consumer `aicode-consumers` accounts to avoid upstream 403 rejections.
pub fn apply_user_project_header(headers: &mut wreq::header::HeaderMap, project_id: Option<&str>) {
    if let Some(pid) = project_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "aicode-consumers")
    {
        if let Ok(val) = wreq::header::HeaderValue::from_str(pid) {
            headers.insert("x-goog-user-project", val);
        }
    }
}
