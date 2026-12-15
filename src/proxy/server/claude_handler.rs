use super::{
    build_upstream_headers, build_upstream_headers_json,
    format_amr_error_message, is_non_retryable_auth_block, model_rejection_message,
    post_upstream_with_waf_retry,
    refresh_account_token_and_save, AppState,
};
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
    let effort_str = match effective_effort {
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
        }
        let (platform_str, ide_ver) = {
            let cfg = state.config.read();
            (cfg.resolved_platform(), cfg.spoof_ide_version.clone())
        };
        let mut payload_json =
            crate::proxy::antigravity::build_antigravity_payload_from_claude_with_meta(
                payload,
                &target_model,
                account.project_id.as_deref(),
                effective_effort,
                Some(platform_str),
                Some(&ide_ver),
            );

        let client = match state.get_client_for_account(account) {
            Ok(client) => client,
            Err(_) => return (super::proxy_client_error(state), true),
        };
        let mut res_opt = None;
        let req_token = account.api_key.clone();

        crate::proxy::antigravity::bind_request_id_to_session(&mut payload_json, &account.id);

        let (
            lock_prod,
            cooldown_429,
            cooldown_secs,
            cooldown_jitter,
            apply_jitter,
            spoof_arch,
            auto_rotate_fp,
            max_concurrent,
            pacing_ms,
            waf_fold_retry,
        ) = {
            let cfg = state.config.read();
            (
                cfg.lock_production_endpoints,
                cfg.cooldown_on_429,
                cfg.cooldown_duration_secs,
                cfg.cooldown_jitter_percent,
                cfg.request_jitter,
                cfg.spoof_arch.clone(),
                cfg.auto_rotate_fp_on_limit,
                cfg.max_concurrent_per_account,
                cfg.request_pacing_ms,
                cfg.waf_429_fold_retry,
            )
        };

        let _slot_guard = state
            .balancer
            .acquire_account_slot(&account.id, max_concurrent, pacing_ms)
            .await;

        // Apply randomized timing jitter (15-45ms) to prevent synthetic millisecond cadence
        if apply_jitter {
            let jitter_ms = fastrand::u64(15..45);
            tokio::time::sleep(std::time::Duration::from_millis(jitter_ms)).await;
        }

        let use_non_stream_generate = !is_streaming
            && (target_model == "web-search"
                || crate::proxy::antigravity::is_image_generation_model(&target_model));
        let endpoints: &[&str] = if use_non_stream_generate {
            if lock_prod {
                &crate::proxy::antigravity::GENERATE_ENDPOINTS[..1]
            } else {
                &crate::proxy::antigravity::GENERATE_ENDPOINTS[..]
            }
        } else if lock_prod {
            &crate::proxy::antigravity::STREAM_ENDPOINTS[..1]
        } else {
            &crate::proxy::antigravity::STREAM_ENDPOINTS[..]
        };

        for endpoint_url in endpoints {
            let mut req_headers = if use_non_stream_generate {
                build_upstream_headers_json(
&req_token,
platform_str,
&ide_ver,
&spoof_arch,
&target_model,
)
            } else {
                build_upstream_headers(
&req_token,
platform_str,
&ide_ver,
&spoof_arch,
&target_model,
)
            };
            super::apply_user_project_header(&mut req_headers, account.project_id.as_deref());

            if let Ok(r) = post_upstream_with_waf_retry(
                &client,
                endpoint_url,
                req_headers,
                &mut payload_json,
                waf_fold_retry,
            )
            .await
            {
                let s = r.status();
                if s.is_success() {
                    state.balancer.record_success(&account.id);
                    res_opt = Some(r);
                    break;
                } else if s == StatusCode::TOO_MANY_REQUESTS
                    || s == StatusCode::UNAUTHORIZED
                    || s == StatusCode::FORBIDDEN
                    || s.is_server_error()
                {
                    res_opt = Some(r);
                    break;
                } else {
                    res_opt = Some(r);
                    continue; // Try next endpoint only on 404 / non-5xx routing mismatch
                }
            }
        }

        let res = match res_opt {
            Some(r) => r,
            None => {
                state.balancer.clear_probing(&account.id);
                let lat = start_time.elapsed().as_millis() as u64;
                state
                    .stats
                    .record_request("POST", "/v1/messages", requested_model, 502, 0, lat);
                return ((StatusCode::BAD_GATEWAY, Json(json!({"type": "error", "error": {"type": "api_error", "message": "Antigravity upstream connection failure"}}))).into_response(), true);
            }
        };

        let mut res_holder = Some(res);
        let mut status = res_holder.as_ref().unwrap().status();
        let mut is_429 = status == StatusCode::TOO_MANY_REQUESTS;
        let mut is_auth_error =
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN;
        let mut pre_read_err_body: Option<String> = None;

        if is_auth_error {
            let mut should_refresh = account.refresh_token.is_some();
            if status == StatusCode::FORBIDDEN {
                if let Some(r) = res_holder.take() {
                    let body = r.text().await.unwrap_or_default();
                    if is_non_retryable_auth_block(status, &body) {
                        should_refresh = false;
                    }
                    pre_read_err_body = Some(body);
                }
            }
            if should_refresh {
                log::info!(
                    "Claude token expired for {}, attempting automatic refresh",
                    account.name
                );
                if let Some(fresh_token) = refresh_account_token_and_save(state, account).await {
                    for endpoint_url in endpoints {
                        let mut retry_headers = if use_non_stream_generate {
                            build_upstream_headers_json(
&fresh_token,
platform_str,
&ide_ver,
&spoof_arch,
&target_model,
)
                        } else {
                            build_upstream_headers(
&fresh_token,
platform_str,
&ide_ver,
&spoof_arch,
&target_model,
)
                        };
                        super::apply_user_project_header(&mut retry_headers, account.project_id.as_deref());

                        if let Ok(retry_res) = client
                            .post(*endpoint_url)
                            .headers(retry_headers)
                            .json(&payload_json)
                            .send()
                            .await
                        {
                            status = retry_res.status();
                            is_429 = status == StatusCode::TOO_MANY_REQUESTS;
                            is_auth_error = status == StatusCode::UNAUTHORIZED
                                || status == StatusCode::FORBIDDEN;
                            res_holder = Some(retry_res);
                            pre_read_err_body = None;
                            if status.is_success() {
                                state.balancer.record_success(&account.id);
                                break;
                            }
                            if is_429 {
                                break;
                            }
                        }
                    }
                }
            }
        }

        if !status.is_success() {
            state.balancer.clear_probing(&account.id);
            let err_text = match pre_read_err_body {
                Some(b) => b,
                None => match res_holder.take() {
                    Some(r) => r.text().await.unwrap_or_default(),
                    None => String::new(),
                },
            };
            let lat = start_time.elapsed().as_millis() as u64;

            let error_msg = crate::proxy::antigravity::extract_clean_error_message(&err_text);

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

            if is_429 && cooldown_429 {
                let retry_hint =
                    crate::proxy::balancer::LoadBalancer::parse_retry_delay_secs(&err_text);
                state.balancer.record_rate_limit_hit(
                    &account.id,
                    429,
                    cooldown_secs,
                    cooldown_jitter,
                    Some(&format!("HTTP 429: {}", error_msg)),
                    retry_hint,
                );
                if auto_rotate_fp {
                    {
                        let mut cfg = state.config.write();
                        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == account.id) {
                            acc.device_profile = Some(crate::config::DeviceProfile::generate());
                        }
                    }
                    crate::config::AppConfig::save_in_background(&state.config);
                }
            } else if is_auth_error || is_non_retryable_auth_block(status, &err_text) {
                is_auth_error = true;
                state.balancer.clear_session_bindings(&account.id);
                state.balancer.update_failure_reason(
                    &account.id,
                    status.as_u16(),
                    &format!("HTTP {}: Auth failed ({})", status.as_u16(), error_msg),
                );
            } else if status.is_server_error() {
                let parsed_hint = crate::proxy::balancer::LoadBalancer::parse_retry_delay_secs(&err_text);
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
                crate::proxy::server::mark_account_auth_error(state, account, status, &error_msg);
            }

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
                is_429 || is_auth_error || status.is_server_error(),
            );
        }

        let res = res_holder.expect("success response");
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
            let claude_resp =
                crate::proxy::antigravity::convert_antigravity_response_to_claude(&merged, &target_model);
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
            let _full_text = claude_resp
                .get("content")
                .and_then(|c| c.as_array())
                .and_then(|arr| arr.iter().find_map(|b| b.get("text").and_then(|t| t.as_str())))
                .unwrap_or("")
                .to_string();

            let lat = start_time.elapsed().as_millis() as u64;
            let req_body_str = crate::proxy::server::lazy_pretty_json(state, &payload);
            let resp_body_str = serde_json::to_string_pretty(&claude_resp).unwrap_or_default();
            state.stats.record_detailed_request_full(
                "POST",
                "/v1/messages",
                requested_model,
                200,
                in_tok + out_tok,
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
            let thinking_text: Option<String> = claude_resp
                .get("content")
                .and_then(|c| c.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("thinking"))
                        .and_then(|b| b.get("thinking").and_then(|t| t.as_str()))
                        .map(|s| s.to_string())
                });
            if let Some(ref th) = thinking_text {
                if !th.is_empty() && state.stats.recent_logs.read().front().is_some_and(|l| l.thinking_tokens == 0) {
                    state.stats.record_thinking_tokens((th.chars().count() as u64).div_ceil(4));
                }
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
            } else if is_429 || status.is_server_error() {
                let cfg = state.config.read();
                if !is_429 || cfg.cooldown_on_429 {
                    let retry_hint = crate::proxy::balancer::LoadBalancer::parse_retry_delay_secs(&text);
                    state.balancer.record_rate_limit_hit(
                        &account.id,
                        status.as_u16(),
                        cfg.cooldown_duration_secs,
                        cfg.cooldown_jitter_percent,
                        Some(&format!("HTTP {}", status.as_u16())),
                        retry_hint,
                    );
                }
            } else if is_auth {
                let clean = crate::proxy::antigravity::extract_clean_error_message(&text);
                crate::proxy::server::mark_account_auth_error(state, account, status, &clean);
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
