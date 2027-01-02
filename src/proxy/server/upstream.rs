//! One account attempt. Account selection and client-facing error formats belong to callers.
use super::{
    apply_user_project_header, build_upstream_headers, build_upstream_headers_json,
    is_non_retryable_auth_block, post_upstream_with_waf_retry, refresh_account_token, AppState,
    UpstreamOutcome,
    RefreshError,
};
use crate::config::UpstreamAccount;
use crate::proxy::{antigravity, balancer::AccountSlotGuard};
use axum::http::StatusCode;
use serde_json::Value;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Generation {
    Stream,
    Json,
    // Audio, MCP and diagnostic requests always use generateContent without prompt retries.
    Utility,
}

impl Generation {
    pub(crate) fn for_chat(model: &str, streaming: bool) -> Self {
        if !streaming && (model == "web-search" || antigravity::is_image_generation_model(model)) {
            Self::Json
        } else {
            Self::Stream
        }
    }

    fn endpoints(self, production_only: bool) -> &'static [&'static str] {
        let all = match self {
            Self::Stream => &antigravity::STREAM_ENDPOINTS,
            _ => &antigravity::GENERATE_ENDPOINTS,
        };
        if production_only {
            &all[..1]
        } else {
            all
        }
    }
}

pub(crate) struct Failure {
    pub status: StatusCode,
    pub body: String,
    pub message: String,
    pub auth: bool,
    pub retryable: bool,
}

impl Failure {
    fn gateway(message: &str, retryable: bool) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            body: String::new(),
            message: message.into(),
            auth: false,
            retryable,
        }
    }

    pub(crate) fn formatted(&self, state: &AppState) -> String {
        let cfg = state.config.read();
        super::format_amr_error_message(
            &self.message,
            self.status,
            &cfg.language,
            cfg.standardized_error_handling,
        )
    }
}

pub(super) fn valid_generation(value: &Value) -> bool {
    value.get("error").is_none()
        && (value["candidates"]
            .as_array()
            .is_some_and(|c| !c.is_empty())
            || value["promptFeedback"].is_object())
}

pub(super) fn invalid_generation_message(
    state: &AppState,
    path: &str,
    model: &str,
    start: std::time::Instant,
) -> String {
    let error = Failure::gateway("Empty or invalid generation response from upstream", false);
    state.stats.record_request(
        "POST",
        path,
        model,
        502,
        0,
        start.elapsed().as_millis() as u64,
    );
    error.formatted(state)
}

fn may_refresh(status: StatusCode, body: &str) -> bool {
    matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
        && !is_non_retryable_auth_block(status, body)
}

fn may_failover(status: StatusCode, body: &str, auth: bool) -> bool {
    !is_non_retryable_auth_block(status, body)
        && (auth || status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error())
}

fn retry_after(value: &str) -> Option<u64> {
    let value = value.trim();
    let seconds = value.parse().ok().or_else(|| {
        let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
        u64::try_from(date.timestamp() - chrono::Utc::now().timestamp()).ok()
    })?;
    Some(seconds.clamp(1, 86400 * 30))
}

pub(super) async fn dispatch_chat(
    state: &AppState,
    account: &UpstreamAccount,
    model: &str,
    payload: &mut Value,
    streaming: bool,
) -> Result<(wreq::Response, AccountSlotGuard), Failure> {
    let enabled = state.config.read().spoof_prompt_prefix;
    prepare_chat(payload, account, model, enabled);
    dispatch(
        state,
        account,
        model,
        payload,
        Generation::for_chat(model, streaming),
    )
    .await
}

fn prepare_chat(payload: &mut Value, account: &UpstreamAccount, model: &str, enabled: bool) {
    // Keep the session stable even when the introduction is toggled mid-conversation.
    antigravity::bind_request_id_to_session(payload, &account.id);
    antigravity::prepend_chat_identity(payload, model, enabled);
}

pub(super) async fn dispatch(
    state: &AppState,
    account: &UpstreamAccount,
    model: &str,
    payload: &mut Value,
    mode: Generation,
) -> Result<(wreq::Response, AccountSlotGuard), Failure> {
    let endpoints = mode.endpoints(state.config.read().lock_production_endpoints);
    dispatch_to(state, account, model, payload, mode, endpoints).await
}

async fn dispatch_to(
    state: &AppState,
    account: &UpstreamAccount,
    model: &str,
    payload: &mut Value,
    mode: Generation,
    endpoints: &[&str],
) -> Result<(wreq::Response, AccountSlotGuard), Failure> {
    let client = state.get_client_for_account(account).map_err(|_| {
        state.balancer.clear_probing(&account.id);
        Failure::gateway("Invalid account proxy configuration", true)
    })?;
    let (limit, pacing, jitter, fold, platform, version, arch) = {
        let cfg = state.config.read();
        (
            cfg.max_concurrent_per_account,
            cfg.request_pacing_ms,
            cfg.request_jitter,
            cfg.waf_429_fold_retry,
            cfg.resolved_platform(),
            cfg.spoof_ide_version.clone(),
            cfg.spoof_arch.clone(),
        )
    };
    let guard = state
        .balancer
        .acquire_account_slot(&account.id, limit, pacing)
        .await;
    if jitter && mode != Generation::Utility {
        tokio::time::sleep(std::time::Duration::from_millis(fastrand::u64(15..45))).await;
    }
    let headers = |token: &str| {
        let build = if mode == Generation::Stream {
            build_upstream_headers
        } else {
            build_upstream_headers_json
        };
        let mut headers = build(token, platform, &version, &arch, model);
        apply_user_project_header(&mut headers, account.project_id.as_deref());
        headers
    };
    let mut fresh: Option<String> = None;
    for (index, endpoint) in endpoints.iter().enumerate() {
        loop {
            // A request can wait for a slot while another request disables this account.
            if state.config.read().accounts.iter().any(|a| a.id == account.id && a.status == "ERROR") {
                state.balancer.clear_probing(&account.id);
                return Err(Failure::gateway("Account disabled while waiting for upstream", false));
            }
            let token = fresh.as_deref().unwrap_or(&account.api_key);
            let allow_fold = fold && mode != Generation::Utility && fresh.is_none();
            let outcome = match post_upstream_with_waf_retry(
                &client,
                endpoint,
                headers(token),
                payload,
                allow_fold,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(e) if e.is_connect() && index + 1 < endpoints.len() => break,
                Err(_) => {
                    state.balancer.clear_probing(&account.id);
                    return Err(Failure::gateway(
                        "Antigravity upstream connection failure",
                        true,
                    ));
                }
            };
            let (status, delay, body) = match outcome {
                UpstreamOutcome::Response(response) => {
                    let status = response.status();
                    if status.is_success() {
                        state.balancer.record_success(&account.id);
                        return Ok((response, guard));
                    }
                    if status == StatusCode::NOT_FOUND && index + 1 < endpoints.len() {
                        break;
                    }
                    let delay = response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(retry_after);
                    let body = response.text().await.unwrap_or_default();
                    (status, delay, body)
                }
                UpstreamOutcome::ErrorBody {
                    status,
                    headers: resp_headers,
                    body,
                } => {
                    let delay = resp_headers
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(retry_after);
                    (status, delay, body)
                }
            };
            if fresh.is_none() && account.refresh_token.is_some() && may_refresh(status, &body) {
                match refresh_account_token(state, account).await {
                    Ok(token) => {
                        fresh = Some(token);
                        continue;
                    }
                    Err(RefreshError::Unavailable) => {
                        state.balancer.clear_probing(&account.id);
                        return Err(Failure::gateway("Account token refresh unavailable", true));
                    }
                    Err(RefreshError::Rejected) => {}
                }
            }
            state.balancer.clear_probing(&account.id);
            let message = antigravity::extract_clean_error_message(&body);
            let auth = super::record_upstream_failure_and_lockout(
                state,
                account,
                Some(model),
                status,
                &body,
                &message,
                delay,
            );
            let retryable = may_failover(status, &body, auth);
            return Err(Failure {
                status,
                body,
                message,
                auth,
                retryable,
            });
        }
    }
    state.balancer.clear_probing(&account.id);
    Err(Failure::gateway("No upstream endpoint configured", false))
}

/// Shared non-streaming upstream executor for `v1internal:generateContent` with automatic OAuth refresh, 429 failover, and balancer telemetry.
pub(crate) async fn execute_generate_content(
    state: &AppState,
    model_hint: &str,
    build_payload: impl Fn(&UpstreamAccount) -> Value,
) -> Result<(Value, String), (StatusCode, String)> {
    let session_id = uuid::Uuid::new_v4().to_string();
    let failover_enabled = state.config.read().failover_on_429;
    let max_attempts = if failover_enabled { 5 } else { 1 };
    let mut excluded_ids: Vec<String> = Vec::new();
    let mut final_err: Option<(StatusCode, String)> = None;

    for _attempt in 0..max_attempts {
        let account = {
            let cfg = state.config.read();
            match state.balancer.select_account_excluding(
                &cfg,
                model_hint,
                Some(&session_id),
                &excluded_ids,
            ) {
                Ok(acc) => acc,
                Err(e) => {
                    if let Some(prev) = final_err {
                        return Err(prev);
                    }
                    let status = match e {
                        crate::proxy::balancer::RoutingError::NoAccounts => {
                            StatusCode::SERVICE_UNAVAILABLE
                        }
                        _ => StatusCode::TOO_MANY_REQUESTS,
                    };
                    return Err((status, format!("{}", e)));
                }
            }
        };
        excluded_ids.push(account.id.clone());

        let mut payload = build_payload(&account);
        antigravity::align_official_envelope(&mut payload);
        match dispatch(
            state,
            &account,
            model_hint,
            &mut payload,
            Generation::Utility,
        )
        .await
        {
            Ok((response, _slot)) => {
                let parsed = response.json::<Value>().await.map_err(|_| {
                    let error =
                        Failure::gateway("Invalid JSON response from Antigravity upstream", false);
                    (error.status, error.formatted(state))
                })?;
                return Ok((parsed, account.name));
            }
            Err(error) => {
                let result = (error.status, error.formatted(state));
                if !failover_enabled || !error.retryable {
                    return Err(result);
                }
                final_err = Some(result);
            }
        }
    }

    Err(final_err.unwrap_or((
        StatusCode::BAD_GATEWAY,
        "Network error reaching Antigravity upstream".to_string(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};

    #[tokio::test]
    async fn local_receiver_checks_serialized_chat_and_headers() {
        use axum::{http::HeaderMap, routing::post, Json, Router};
        use serde_json::json;
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let router = Router::new().route(
            "/generate",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let tx = tx.clone();
                async move {
                    tx.send((headers, body)).await.unwrap();
                    Json(json!({}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/generate", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let account = UpstreamAccount {
            id: "local-test".into(),
            api_key: "fixture".into(),
            project_id: Some("aicode-consumers".into()),
            ..Default::default()
        };
        let cfg = crate::config::AppConfig {
            request_jitter: false,
            request_pacing_ms: 0,
            ..Default::default()
        };
        let state = AppState {
            config: Arc::new(parking_lot::RwLock::new(cfg)),
            stats: Arc::new(crate::proxy::stats::ProxyStats::in_memory()),
            balancer: Arc::new(crate::proxy::balancer::LoadBalancer::new()),
            http_client: wreq::Client::new(),
            cfg_version: Default::default(),
            proxy_clients: Default::default(),
        };
        let model = "gemini-3-flash";
        let request = json!({"system":"Keep this.","messages":[{"role":"user","content":"Hello"}]});
        let original =
            antigravity::build_antigravity_payload_from_claude(&request, model, None, None);
        let mut session = None;
        for enabled in [true, false] {
            let mut payload = original.clone();
            prepare_chat(&mut payload, &account, model, enabled);
            let result = dispatch_to(
                &state,
                &account,
                model,
                &mut payload,
                Generation::Stream,
                &[&endpoint],
            )
            .await;
            assert!(result.is_ok());
            let (headers, body) = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                headers["user-agent"],
                antigravity::get_official_hub_user_agent()
            );
            assert_eq!(headers["accept-encoding"], "gzip");
            assert_eq!(headers["content-type"], "application/json");
            assert!(!headers.contains_key("accept"));
            assert!(!headers.contains_key("x-goog-user-project"));
            assert_eq!(body, payload);
            let inner = &body["request"];
            let parts = inner["systemInstruction"]["parts"].as_array().unwrap();
            assert_eq!(parts.len(), if enabled { 2 } else { 1 });
            if enabled {
                assert_eq!(parts[0]["text"], antigravity::CHAT_IDENTITY);
            }
            assert_eq!(parts.last().unwrap()["text"], "Keep this.");
            assert_eq!(inner["contents"], original["request"]["contents"]);
            let id = inner["sessionId"].as_str().unwrap().to_string();
            assert_eq!(session.get_or_insert(id.clone()), &id);
        }
        server.abort();
    }

    #[tokio::test]
    async fn dispatch_retries_only_routing_misses_and_refreshable_auth() {
        use axum::{http::HeaderMap, routing::post, Router};
        let attempts = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let log = attempts.clone();
        let router = Router::new().route(
            "/{kind}",
            post(move |uri: axum::http::Uri, headers: HeaderMap| {
                let log = log.clone();
                async move {
                    let token = headers["authorization"].to_str().unwrap();
                    log.lock().push((uri.path().to_string(), token.to_string()));
                    let status = match uri.path() {
                        "/missing" => StatusCode::NOT_FOUND,
                        "/invalid" => StatusCode::BAD_REQUEST,
                        "/limited" => StatusCode::TOO_MANY_REQUESTS,
                        "/refresh" if token == "Bearer old" => StatusCode::UNAUTHORIZED,
                        _ => StatusCode::OK,
                    };
                    (status, [("retry-after", "47")], "{}")
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut account = UpstreamAccount {
            api_key: "old".into(),
            refresh_token: Some("mock".into()),
            ..Default::default()
        };
        let mut current = account.clone();
        current.api_key = "new".into();
        let cfg = crate::config::AppConfig {
            accounts: vec![current],
            max_concurrent_per_account: 1,
            request_pacing_ms: 0,
            request_jitter: false,
            cooldown_on_429: true,
            auto_rotate_fp_on_limit: false,
            waf_429_fold_retry: true,
            ..Default::default()
        };
        let state = AppState {
            config: Arc::new(parking_lot::RwLock::new(cfg)),
            stats: Arc::new(crate::proxy::stats::ProxyStats::in_memory()),
            balancer: Arc::new(crate::proxy::balancer::LoadBalancer::new()),
            http_client: wreq::Client::new(),
            cfg_version: Default::default(),
            proxy_clients: Default::default(),
        };
        let mut body = serde_json::json!({"request":{"systemInstruction":{"parts":[{"text":"hello"}]},"contents":[{"role":"user","parts":[{"text":"test"}]}]}});
        let first = format!("{base}/missing");
        let second = format!("{base}/refresh");
        let (_, slot) = dispatch_to(
            &state,
            &account,
            "test",
            &mut body,
            Generation::Stream,
            &[&first, &second],
        )
        .await
        .ok()
        .unwrap();
        assert_eq!(
            *attempts.lock(),
            [
                ("/missing".into(), "Bearer old".into()),
                ("/refresh".into(), "Bearer old".into()),
                ("/refresh".into(), "Bearer new".into())
            ]
        );
        assert!(tokio::time::timeout(
            Duration::from_millis(10),
            state.balancer.acquire_account_slot(&account.id, 1, 0)
        )
        .await
        .is_err());
        drop(slot);
        account.refresh_token = None;
        for (path, status) in [("invalid", 400), ("limited", 429)] {
            attempts.lock().clear();
            let url = format!("{base}/{path}");
            let error = dispatch_to(
                &state,
                &account,
                "test",
                &mut body,
                Generation::Stream,
                &[&url, &second],
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.status.as_u16(), status);
            assert_eq!(attempts.lock().len(), 1);
            assert_eq!(error.retryable, status == 429);
        }
        assert!(matches!(
            state.balancer.get_health_status(&account.id).2,
            Some(45..=47)
        ));
        assert!(body["request"]["systemInstruction"].is_object());
        attempts.lock().clear();
        state.config.write().accounts[0].status = "ERROR".into();
        let failure = dispatch_to(&state, &account, "test", &mut body, Generation::Stream, &[&second])
            .await.err().unwrap();
        assert!(!failure.retryable);
        assert!(attempts.lock().is_empty());
        server.abort();
    }

    #[test]
    fn account_actions_stop_before_other_accounts() {
        for reason in ["Verify your account", "VALIDATION_REQUIRED", "Submit an appeal", "TOS_VIOLATION"] {
            assert!(!may_refresh(StatusCode::FORBIDDEN, reason));
            assert!(!may_failover(StatusCode::FORBIDDEN, reason, true));
            assert!(!may_failover(StatusCode::SERVICE_UNAVAILABLE, reason, true));
        }
        assert!(may_failover(StatusCode::TOO_MANY_REQUESTS, "quota", false));
    }

    #[test]
    fn routing_preserves_stream_for_buffered_chat() {
        assert!(Generation::for_chat("gemini", false) == Generation::Stream);
        assert!(Generation::for_chat("web-search", false) == Generation::Json);
        assert!(Generation::for_chat("web-search", true) == Generation::Stream);
        for mode in [Generation::Stream, Generation::Json, Generation::Utility] {
            assert_eq!(mode.endpoints(true), &mode.endpoints(false)[..1]);
        }
    }

    #[test]
    fn refresh_only_expired_credentials() {
        assert!(may_refresh(StatusCode::UNAUTHORIZED, "expired"));
        for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            assert!(!may_refresh(status, "VALIDATION_REQUIRED"));
            assert!(!may_refresh(status, "TOS_VIOLATION"));
        }
        assert!(!may_refresh(StatusCode::TOO_MANY_REQUESTS, ""));
    }

    #[test]
    fn retry_after_handles_http_dates_and_seconds() {
        assert_eq!(retry_after(" 42 "), Some(42));
        assert_eq!(retry_after("invalid"), None);
        let future = chrono::Utc::now() + chrono::Duration::seconds(90);
        assert!(matches!(
            retry_after(&future.format("%a, %d %b %Y %T GMT").to_string()),
            Some(88..=90)
        ));
    }
}
