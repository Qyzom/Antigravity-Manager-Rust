use super::{format_amr_error_message, model_rejection_message, upstream::dispatch_chat, AppState};
use super::apply_fingerprint;
use crate::proxy::mappers::claude::ClaudeMessageResponse;
use crate::proxy::mappers::openai::*;
use crate::proxy::router::{
    convert_claude_response_to_openai, convert_openai_to_claude, parse_model_and_reasoning,
    ReasoningEffort,
};
use crate::proxy::stream::{
    pass_through_stream, process_claude_to_openai_stream, StreamLoggingContext,
};
use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use std::time::Instant;

/// Extract provider-reported usage without inventing token counts when it is absent.
pub(super) fn direct_usage(text: &str, anthropic: bool) -> (u64, u64, u64, u64) {
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let usage = &value["usage"];
    let number = |name| usage.get(name).and_then(|v| v.as_u64()).unwrap_or(0);
    let (input, output, cached) = if anthropic {
        (number("input_tokens"), number("output_tokens"), number("cache_read_input_tokens"))
    } else {
        (number("prompt_tokens"), number("completion_tokens"), usage.pointer("/prompt_tokens_details/cached_tokens").and_then(|v| v.as_u64()).unwrap_or(0))
    };
    let total = if anthropic { input.saturating_add(output) } else { usage.get("total_tokens").and_then(|v| v.as_u64()).unwrap_or_else(|| input.saturating_add(output)) };
    (total, input, output, cached)
}

pub(super) async fn chat_completions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<OpenAIChatRequest>,
) -> Response {
    let start_time = Instant::now();
    let requested_model = payload.model.clone();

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
            "/v1/chat/completions",
            &requested_model,
            403,
            0,
            0,
            "Dispatcher",
            payload.reasoning_effort.as_deref().unwrap_or(""),
            "",
            &serde_json::to_string(&payload).unwrap_or_default(),
            &msg,
            Some(&msg),
        );
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": {
                    "message": msg,
                    "type": "model_disabled",
                    "code": 403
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

    let session_id =
        crate::proxy::balancer::LoadBalancer::extract_session_fingerprint(&payload, header_session);

    let selected_account = {
        let cfg = state.config.read();
        state
            .balancer
            .select_account(&cfg, &requested_model, Some(&session_id))
    };

    let initial_account = match selected_account {
        Ok(acc) if !acc.api_key.is_empty() => acc,
        Ok(_) => {
            let err_msg = "Active upstream account has empty API token in AMR. Please connect an account in AMR.";
            state.stats.record_detailed_request(
                "POST",
                "/v1/chat/completions",
                &requested_model,
                502,
                0,
                start_time.elapsed().as_millis() as u64,
                "Dispatcher",
                payload.reasoning_effort.as_deref().unwrap_or(""),
                "",
                &serde_json::to_string(&payload).unwrap_or_default(),
                err_msg,
                Some(err_msg),
            );
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": {"message": err_msg, "type": "upstream_error", "code": "upstream_account_missing_token"}})),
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
                    &format!("No active upstream accounts available for {}", requested_model),
                );
            }
            let raw = format!("{}", e);
            let msg = format_amr_error_message(&raw, status, &lang, standardized);
            state.stats.record_detailed_request(
                "POST",
                "/v1/chat/completions",
                &requested_model,
                status.as_u16(),
                0,
                lat,
                "Dispatcher",
                payload.reasoning_effort.as_deref().unwrap_or(""),
                "",
                &serde_json::to_string(&payload).unwrap_or_default(),
                &msg,
                Some(&msg),
            );
            return (
                status,
                Json(json!({
                    "error": {
                        "message": msg,
                        "type": "routing_error",
                        "code": match e {
                            crate::proxy::balancer::RoutingError::ClaudeQuotaExhausted { .. } => "claude_quota_exhausted",
                            crate::proxy::balancer::RoutingError::GeminiQuotaExhausted { .. } => "gemini_quota_exhausted",
                            crate::proxy::balancer::RoutingError::ModelNotAvailable { .. } => "model_not_found",
                            _ => "no_route_available"
                        }
                    }
                })),
            ).into_response();
        }
    };

    let (mut resp, mut should_failover) = execute_chat_request(
        &state,
        &payload,
        &initial_account,
        &requested_model,
        start_time,
    )
    .await;

    if should_failover && state.config.read().failover_on_429 {
        let mut excluded_ids = vec![initial_account.id.clone()];
        let max_failovers = state.config.read().accounts.len().saturating_sub(1).min(8);

        for _ in 0..max_failovers {
            let next_acc_opt = {
                let cfg = state.config.read();
                state
                    .balancer
                    .select_account_excluding(&cfg, &requested_model, Some(&session_id), &excluded_ids)
                    .ok()
            };

            let Some(next_acc) = next_acc_opt else {
                break;
            };
            excluded_ids.push(next_acc.id.clone());

            log::info!(
                "Automatic failover (429/Auth): rotating session to {}",
                next_acc.name
            );
            let (retry_resp, retry_failover) =
                execute_chat_request(&state, &payload, &next_acc, &requested_model, start_time)
                    .await;
            resp = retry_resp;
            should_failover = retry_failover;
            if !should_failover {
                break;
            }
        }
    }

    resp
}

async fn execute_chat_request(
    state: &AppState,
    payload: &OpenAIChatRequest,
    account: &crate::config::UpstreamAccount,
    requested_model: &str,
    start_time: Instant,
) -> (Response, bool) {
    let is_streaming = payload.stream;

    // Parse model name for reasoning suffixes or native reasoning_effort / thinking config
    let budget_str = payload
        .extra
        .get("budget_tokens")
        .or_else(|| payload.extra.get("reasoning_budget"))
        .or_else(|| payload.extra.get("thinking_budget"))
        .and_then(|v| v.as_u64())
        .map(|b| {
            if b == 0 {
                "off"
            } else if b <= 1500 {
                "low"
            } else if b <= 6000 {
                "medium"
            } else {
                "high"
            }
        });

    let native_effort = payload
        .reasoning_effort
        .as_deref()
        .or_else(|| payload.extra.get("reasoning_effort").and_then(|e| e.as_str()))
        .or_else(|| payload.extra.get("reasoningEffort").and_then(|e| e.as_str()))
        .or_else(|| {
            payload.extra.get("reasoning").and_then(|r| {
                if let Some(s) = r.as_str() {
                    Some(s)
                } else {
                    r.get("effort")
                        .or_else(|| r.get("reasoningEffort"))
                        .and_then(|e| e.as_str())
                }
            })
        })
        .or_else(|| {
            payload.extra.get("thinking").and_then(|t| {
                t.get("effort")
                    .or_else(|| t.get("type"))
                    .and_then(|typ| typ.as_str())
            })
        })
        .or(budget_str);

    let (_, reasoning_effort) = parse_model_and_reasoning(requested_model, native_effort);
    let (target_model, mut effective_effort) =
        crate::proxy::router::resolve_model_with_effort(requested_model, account, reasoning_effort);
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

    // If upstream is Antigravity (Google Cloud Code Pa), convert and forward
    if account.provider == "antigravity" {
        if state.config.read().thinking_off_to_low
            && effective_effort == Some(crate::proxy::router::ReasoningEffort::Off)
        {
            effective_effort = Some(crate::proxy::router::ReasoningEffort::Low);
            effort_str = "low";
        }
        let mut payload_json = crate::proxy::antigravity::build_antigravity_payload(
            payload,
            &target_model,
            account.project_id.as_deref(),
            effective_effort,
        );

        let (res, _slot_guard) = match dispatch_chat(state, account, &target_model, &mut payload_json, is_streaming).await {
            Ok(success) => success,
            Err(failure) => {
                let status = failure.status;
                let is_auth_error = failure.auth;
                let is_429 = status == StatusCode::TOO_MANY_REQUESTS;
                let error_msg = failure.message;
                let err_text = failure.body;
                let lat = start_time.elapsed().as_millis() as u64;
                let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
                state.stats.record_detailed_request(
                    "POST",
                    "/v1/chat/completions",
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

                let err_code = if super::is_non_retryable_auth_block(status, &err_text) {
                    "upstream_account_blocked".to_string()
                } else if is_auth_error {
                    "upstream_token_expired".to_string()
                } else if is_429 {
                    "rate_limit_exceeded".to_string()
                } else {
                    "upstream_error".to_string()
                };

                let (lang, standardized) = {
                    let c = state.config.read();
                    (c.language.clone(), c.standardized_error_handling)
                };
                let helpful_msg = if super::is_non_retryable_auth_block(status, &err_text) {
                    format_amr_error_message(&error_msg, StatusCode::FORBIDDEN, &lang, standardized)
                } else if is_auth_error {
                    let raw = format!(
                        "Upstream Google account token expired for '{}'. Upstream details: {}",
                        account.name, error_msg
                    );
                    format_amr_error_message(&raw, StatusCode::UNAUTHORIZED, &lang, standardized)
                } else {
                    format_amr_error_message(&error_msg, return_status, &lang, standardized)
                };

                return (
                    (
                        return_status,
                        Json(json!({
                            "error": {
                                "message": helpful_msg,
                                "type": "upstream_error",
                                "code": err_code
                            }
                        })),
                    )
                        .into_response(),
                    failure.retryable,
                );
            }
        };
        if is_streaming {
            let stream_id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            let log_ctx = StreamLoggingContext {
                stats: state.stats.clone(),
                method: "POST",
                path: "/v1/chat/completions (stream)",
                model: requested_model.to_string(),
                account_name: account.name.clone(),
                reasoning_effort: effort_str.to_string(),
                request_headers: "Content-Type: application/json; Accept: text/event-stream"
                    .to_string(),
                request_body: req_body_str,
                start_time,
            };
            let mapped_stream = crate::proxy::stream::process_antigravity_to_openai_stream(
                Box::pin(res.bytes_stream()),
                stream_id,
                target_model,
                Some(log_ctx),
            );

            let req_id = format!("req_{}", uuid::Uuid::new_v4().simple());
            let r = Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-cache, no-transform")
                .header(header::CONNECTION, "keep-alive")
                .header("x-accel-buffering", "no")
                .header("x-request-id", req_id)
                .header("openai-organization", "user-personal")
                .header("openai-version", "2020-10-01")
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
                let message = super::upstream::invalid_generation_message(state, "/v1/chat/completions", requested_model, start_time);
                return ((StatusCode::BAD_GATEWAY, Json(json!({"error":{"message":message,"type":"upstream_error"}}))).into_response(), false);
            }
            let thinking = merged["usageMetadata"]["thoughtsTokenCount"].as_u64().unwrap_or(0);
            let oai_resp =
                crate::proxy::antigravity::convert_antigravity_response_to_openai(&merged, &target_model);
            let in_tok = oai_resp.usage.as_ref().map(|u| u.prompt_tokens).unwrap_or(0);
            let out_tok = oai_resp.usage.as_ref().map(|u| u.completion_tokens).unwrap_or(0);
            let cached_tok = oai_resp
                .usage
                .as_ref()
                .and_then(|u| u.prompt_tokens_details.as_ref())
                .map(|d| d.cached_tokens)
                .unwrap_or(0);

            let lat = start_time.elapsed().as_millis() as u64;
            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            let resp_body_str = crate::proxy::server::lazy_pretty_json(state, &oai_resp);

            let is_safety_block = oai_resp.choices.first().map(|c| {
                let is_cf = c.finish_reason.as_deref() == Some("content_filter");
                let has_tools = c.message.tool_calls.as_ref().map(|t| !t.is_empty()).unwrap_or(false);
                let empty_content = c.message.content.as_str().unwrap_or("").trim().is_empty();
                let has_reasoning = c.message.reasoning_content.as_deref().map(|r| !r.is_empty()).unwrap_or(false);
                is_cf || (!has_tools && empty_content && has_reasoning)
            }).unwrap_or(false);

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
                    "/v1/chat/completions",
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
                                "error": {
                                    "message": safety_msg,
                                    "type": "content_filter",
                                    "code": "content_filter"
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
                    "/v1/chat/completions",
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

            let req_id = format!("req_{}", uuid::Uuid::new_v4().simple());
            let mut response = Json(oai_resp).into_response();
            if let Ok(v) = req_id.parse() {
                response.headers_mut().insert("x-request-id", v);
            }
            if let Ok(v) = "user-personal".parse() {
                response.headers_mut().insert("openai-organization", v);
            }
            if let Ok(v) = lat.to_string().parse() {
                response.headers_mut().insert("openai-processing-ms", v);
            }
            if let Ok(v) = "2020-10-01".parse() {
                response.headers_mut().insert("openai-version", v);
            }
            (response, false)
        }
    } else if account.provider == "anthropic" {
        let claude_req = convert_openai_to_claude(payload, &target_model, reasoning_effort);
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
            .json(&claude_req)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let lat = start_time.elapsed().as_millis() as u64;
                state.stats.record_request(
                    "POST",
                    "/v1/chat/completions",
                    requested_model,
                    502,
                    0,
                    lat,
                );
                return ((StatusCode::BAD_GATEWAY, Json(json!({"error": {"message": format!("Upstream connection error: {}", e)}}))).into_response(), false);
            }
        };

        let status = res.status();
        let is_429 = status == StatusCode::TOO_MANY_REQUESTS;
        if !status.is_success() {
            let err_text = res.text().await.unwrap_or_default();
            let lat = start_time.elapsed().as_millis() as u64;

            let error_msg = crate::proxy::antigravity::extract_clean_error_message(&err_text);

            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            state.stats.record_detailed_request(
                "POST",
                "/v1/chat/completions",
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

            let is_auth_error = crate::proxy::server::record_upstream_failure_and_lockout(
                state,
                account,
                Some(requested_model),
                status,
                &err_text,
                &error_msg,
                None,
            );

            let return_status = if is_auth_error {
                StatusCode::BAD_GATEWAY
            } else {
                status
            };

            let err_code = if is_auth_error {
                "upstream_token_expired".to_string()
            } else if is_429 {
                "rate_limit_exceeded".to_string()
            } else {
                "upstream_error".to_string()
            };

            let (lang, standardized) = {
                let c = state.config.read();
                (c.language.clone(), c.standardized_error_handling)
            };
            let helpful_msg = if is_auth_error {
                let raw = format!(
                    "Upstream Google account token expired for '{}'. Upstream details: {}",
                    account.name, error_msg
                );
                format_amr_error_message(&raw, StatusCode::UNAUTHORIZED, &lang, standardized)
            } else {
                format_amr_error_message(&error_msg, return_status, &lang, standardized)
            };

            return (
                (
                    return_status,
                    Json(json!({
                        "error": {
                            "message": helpful_msg,
                            "type": "upstream_error",
                            "code": err_code
                        }
                    })),
                )
                    .into_response(),
                !super::is_non_retryable_auth_block(status, &err_text)
                    && (is_429 || is_auth_error || status.is_server_error()),
            );
        }

        if is_streaming {
            state.balancer.record_success(&account.id);
            let stream_id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            let log_ctx = StreamLoggingContext {
                stats: state.stats.clone(),
                method: "POST",
                path: "/v1/chat/completions (stream)",
                model: requested_model.to_string(),
                account_name: account.name.clone(),
                reasoning_effort: effort_str.to_string(),
                request_headers: "Content-Type: application/json; Accept: text/event-stream"
                    .to_string(),
                request_body: req_body_str,
                start_time,
            };
            let mapped_stream = process_claude_to_openai_stream(
                Box::pin(res.bytes_stream()),
                stream_id,
                target_model,
                Some(log_ctx),
            );

            let req_id = format!("req_{}", uuid::Uuid::new_v4().simple());
            let r = Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-cache, no-transform")
                .header(header::CONNECTION, "keep-alive")
                .header("x-accel-buffering", "no")
                .header("x-request-id", req_id)
                .header("openai-organization", "user-personal")
                .header("openai-version", "2020-10-01")
                .body(Body::from_stream(crate::proxy::stream::attach_slot_guard(
                    mapped_stream,
                    slot_guard,
                )))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            (r, false)
        } else {
            let claude_resp = match res.json::<ClaudeMessageResponse>().await {
                Ok(r) => r,
                Err(e) => {
                    return (
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({"error": {"message": e.to_string()}})),
                        )
                            .into_response(),
                        false,
                    );
                }
            };
            let oai_resp = convert_claude_response_to_openai(&claude_resp);
            state.balancer.record_success(&account.id);
            let (total, input, output, cached) = oai_resp.usage.as_ref().map(|u| (
                u.total_tokens, u.prompt_tokens, u.completion_tokens,
                u.prompt_tokens_details.as_ref().map(|d| d.cached_tokens).unwrap_or(0),
            )).unwrap_or((0, 0, 0, 0));
            let lat = start_time.elapsed().as_millis() as u64;
            state.stats.record_detailed_request_full(
                "POST", "/v1/chat/completions", requested_model, 200,
                total, input, output, cached, lat, &account.name, effort_str, "", "", "", None,
            );

            let req_id = format!("req_{}", uuid::Uuid::new_v4().simple());
            let mut response = Json(oai_resp).into_response();
            if let Ok(v) = req_id.parse() {
                response.headers_mut().insert("x-request-id", v);
            }
            if let Ok(v) = "user-personal".parse() {
                response.headers_mut().insert("openai-organization", v);
            }
            if let Ok(v) = lat.to_string().parse() {
                response.headers_mut().insert("openai-processing-ms", v);
            }
            if let Ok(v) = "2020-10-01".parse() {
                response.headers_mut().insert("openai-version", v);
            }
            (response, false)
        }
    } else {
        // Direct OpenAI or custom endpoint pass-through
        let mut forward_payload = payload.clone();
        forward_payload.model = target_model;
        if let Some(eff) = reasoning_effort {
            match eff {
                ReasoningEffort::Low => forward_payload.reasoning_effort = Some("low".to_string()),
                ReasoningEffort::Medium => {
                    forward_payload.reasoning_effort = Some("medium".to_string())
                }
                ReasoningEffort::High => {
                    forward_payload.reasoning_effort = Some("high".to_string())
                }
                ReasoningEffort::Off => forward_payload.reasoning_effort = None,
            }
        }

        let mut req_headers = wreq::header::HeaderMap::new();
        if let Ok(v) = format!("Bearer {}", account.api_key.trim()).parse() {
            req_headers.insert("authorization", v);
        }
        apply_fingerprint(&mut req_headers, &account.fingerprint);
        super::apply_user_project_header(&mut req_headers, account.project_id.as_deref());

        let upstream_url = format!(
            "{}/v1/chat/completions",
            account.base_url.trim_end_matches('/')
        );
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
            .json(&forward_payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let lat = start_time.elapsed().as_millis() as u64;
                state.stats.record_request(
                    "POST",
                    "/v1/chat/completions",
                    requested_model,
                    502,
                    0,
                    lat,
                );
                return (
                    (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({"error": {"message": e.to_string()}})),
                    )
                        .into_response(),
                    false,
                );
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
                path: "/v1/chat/completions (stream)",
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
                direct_usage(&text, false)
            } else {
                (0, 0, 0, 0)
            };
            state.stats.record_detailed_request_full(
                "POST", "/v1/chat/completions", requested_model, status.as_u16(),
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

    #[test]
    fn direct_usage_uses_reported_counts_or_zero() {
        assert_eq!(direct_usage(r#"{"usage":{"prompt_tokens":12,"completion_tokens":8,"total_tokens":20,"prompt_tokens_details":{"cached_tokens":3}}}"#, false), (20, 12, 8, 3));
        assert_eq!(direct_usage(r#"{"usage":{"input_tokens":12,"output_tokens":8,"cache_read_input_tokens":3}}"#, true), (20, 12, 8, 3));
        assert_eq!(direct_usage("{}", false), (0, 0, 0, 0));
        assert_eq!(direct_usage("invalid", true), (0, 0, 0, 0));
    }

    #[tokio::test]
    async fn direct_openai_and_anthropic_streams_hold_account_slot() {
        let router = axum::Router::new()
            .route("/v1/chat/completions", axum::routing::post(|| async { "data: [DONE]\n\n" }))
            .route("/v1/messages", axum::routing::post(|| async { "data: [DONE]\n\n" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let cfg = crate::config::AppConfig { max_concurrent_per_account: 1, request_pacing_ms: 0, ..Default::default() };
        let state = AppState {
            config: Arc::new(parking_lot::RwLock::new(cfg)),
            stats: Arc::new(crate::proxy::stats::ProxyStats::in_memory()),
            balancer: Arc::new(crate::proxy::balancer::LoadBalancer::new()),
            http_client: wreq::Client::new(),
            cfg_version: Arc::new(AtomicU64::new(0)),
            proxy_clients: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
        };
        let payload: OpenAIChatRequest = serde_json::from_value(json!({
            "model": "test-model", "messages": [{"role": "user", "content": "Hi"}], "stream": true
        })).unwrap();
        for provider in ["openai", "anthropic"] {
            let account = crate::config::UpstreamAccount {
                id: provider.into(), provider: provider.into(), api_key: "test-key".into(),
                base_url: format!("http://{}", address), ..Default::default()
            };
            let (response, _) = execute_chat_request(&state, &payload, &account, "test-model", Instant::now()).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert!(tokio::time::timeout(Duration::from_millis(20), state.balancer.acquire_account_slot(&account.id, 1, 0)).await.is_err());
            drop(response);
            assert!(tokio::time::timeout(Duration::from_secs(1), state.balancer.acquire_account_slot(&account.id, 1, 0)).await.is_ok());
        }
        server.abort();
    }
}
