// Upstream HTTP header builders for Google Cloud Code Pa.

pub fn build_upstream_headers_with_accept(
    token: &str,
    _client_id: &str,
    _machine_id: &str,
    platform_str: &str,
    ide_ver: &str,
    spoof_arch: &str,
    _spoof_channel: &str,
    _spoof_go: bool,
    _inject_app_meta: bool,
    target_model: &str,
    accept_header: &str,
) -> wreq::header::HeaderMap {
    let mut req_headers = wreq::header::HeaderMap::new();
    if let Ok(v) = format!("Bearer {}", token.trim()).parse() {
        req_headers.insert(wreq::header::AUTHORIZATION, v);
    }
    if let Ok(v) = accept_header.parse() {
        req_headers.insert(wreq::header::ACCEPT, v);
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

    if target_model.to_lowercase().contains("claude") {
        if let Ok(v) = "claude-code-20250219".parse() {
            req_headers.insert("anthropic-beta", v);
        }
    }

    req_headers
}

/// Attaches `x-goog-user-project` ONLY for enterprise/custom GCP projects,
/// omitting it for consumer `aicode-consumers` accounts to avoid upstream 403 rejections.
pub fn apply_user_project_header(headers: &mut wreq::header::HeaderMap, project_id: Option<&str>) {
    if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty() && *s != "aicode-consumers") {
        if let Ok(val) = wreq::header::HeaderValue::from_str(pid) {
            headers.insert("x-goog-user-project", val);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_upstream_headers(
    token: &str,
    client_id: &str,
    machine_id: &str,
    platform_str: &str,
    ide_ver: &str,
    spoof_arch: &str,
    spoof_channel: &str,
    spoof_go: bool,
    inject_app_meta: bool,
    target_model: &str,
) -> wreq::header::HeaderMap {
    build_upstream_headers_with_accept(
        token,
        client_id,
        machine_id,
        platform_str,
        ide_ver,
        spoof_arch,
        spoof_channel,
        spoof_go,
        inject_app_meta,
        target_model,
        "text/event-stream",
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_upstream_headers_json(
    token: &str,
    client_id: &str,
    machine_id: &str,
    platform_str: &str,
    ide_ver: &str,
    spoof_arch: &str,
    spoof_channel: &str,
    spoof_go: bool,
    inject_app_meta: bool,
    target_model: &str,
) -> wreq::header::HeaderMap {
    build_upstream_headers_with_accept(
        token,
        client_id,
        machine_id,
        platform_str,
        ide_ver,
        spoof_arch,
        spoof_channel,
        spoof_go,
        inject_app_meta,
        target_model,
        "application/json",
    )
}

