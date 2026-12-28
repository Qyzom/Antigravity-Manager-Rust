use super::{format_amr_error_message, model_rejection_message, AppState, upstream::{dispatch, Generation}};
use crate::proxy::router::parse_model_and_reasoning;
use crate::proxy::stream::{pass_through_stream, StreamLoggingContext};
use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use std::time::Instant;

pub(super) async fn claude_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let start_time = Instant::now();
    let model = payload
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or("unknown")
        .to_string();

    let header_session = headers
        .get("x-session-id")
        .or_else(|| headers.get("session-id"))
        .or_else(|| headers.get("conversation-id"))
        .and_then(|h| h.to_str().ok());

    let session_id = if let Some(sid) = header_session {
        format!("hdr-{}", sid)
    } else if let Some(uid) = payload
        .get("metadata")
        .and_then(|m| m.get("user_id"))
        .and_then(|u| u.as_str())
    {
        format!("usr-{}", uid)
    } else {
        use std::hash::Hasher;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        if let Some(sys) = payload.get("system").and_then(|s| s.as_str()) {
            hasher.write(b"[sys]");
            hasher.write(sys.as_bytes());
        }
        if let Some(msgs) = payload.get("messages").and_then(|m| m.as_array()) {
            if let Some(first_user) = msgs
                .iter()
                .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
            {
                let content_str = first_user
                    .get("content")
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                hasher.write(b"[u1]");
                hasher.write(content_str.as_bytes());
            }
        }
        format!("ctx-{:016x}", hasher.finish())
    };

    if !state.config.read().is_model_enabled(&model) {
        let (lang, standardized, raw) = {
            let c = state.config.read();
            (
                c.language.clone(),
                c.standardized_error_handling,
                model_rejection_message(&c, &model),
            )
        };
        let msg = format_amr_error_message(&raw, StatusCode::FORBIDDEN, &lang, standardized);
        state.stats.record_detailed_request(
            "POST",
            "/v1/messages",
            &model,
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
                "type": "error",
                "error": {
                    "type": "model_disabled",
                    "message": msg
                }
            })),
        )
            .into_response();
    }

    let selected_account = {
        let cfg = state.config.read();
        state
            .balancer
            .select_account(&cfg, &model, Some(&session_id))
    };

    let initial_account = match selected_account {
        Ok(acc) if !acc.api_key.is_empty() => acc,
        Ok(_) => {
            let err_msg = "Account has empty API token in AMR";
            state.stats.record_detailed_request(
                "POST",
                "/v1/messages",
                &model,
                502,
                0,
                start_time.elapsed().as_millis() as u64,
                "Dispatcher",
                "",
                "",
                &payload.to_string(),
                err_msg,
                Some(err_msg),
            );
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"type": "error", "error": {"type": "authentication_error", "message": err_msg}})),
            ).into_response();
        }
        Err(e) => {
            let lat = start_time.elapsed().as_millis() as u64;
            let status = match e {
                crate::proxy::balancer::RoutingError::NoAccounts => StatusCode::SERVICE_UNAVAILABLE,
                crate::proxy::balancer::RoutingError::ModelNotAvailable { .. } => StatusCode::NOT_FOUND,
                _ => StatusCode::TOO_MANY_REQUESTS,
            };
            let (lang, standardized, notify_err) = {
                let c = state.config.read();
                (c.language.clone(), c.standardized_error_handling, c.notify_on_errors)
            };
            if notify_err && status == StatusCode::SERVICE_UNAVAILABLE {
                crate::notify_error_throttled(
                    "AMR Service Unavailable",
                    &format!("No active upstream accounts available for {}", model),
                );
            }
            let raw = format!("{}", e);
            let msg = format_amr_error_message(&raw, status, &lang, standardized);
            state.stats.record_detailed_request(
                "POST",
                "/v1/messages",
                &model,
                status.as_u16(),
                0,
                lat,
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
                    "type": "error",
                    "error": {
                        "type": "rate_limit_error",
                        "message": msg
                    }
                })),
            )
                .into_response();
        }
    };

    let (mut resp, mut should_failover) =
        execute_claude_request(&state, &payload, &initial_account, &model, start_time).await;

    if should_failover && state.config.read().failover_on_429 {
        let mut excluded_ids = vec![initial_account.id.clone()];
        let max_failovers = state.config.read().accounts.len().saturating_sub(1).min(8);

        for _ in 0..max_failovers {
            let next_acc_opt = {
                let cfg = state.config.read();
                state
                    .balancer
                    .select_account_excluding(&cfg, &model, Some(&session_id), &excluded_ids)
                    .ok()
            };

            let Some(next_acc) = next_acc_opt else {
                break;
            };
            excluded_ids.push(next_acc.id.clone());

            log::info!(
                "Claude Messages failover (429/Auth): rotating to {}",
                next_acc.name
            );
            let (retry_resp, retry_failover) =
                execute_claude_request(&state, &payload, &next_acc, &model, start_time).await;
            resp = retry_resp;
            should_failover = retry_failover;
            if !should_failover {
                break;
            }
        }
    }

    resp
}

async fn execute_claude_request(
    state: &AppState,
    payload: &Value,
    account: &crate::config::UpstreamAccount,
    requested_model: &str,
    start_time: Instant,
) -> (Response, bool) {
    let is_streaming = payload
        .get("stream")
        .and_then(|s| s.as_bool())
        .unwrap_or(false);

    let claude_effort = payload
        .get("thinking")
        .and_then(|t| {
            t.get("effort")
                .or_else(|| t.get("type"))
                .and_then(|v| v.as_str())
        })
        .or_else(|| payload.get("reasoning_effort").and_then(|v| v.as_str()))
        .or_else(|| payload.get("reasoningEffort").and_then(|v| v.as_str()));

    let (base_clean, reasoning_effort) = parse_model_and_reasoning(
        requested_model,
        claude_effort,
    );
    let (target_model, mut effective_effort) =
        crate::proxy::router::resolve_model_with_effort(&base_clean, account, reasoning_effort);
    if effective_effort.is_none() {
        let mode = state.config.read().default_reasoning_mode.clone();
        effective_effort = match mode.as_str() {
            "off" => Some(crate::proxy::router::ReasoningEffort::Off),
            "low" => Some(crate::proxy::router::ReasoningEffort::Low),
            "medium" => Some(crate::proxy::router::ReasoningEffort::Medium),
            "high" => Some(crate::proxy::router::ReasoningEffort::High),
            _ => None,
        };
    }
    let mut effort_str = match effective_effort {
        Some(crate::proxy::router::ReasoningEffort::Off) => "off",
        Some(crate::proxy::router::ReasoningEffort::Low) => "low",
        Some(crate::proxy::router::ReasoningEffort::Medium) => "medium",
        Some(crate::proxy::router::ReasoningEffort::High) => "high",
        None => "default",
    };

    if account.provider == "antigravity" {
        if state.config.read().thinking_off_to_low
            && effective_effort == Some(crate::proxy::router::ReasoningEffort::Off)
        {
            effective_effort = Some(crate::proxy::router::ReasoningEffort::Low);
            effort_str = "low";
        }
        let mut payload_json = crate::proxy::antigravity::build_antigravity_payload_from_claude(
            payload,
            &target_model,
            account.project_id.as_deref(),
            effective_effort,
        );

        crate::proxy::antigravity::bind_request_id_to_session(&mut payload_json, &account.id);
        let mode = Generation::for_chat(&target_model, is_streaming);
        let (res, _slot_guard) = match dispatch(state, account, &target_model, &mut payload_json, mode).await {
            Ok(success) => success,
            Err(failure) => {
                let status = failure.status;
                let is_auth_error = failure.auth;
                let error_msg = failure.message;
                let err_text = failure.body;
                let lat = start_time.elapsed().as_millis() as u64;
                let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
                state.stats.record_detailed_request(
                    "POST",
                    "/v1/messages",
                    requested_model,
                    status.as_u16(),
                    0,
                    lat,
                    &account.name,
                    effort_str,
                    "Content-Type: application/json",
                    &req_body_str,
                    &err_text,
                    Some(&error_msg),
                );

                let return_status = if is_auth_error {
                    StatusCode::BAD_GATEWAY
                } else {
                    status
                };

                let (lang, standardized) = {
                    let c = state.config.read();
                    (c.language.clone(), c.standardized_error_handling)
                };
                let formatted_msg = format_amr_error_message(&error_msg, return_status, &lang, standardized);

                return (
                    (
                        return_status,
                        Json(json!({
                            "type": "error",
                            "error": {
                                "type": "api_error",
                                "message": formatted_msg
                            }
                        })),
                    )
                        .into_response(),
                    failure.retryable,
                );
            }
        };
        if is_streaming {
            let stream_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            let log_ctx = StreamLoggingContext {
                stats: state.stats.clone(),
                method: "POST",
                path: "/v1/messages (stream)",
                model: requested_model.to_string(),
                account_name: account.name.clone(),
                reasoning_effort: effort_str.to_string(),
                request_headers: "Content-Type: application/json; Accept: text/event-stream"
                    .to_string(),
                request_body: req_body_str,
                start_time,
            };
            let mapped_stream = crate::proxy::stream::process_antigravity_to_claude_stream(
                Box::pin(res.bytes_stream()),
                stream_id,
                target_model,
                Some(log_ctx),
            );

            let r = Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-cache, no-transform")
                .header(header::CONNECTION, "keep-alive")
                .header("x-accel-buffering", "no")
                .header("anthropic-version", "2023-06-01")
                .body(Body::from_stream(crate::proxy::stream::attach_slot_guard(
                    mapped_stream,
                    _slot_guard,
                )))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            (r, false)
        } else {
            let body_text = res.text().await.unwrap_or_default();
            let merged = crate::proxy::server::merge_sse_or_json_response(&body_text);
            if !super::upstream::valid_generation(&merged) {
                let message = super::upstream::invalid_generation_message(state, "/v1/messages", requested_model, start_time);
                return ((StatusCode::BAD_GATEWAY, Json(json!({"type":"error","error":{"type":"api_error","message":message}}))).into_response(), false);
            }
            let claude_resp =
                crate::proxy::antigravity::convert_antigravity_response_to_claude(&merged, &target_model);
            let thinking = merged["usageMetadata"]["thoughtsTokenCount"].as_u64().unwrap_or_else(|| {
                claude_resp["content"].as_array().into_iter().flatten()
                    .filter_map(|block| block["thinking"].as_str())
                    .map(|text| text.chars().count() as u64).sum::<u64>().div_ceil(4)
            });
            let in_tok = claude_resp
                .pointer("/usage/input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let out_tok = claude_resp
                .pointer("/usage/output_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let cached_tok = claude_resp
                .pointer("/usage/cache_read_input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            let lat = start_time.elapsed().as_millis() as u64;
            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            let resp_body_str = serde_json::to_string_pretty(&claude_resp).unwrap_or_default();
            let is_safety_block = claude_resp.get("stop_reason").and_then(|v| v.as_str()) == Some("refusal");
            if is_safety_block {
                let (lang, standardized) = {
                    let c = state.config.read();
                    (c.language.clone(), c.standardized_error_handling)
                };
                let safety_msg = format_amr_error_message(
                    "safety_block: Model aborted generation due to its built-in safety filter (content_filter).",
                    StatusCode::UNPROCESSABLE_ENTITY,
                    &lang,
                    standardized,
                );
                state.stats.record_detailed_request_full(
                    "POST",
                    "/v1/messages",
                    requested_model,
                    422,
                    in_tok.saturating_add(out_tok).saturating_add(thinking),
                    in_tok,
                    out_tok,
                    cached_tok,
                    lat,
                    &account.name,
                    effort_str,
                    "Content-Type: application/json",
                    &req_body_str,
                    &resp_body_str,
                    Some(&safety_msg),
                );
                if standardized {
                    return (
                        (
                            StatusCode::UNPROCESSABLE_ENTITY,
                            Json(json!({
                                "type": "error",
                                "error": {
                                    "type": "content_filter",
                                    "message": safety_msg
                                }
                            })),
                        )
                            .into_response(),
                        false,
                    );
                }
            } else {
                state.stats.record_detailed_request_full(
                    "POST",
                    "/v1/messages",
                    requested_model,
                    200,
                    in_tok.saturating_add(out_tok).saturating_add(thinking),
                    in_tok,
                    out_tok,
                    cached_tok,
                    lat,
                    &account.name,
                    effort_str,
                    "Content-Type: application/json",
                    &req_body_str,
                    &resp_body_str,
                    None,
                );
            }

            let mut response = Json(claude_resp).into_response();
            if let Ok(v) = "2023-06-01".parse() {
                response.headers_mut().insert("anthropic-version", v);
            }
            (response, false)
        }
    } else {
        // Direct Anthropic API pass-through
        let mut req_headers = wreq::header::HeaderMap::new();
        if let Ok(v) = account.api_key.parse() {
            req_headers.insert("x-api-key", v);
        }
        if let Ok(v) = "2023-06-01".parse() {
            req_headers.insert("anthropic-version", v);
        }
        if let Ok(v) = "application/json".parse() {
            req_headers.insert(header::CONTENT_TYPE, v);
        }

        let upstream_url = format!("{}/v1/messages", account.base_url.trim_end_matches('/'));
        let (max_concurrent, pacing_ms) = {
            let cfg = state.config.read();
            (cfg.max_concurrent_per_account, cfg.request_pacing_ms)
        };
        let slot_guard = state.balancer
            .acquire_account_slot(&account.id, max_concurrent, pacing_ms)
            .await;

        let client = match state.get_client_for_account(account) {
            Ok(client) => client,
            Err(_) => return (super::proxy_client_error(state), true),
        };
        let res = match client
            .post(&upstream_url)
            .headers(req_headers)
            .json(payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let lat = start_time.elapsed().as_millis() as u64;
                state
                    .stats
                    .record_request("POST", "/v1/messages", requested_model, 502, 0, lat);
                return ((StatusCode::BAD_GATEWAY, Json(json!({"type": "error", "error": {"type": "api_error", "message": e.to_string()}}))).into_response(), false);
            }
        };

        let status = res.status();
        let is_429 = status == StatusCode::TOO_MANY_REQUESTS;
        let is_auth = status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN;

        if is_streaming && status.is_success() {
            state.balancer.record_success(&account.id);
            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            let log_ctx = StreamLoggingContext {
                stats: state.stats.clone(),
                method: "POST",
                path: "/v1/messages (stream)",
                model: requested_model.to_string(),
                account_name: account.name.clone(),
                reasoning_effort: effort_str.to_string(),
                request_headers: "Content-Type: application/json; Accept: text/event-stream"
                    .to_string(),
                request_body: req_body_str,
                start_time,
            };
            let stream = pass_through_stream(Box::pin(res.bytes_stream()), Some(log_ctx));

            let r = Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-cache, no-transform")
                .header(header::CONNECTION, "keep-alive")
                .header("x-accel-buffering", "no")
                .body(Body::from_stream(crate::proxy::stream::attach_slot_guard(
                    stream,
                    slot_guard,
                )))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            (r, false)
        } else {
            let text = res.text().await.unwrap_or_default();
            let lat = start_time.elapsed().as_millis() as u64;
            if status.is_success() {
                state.balancer.record_success(&account.id);
            } else {
                let clean = crate::proxy::antigravity::extract_clean_error_message(&text);
                crate::proxy::server::record_upstream_failure_and_lockout(
                    state,
                    account,
                    Some(requested_model),
                    status,
                    &text,
                    &clean,
                    None,
                );
            }
            let (total, input, output, cached) = if status.is_success() {
                super::openai_handler::direct_usage(&text, true)
            } else {
                (0, 0, 0, 0)
            };
            state.stats.record_detailed_request_full(
                "POST", "/v1/messages", requested_model, status.as_u16(),
                total, input, output, cached, lat, &account.name, effort_str, "", "", "", None,
            );
            let mut resp = (status, text).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("application/json"),
            );
            (resp, is_429 || is_auth)
        }
    }
}


#[cfg(test)]
mod slot_tests {
    use super::*;
    use std::{sync::{atomic::AtomicU64, Arc}, time::Duration};

    #[tokio::test]
    async fn direct_claude_stream_holds_account_slot() {
        let router = axum::Router::new()
            .route("/v1/messages", axum::routing::post(|| async { "data: [DONE]\n\n" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let cfg = crate::config::AppConfig { max_concurrent_per_account: 1, request_pacing_ms: 0, ..Default::default() };
        let state = AppState {
            config: Arc::new(parking_lot::RwLock::new(cfg)),
            stats: Arc::new(crate::proxy::stats::ProxyStats::new()),
            balancer: Arc::new(crate::proxy::balancer::LoadBalancer::new()),
            http_client: wreq::Client::new(),
            cfg_version: Arc::new(AtomicU64::new(0)),
            proxy_clients: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
        };
        let payload = json!({"model": "test-model", "messages": [{"role": "user", "content": "Hi"}], "stream": true});
        let account = crate::config::UpstreamAccount {
            id: "anthropic".into(), provider: "anthropic".into(), api_key: "test-key".into(),
            base_url: format!("http://{}", address), ..Default::default()
        };
        let (response, _) = execute_claude_request(&state, &payload, &account, "test-model", Instant::now()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(tokio::time::timeout(Duration::from_millis(20), state.balancer.acquire_account_slot(&account.id, 1, 0)).await.is_err());
        drop(response);
        assert!(tokio::time::timeout(Duration::from_secs(1), state.balancer.acquire_account_slot(&account.id, 1, 0)).await.is_ok());
        server.abort();
    }
}
