use super::{
    apply_fingerprint, build_upstream_headers, build_upstream_headers_json,
    format_amr_error_message, is_non_retryable_auth_block, post_upstream_with_waf_retry,
    refresh_account_token_and_save, AppState,
};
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
use serde_json::{json, Value};
use std::time::Instant;

pub(super) async fn chat_completions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<OpenAIChatRequest>,
) -> Response {
    let start_time = Instant::now();
    let requested_model = payload.model.clone();

    if !state.config.read().is_model_enabled(&requested_model) {
        let (lang, standardized) = {
            let c = state.config.read();
            (c.language.clone(), c.standardized_error_handling)
        };
        let raw = format!("Model '{}' is disabled by administrator in settings.", requested_model);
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

    let (base_clean, reasoning_effort) = parse_model_and_reasoning(requested_model, native_effort);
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

    // If upstream is Antigravity (Google Cloud Code Pa), convert and forward
    if account.provider == "antigravity" {
        let (platform_str, ide_ver) = {
            let cfg = state.config.read();
            (cfg.resolved_platform(), cfg.spoof_ide_version.clone())
        };
        let mut payload_json = crate::proxy::antigravity::build_antigravity_payload_with_meta(
            payload,
            &target_model,
            account.project_id.as_deref(),
            effective_effort,
            Some(platform_str),
            Some(&ide_ver),
        );

        let client = state.get_client_for_account(account);
        let mut res_opt = None;
        let req_token = account.api_key.clone();

        let (client_id, machine_id) = if let Some(ref dp) = account.device_profile {
            (dp.dev_device_id.clone(), dp.machine_id.clone())
        } else {
            (
                uuid::Uuid::new_v4().to_string(),
                format!(
                    "{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                ),
            )
        };
        crate::proxy::antigravity::bind_request_id_to_device(&mut payload_json, &machine_id);

        let (
            spoof_go,
            lock_prod,
            cooldown_429,
            cooldown_secs,
            cooldown_jitter,
            apply_jitter,
            spoof_arch,
            spoof_channel,
            auto_rotate_fp,
            inject_app_meta,
        ) = {
            let cfg = state.config.read();
            (
                cfg.spoof_go_sdk,
                cfg.lock_production_endpoints,
                cfg.cooldown_on_429,
                cfg.cooldown_duration_secs,
                cfg.cooldown_jitter_percent,
                cfg.request_jitter,
                cfg.spoof_arch.clone(),
                cfg.spoof_channel.clone(),
                cfg.auto_rotate_fp_on_limit,
                cfg.inject_ide_metadata,
            )
        };

        // Apply randomized timing jitter (15-45ms) to prevent synthetic millisecond cadence
        if apply_jitter {
            let jitter_ms = fastrand::u64(15..45);
            tokio::time::sleep(std::time::Duration::from_millis(jitter_ms)).await;
        }

        let use_non_stream_generate = !is_streaming
            && (target_model == "web-search" || target_model.contains("image"));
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
            let req_headers = if use_non_stream_generate {
                build_upstream_headers_json(
                    &req_token,
                    &client_id,
                    &machine_id,
                    platform_str,
                    &ide_ver,
                    &spoof_arch,
                    &spoof_channel,
                    spoof_go,
                    inject_app_meta,
                    &target_model,
                )
            } else {
                build_upstream_headers(
                    &req_token,
                    &client_id,
                    &machine_id,
                    platform_str,
                    &ide_ver,
                    &spoof_arch,
                    &spoof_channel,
                    spoof_go,
                    inject_app_meta,
                    &target_model,
                )
            };

            if let Ok(r) = post_upstream_with_waf_retry(
                &client,
                endpoint_url,
                req_headers,
                &mut payload_json,
            )
            .await
            {
                let s = r.status();
                if s.is_success() {
                    state.balancer.record_success(&account.id);
                    res_opt = Some(r);
                    break;
                } else if s == StatusCode::TOO_MANY_REQUESTS {
                    res_opt = Some(r);
                    break;
                } else {
                    res_opt = Some(r);
                    continue; // Try next endpoint on transient 5xx/404
                }
            }
        }

        let res = match res_opt {
            Some(r) => r,
            None => {
                let lat = start_time.elapsed().as_millis() as u64;
                state.stats.record_request(
                    "POST",
                    "/v1/chat/completions",
                    requested_model,
                    502,
                    0,
                    lat,
                );
                return ((StatusCode::BAD_GATEWAY, Json(json!({"error": {"message": "Antigravity upstream connection failure"}}))).into_response(), false);
            }
        };

        let mut res_holder = Some(res);
        let mut status = res_holder.as_ref().unwrap().status();
        let mut is_429 = status == StatusCode::TOO_MANY_REQUESTS;
        let mut is_auth_error =
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN;
        let mut pre_read_err_body: Option<String> = None;

        // If auth error occurred, separate 403 VALIDATION_REQUIRED/SUBSCRIPTION_REQUIRED from expired OAuth tokens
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
                    "Upstream token expired for {}, attempting automatic refresh",
                    account.name
                );
                if let Some(fresh_token) = refresh_account_token_and_save(state, account).await {
                    for endpoint_url in endpoints {
                        let retry_headers = if use_non_stream_generate {
                            build_upstream_headers_json(
                                &fresh_token,
                                &client_id,
                                &machine_id,
                                platform_str,
                                &ide_ver,
                                &spoof_arch,
                                &spoof_channel,
                                spoof_go,
                                inject_app_meta,
                                &target_model,
                            )
                        } else {
                            build_upstream_headers(
                                &fresh_token,
                                &client_id,
                                &machine_id,
                                platform_str,
                                &ide_ver,
                                &spoof_arch,
                                &spoof_channel,
                                spoof_go,
                                inject_app_meta,
                                &target_model,
                            )
                        };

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
            let err_text = match pre_read_err_body {
                Some(b) => b,
                None => match res_holder.take() {
                    Some(r) => r.text().await.unwrap_or_default(),
                    None => String::new(),
                },
            };
            let lat = start_time.elapsed().as_millis() as u64;

            let error_msg = crate::proxy::antigravity::extract_clean_error_message(&err_text);

            let req_body_str = serde_json::to_string_pretty(&payload).unwrap_or_default();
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
                    let mut cfg = state.config.write();
                    if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == account.id) {
                        acc.device_profile = Some(crate::config::DeviceProfile::generate());
                        let _ = cfg.save();
                    }
                }
            } else if is_auth_error {
                state.balancer.clear_session_bindings(&account.id);
                state.balancer.update_failure_reason(
                    &account.id,
                    status.as_u16(),
                    &format!("HTTP {}: Auth failed ({})", status.as_u16(), error_msg),
                );
            } else if status.is_server_error() {
                state.balancer.record_rate_limit_hit(
                    &account.id,
                    status.as_u16(),
                    cooldown_secs,
                    cooldown_jitter,
                    Some(&format!("HTTP {}: {}", status.as_u16(), error_msg)),
                    None,
                );
            }

            if is_auth_error
                || error_msg.contains("invalid_grant")
                || error_msg.contains("PERMISSION_DENIED")
            {
                log::warn!(
                    "Upstream account auth failed for {}: {}",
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
                        // Never deactivate account permanently so it can retry or auto-recover!
                        acc.error_message = Some(helpful_err);
                    }
                    let _ = cfg.save();
                }
                state
                    .cfg_version
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }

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
                is_429 || is_auth_error,
            );
        }

        let res = res_holder.expect("success response");
        if is_streaming {
            let stream_id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
            let req_body_str = serde_json::to_string_pretty(&payload).unwrap_or_default();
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
                .body(Body::from_stream(mapped_stream))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            (r, false)
        } else {
            let body_text = res.text().await.unwrap_or_default();
            let mut full_text = String::new();
            let mut thinking_text = None;
            let mut sources_md_final = String::new();
            let mut in_tok = 50;
            let mut out_tok = 150;
            let mut cached_tok = 0;

            let parse_json_chunk = |val: &Value,
                                    full_text: &mut String,
                                    thinking_text: &mut Option<String>,
                                    sources_md_final: &mut String,
                                    in_tok: &mut u64,
                                    out_tok: &mut u64,
                                    cached_tok: &mut u64| {
                let actual = val.get("response").unwrap_or(val);
                if let Some(usage) = actual.get("usageMetadata") {
                    if let Some(pt) = usage.get("promptTokenCount").and_then(|v| v.as_u64()) {
                        *in_tok = pt;
                    }
                    if let Some(ct) = usage.get("candidatesTokenCount").and_then(|v| v.as_u64()) {
                        *out_tok = ct;
                    }
                    if let Some(cct) = usage.get("cachedContentTokenCount").and_then(|v| v.as_u64())
                    {
                        *cached_tok = cct;
                    }
                }
                if let Some(candidates) = actual.get("candidates").and_then(|c| c.as_array()) {
                    for cand in candidates {
                        if let Some(parts) = cand
                            .get("content")
                            .and_then(|c| c.get("parts"))
                            .and_then(|p| p.as_array())
                        {
                            for part in parts {
                                let is_thought = part
                                    .get("thought")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                if let Some(txt) = part.get("text").and_then(|t| t.as_str()) {
                                    if is_thought {
                                        let entry = thinking_text.get_or_insert_with(String::new);
                                        entry.push_str(txt);
                                    } else {
                                        full_text.push_str(txt);
                                    }
                                } else if let Some(inline) = part.get("inlineData") {
                                    let mime = inline
                                        .get("mimeType")
                                        .and_then(|m| m.as_str())
                                        .unwrap_or("image/png");
                                    if let Some(b64) = inline.get("data").and_then(|d| d.as_str()) {
                                        full_text.push_str(&format!(
                                            "[Generated Image: {} bytes, {}]\n![Generated Image](data:{};base64,{})",
                                            b64.len(),
                                            mime,
                                            mime,
                                            b64
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                let (_q, _r, smd) = crate::proxy::antigravity::extract_grounding_info(actual);
                if !smd.is_empty() {
                    *sources_md_final = smd;
                }
            };

            if let Ok(direct_val) = serde_json::from_str::<Value>(body_text.trim()) {
                parse_json_chunk(
                    &direct_val,
                    &mut full_text,
                    &mut thinking_text,
                    &mut sources_md_final,
                    &mut in_tok,
                    &mut out_tok,
                    &mut cached_tok,
                );
            } else {
                for line in body_text.lines() {
                    if let Some(data) = line.strip_prefix("data: ") {
                        let trimmed = data.trim();
                        if trimmed == "[DONE]" {
                            break;
                        }
                        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                            parse_json_chunk(
                                &val,
                                &mut full_text,
                                &mut thinking_text,
                                &mut sources_md_final,
                                &mut in_tok,
                                &mut out_tok,
                                &mut cached_tok,
                            );
                        }
                    }
                }
            }

            if !sources_md_final.is_empty() {
                full_text.push_str(&sources_md_final);
            }

            let oai_resp = OpenAIChatResponse {
                id: format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
                object: "chat.completion".to_string(),
                created: chrono::Utc::now().timestamp() as u64,
                model: target_model,
                system_fingerprint: "fp_antigravity_hub".to_string(),
                choices: vec![OpenAIChoice {
                    index: 0,
                    message: OpenAIMessage {
                        role: "assistant".to_string(),
                        content: Value::String(full_text),
                        reasoning_content: thinking_text,
                        refusal: None,
                        name: None,
                        tool_calls: None,
                        tool_call_id: None,
                    },
                    logprobs: None,
                    finish_reason: Some("stop".to_string()),
                }],
                usage: Some(OpenAIUsage {
                    prompt_tokens: in_tok,
                    completion_tokens: out_tok,
                    total_tokens: in_tok + out_tok,
                    prompt_tokens_details: Some(PromptTokensDetails {
                        cached_tokens: cached_tok,
                        audio_tokens: 0,
                    }),
                    completion_tokens_details: Some(CompletionTokensDetails {
                        reasoning_tokens: 0,
                        audio_tokens: 0,
                        accepted_prediction_tokens: 0,
                        rejected_prediction_tokens: 0,
                    }),
                    prompt_cache_hit_tokens: if cached_tok > 0 { Some(cached_tok) } else { None },
                    prompt_cache_miss_tokens: if cached_tok > 0 { Some(in_tok.saturating_sub(cached_tok)) } else { None },
                }),
            };

            let lat = start_time.elapsed().as_millis() as u64;
            let req_body_str = serde_json::to_string_pretty(&payload).unwrap_or_default();
            let resp_body_str = serde_json::to_string_pretty(&oai_resp).unwrap_or_default();
            state.stats.record_detailed_request_full(
                "POST",
                "/v1/chat/completions",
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
        apply_fingerprint(&mut req_headers, &account.fingerprint);
        super::apply_user_project_header(&mut req_headers, account.project_id.as_deref());

        let upstream_url = format!("{}/v1/messages", account.base_url.trim_end_matches('/'));
        let client = state.get_client_for_account(account);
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
        let is_auth_error = status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN;
        let (cooldown_429, cooldown_secs, cooldown_jitter) = {
            let cfg = state.config.read();
            (
                cfg.cooldown_on_429,
                cfg.cooldown_duration_secs,
                cfg.cooldown_jitter_percent,
            )
        };

        if !status.is_success() {
            let err_text = res.text().await.unwrap_or_default();
            let lat = start_time.elapsed().as_millis() as u64;

            let error_msg = crate::proxy::antigravity::extract_clean_error_message(&err_text);

            let req_body_str = serde_json::to_string_pretty(&payload).unwrap_or_default();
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
            } else if is_auth_error {
                state.balancer.clear_session_bindings(&account.id);
                state.balancer.update_failure_reason(
                    &account.id,
                    status.as_u16(),
                    &format!("HTTP {}: Auth failed ({})", status.as_u16(), error_msg),
                );
            } else if status.is_server_error() {
                state.balancer.record_failure_with_reason(
                    &account.id,
                    status.as_u16(),
                    cooldown_secs,
                    cooldown_jitter,
                    Some(&format!("HTTP {}: {}", status.as_u16(), error_msg)),
                );
            }

            if is_auth_error
                || error_msg.contains("invalid_grant")
                || error_msg.contains("PERMISSION_DENIED")
            {
                log::warn!(
                    "Upstream account auth failed for {}: {}",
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
                        // Never deactivate account permanently so it can retry or auto-recover!
                        acc.error_message = Some(helpful_err);
                    }
                    let _ = cfg.save();
                }
                state
                    .cfg_version
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }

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
                is_429 || is_auth_error,
            );
        }

        if is_streaming {
            state.balancer.record_success(&account.id);
            let stream_id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
            let req_body_str = serde_json::to_string_pretty(&payload).unwrap_or_default();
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
                .body(Body::from_stream(mapped_stream))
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
            let tokens = oai_resp.usage.as_ref().map(|u| u.total_tokens).unwrap_or(0);
            let lat = start_time.elapsed().as_millis() as u64;
            state.stats.record_request(
                "POST",
                "/v1/chat/completions",
                requested_model,
                200,
                tokens,
                lat,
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
        let client = state.get_client_for_account(account);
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
            let req_body_str = serde_json::to_string_pretty(&payload).unwrap_or_default();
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
                .body(Body::from_stream(stream))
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
                state.balancer.clear_session_bindings(&account.id);
            }
            state.stats.record_request(
                "POST",
                "/v1/chat/completions",
                requested_model,
                status.as_u16(),
                50,
                lat,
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

