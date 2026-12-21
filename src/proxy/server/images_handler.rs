use super::{
    build_upstream_headers_json, format_amr_error_message, is_non_retryable_auth_block,
    model_rejection_message, post_upstream_with_waf_retry, refresh_account_token_and_save,
    AppState,
};
use crate::proxy::antigravity::{
    align_official_envelope, build_official_request_id, normalize_antigravity_upstream_model,
};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_REF_IMAGE_B64_LEN: usize = 16 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub struct OpenAIImageGenerationRequest {
    pub prompt: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub n: Option<u32>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub aspect_ratio: Option<String>,
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default)]
    pub response_format: Option<String>,
    #[serde(default)]
    pub image: Option<Value>,
}

fn map_image_model(requested: Option<&str>) -> String {
    let raw = requested.unwrap_or("gemini-3.1-flash-image").trim();
    if raw.is_empty() {
        return "gemini-3.1-flash-image".to_string();
    }
    normalize_antigravity_upstream_model(raw)
}

pub fn parse_size_and_aspect_ratio(
    size: Option<&str>,
    aspect_ratio: Option<&str>,
    quality: Option<&str>,
) -> (Option<String>, Option<String>) {
    let mut resolved_ar = aspect_ratio
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut resolved_size = None;

    if let Some(s) = size.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = s.to_ascii_lowercase();
        if resolved_ar.is_none() {
            resolved_ar = match lower.as_str() {
                "1024x1024" | "512x512" | "256x256" | "1:1" => Some("1:1".to_string()),
                "1792x1024" | "1280x720" | "1920x1080" | "16:9" => Some("16:9".to_string()),
                "1024x1792" | "720x1280" | "1080x1920" | "9:16" => Some("9:16".to_string()),
                "1280x960" | "1024x768" | "4:3" => Some("4:3".to_string()),
                "960x1280" | "768x1024" | "3:4" => Some("3:4".to_string()),
                "1536x1024" | "3:2" => Some("3:2".to_string()),
                "1024x1536" | "2:3" => Some("2:3".to_string()),
                _ => {
                    if let Some((w_str, h_str)) = lower.split_once('x') {
                        if let (Ok(w), Ok(h)) = (w_str.parse::<u32>(), h_str.parse::<u32>()) {
                            if w > 0 && h > 0 {
                                let ratio = w as f64 / h as f64;
                                if (ratio - 1.0).abs() < 0.08 {
                                    Some("1:1".to_string())
                                } else if ratio >= 1.65 {
                                    Some("16:9".to_string())
                                } else if ratio <= 0.62 {
                                    Some("9:16".to_string())
                                } else if ratio > 1.15 {
                                    Some("4:3".to_string())
                                } else if ratio < 0.87 {
                                    Some("3:4".to_string())
                                } else {
                                    Some("1:1".to_string())
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
            };
        }
        if lower == "4k" || lower == "3840x2160" {
            resolved_size = Some("4K".to_string());
        } else if lower == "2k" || lower == "2048x2048" {
            resolved_size = Some("2K".to_string());
        } else if lower == "1k" {
            resolved_size = Some("1K".to_string());
        }
    }

    if resolved_size.is_none() {
        if let Some(q) = quality.map(str::trim) {
            let ql = q.to_ascii_lowercase();
            if ql == "4k" {
                resolved_size = Some("4K".to_string());
            } else if ql == "hd" || ql == "2k" || ql == "high" {
                resolved_size = Some("2K".to_string());
            }
        }
    }

    (resolved_ar, resolved_size)
}

fn extract_reference_image_parts(image_val: Option<&Value>) -> Vec<Value> {
    let mut parts = Vec::new();
    let Some(val) = image_val else {
        return parts;
    };
    let urls: Vec<&str> = match val {
        Value::String(s) => vec![s.as_str()],
        Value::Array(arr) => arr.iter().filter_map(|v| v.as_str()).collect(),
        _ => Vec::new(),
    };
    for raw in urls.into_iter().take(4) {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("data:") {
            if let Some((meta, data)) = rest.split_once(";base64,") {
                let mime = meta.split(';').next().unwrap_or("").trim();
                let valid_mime = mime.is_empty() || mime.starts_with("image/");
                let cleaned: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                if valid_mime
                    && !cleaned.is_empty()
                    && cleaned.len() <= MAX_REF_IMAGE_B64_LEN
                    && base64::engine::general_purpose::STANDARD
                        .decode(&cleaned)
                        .is_ok()
                {
                    parts.push(json!({
                        "inlineData": {
                            "mimeType": if mime.is_empty() { "image/png" } else { mime },
                            "data": cleaned
                        }
                    }));
                }
            }
        }
    }
    parts
}

pub fn diagnose_empty_image_response(json: &Value) -> (StatusCode, String) {
    let raw = json.get("response").unwrap_or(json);
    if let Some(err_obj) = raw.get("error").or_else(|| json.get("error")) {
        if let Some(msg) = err_obj.get("message").and_then(Value::as_str) {
            return (
                StatusCode::BAD_GATEWAY,
                format!("Upstream API error: {}", msg),
            );
        }
    }
    if let Some(feedback) = raw.get("promptFeedback") {
        let reason = feedback
            .get("blockReason")
            .and_then(Value::as_str)
            .unwrap_or("SAFETY");
        return (
            StatusCode::BAD_REQUEST,
            format!("Prompt blocked by upstream safety policy (blockReason: {})", reason),
        );
    }
    if let Some(cand) = raw
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
    {
        if let Some(fr) = cand.get("finishReason").and_then(Value::as_str) {
            let upper = fr.to_ascii_uppercase();
            if matches!(
                upper.as_str(),
                "SAFETY" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII"
            ) {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("Image generation blocked by safety filter ({})", fr),
                );
            }
        }
        if let Some(parts) = cand.pointer("/content/parts").and_then(Value::as_array) {
            let text: String = parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            if !text.trim().is_empty() {
                return (
                    StatusCode::BAD_GATEWAY,
                    format!("Upstream returned text instead of image: {}", text.trim()),
                );
            }
        }
    }
    (
        StatusCode::BAD_GATEWAY,
        "Upstream returned HTTP 200 without image data".to_string(),
    )
}

pub(super) async fn images_generations(
    State(state): State<AppState>,
    _headers: HeaderMap,
    Json(req): Json<OpenAIImageGenerationRequest>,
) -> Response {
    let start_time = Instant::now();
    if req.prompt.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": {"message": "Prompt cannot be empty", "type": "invalid_request_error", "code": 400}})),
        )
            .into_response();
    }

    let raw_requested = req.model.as_deref().unwrap_or("gemini-3.1-flash-image");
    let requested_model = map_image_model(Some(raw_requested));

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
            "/v1/images/generations",
            &requested_model,
            403,
            0,
            start_time.elapsed().as_millis() as u64,
            "Dispatcher",
            "-",
            "",
            &req.prompt,
            &msg,
            Some(&msg),
        );
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": {"message": msg, "type": "model_disabled", "code": 403}})),
        )
            .into_response();
    }

    let (aspect_ratio, image_size) = parse_size_and_aspect_ratio(
        req.size.as_deref(),
        req.aspect_ratio.as_deref(),
        req.quality.as_deref(),
    );
    let count = req.n.unwrap_or(1).clamp(1, 4);
    let return_url = req
        .response_format
        .as_deref()
        .is_some_and(|f| f.eq_ignore_ascii_case("url"));

    let selected_account = {
        let cfg = state.config.read();
        state.balancer.select_account(&cfg, &requested_model, None)
    };

    let account = match selected_account {
        Ok(acc) if !acc.api_key.is_empty() => acc,
        Ok(_) => {
            let msg = "Active upstream account has empty API token in AMR.";
            state.stats.record_detailed_request(
                "POST",
                "/v1/images/generations",
                &requested_model,
                502,
                0,
                start_time.elapsed().as_millis() as u64,
                "Dispatcher",
                "-",
                "",
                &req.prompt,
                msg,
                Some(msg),
            );
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": {"message": msg, "type": "upstream_error", "code": 502}})),
            )
                .into_response();
        }
        Err(e) => {
            let (lang, standardized) = {
                let c = state.config.read();
                (c.language.clone(), c.standardized_error_handling)
            };
            let msg = format_amr_error_message(
                &format!("{}", e),
                StatusCode::SERVICE_UNAVAILABLE,
                &lang,
                standardized,
            );
            state.stats.record_detailed_request(
                "POST",
                "/v1/images/generations",
                &requested_model,
                503,
                0,
                start_time.elapsed().as_millis() as u64,
                "Dispatcher",
                "-",
                "",
                &req.prompt,
                &msg,
                Some(&msg),
            );
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": {"message": msg, "type": "upstream_error", "code": 503}})),
            )
                .into_response();
        }
    };

    let upstream_model =
        crate::proxy::router::resolve_model_with_effort(&requested_model, &account, None).0;

    let (
        lock_prod,
        platform_str,
        ide_ver,
        spoof_arch,
        max_concurrent,
        pacing_ms,
        waf_fold_retry,
        lang,
        standardized,
    ) = {
        let cfg = state.config.read();
        (
            cfg.lock_production_endpoints,
            cfg.resolved_platform(),
            cfg.spoof_ide_version.clone(),
            cfg.spoof_arch.clone(),
            cfg.max_concurrent_per_account,
            cfg.request_pacing_ms,
            cfg.waf_429_fold_retry,
            cfg.language.clone(),
            cfg.standardized_error_handling,
        )
    };

    let mut parts = extract_reference_image_parts(req.image.as_ref());
    parts.push(json!({ "text": req.prompt }));

    let mut gen_cfg = json!({
        "candidateCount": count,
        "responseModalities": ["IMAGE", "TEXT"]
    });
    let mut image_cfg = serde_json::Map::new();
    if let Some(ar) = aspect_ratio {
        image_cfg.insert("aspectRatio".to_string(), Value::String(ar));
    }
    if let Some(sz) = image_size {
        image_cfg.insert("imageSize".to_string(), Value::String(sz));
    }
    if !image_cfg.is_empty() {
        gen_cfg["imageConfig"] = Value::Object(image_cfg);
    }

    let pid = account
        .project_id
        .clone()
        .unwrap_or_else(|| "aicode-consumers".to_string());
    let (request_id, _) = build_official_request_id("image_gen", None, None, 1);

    let mut payload = json!({
        "project": pid,
        "requestId": request_id,
        "request": {
            "contents": [{
                "role": "user",
                "parts": parts
            }],
            "generationConfig": gen_cfg
        },
        "model": upstream_model,
        "userAgent": "antigravity",
        "requestType": "image_gen"
    });
    align_official_envelope(&mut payload);

    let _slot_guard = state
        .balancer
        .acquire_account_slot(&account.id, max_concurrent, pacing_ms)
        .await;

    let client = match state.get_client_for_account(&account) {
        Ok(client) => client,
        Err(_) => return super::proxy_client_error(&state),
    };
    let mut token = account.api_key.clone();
    let endpoints: &[&str] = if lock_prod {
        &crate::proxy::antigravity::GENERATE_ENDPOINTS[..1]
    } else {
        &crate::proxy::antigravity::GENERATE_ENDPOINTS[..]
    };

    let mut last_err = String::from("No upstream endpoints reachable");
    let mut last_status = StatusCode::BAD_GATEWAY;

    for attempt_refresh in [false, true] {
        if attempt_refresh {
            if let Some(new_tok) = refresh_account_token_and_save(&state, &account).await {
                token = new_tok;
            } else {
                break;
            }
        }

        for endpoint in endpoints {
            let mut req_headers = build_upstream_headers_json(
                &token,
                platform_str,
                &ide_ver,
                &spoof_arch,
                &upstream_model,
            );
            super::apply_user_project_header(&mut req_headers, account.project_id.as_deref());

            match post_upstream_with_waf_retry(
                &client,
                endpoint,
                req_headers,
                &mut payload,
                waf_fold_retry,
            )
            .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if status.is_success() {
                        match serde_json::from_str::<Value>(&text) {
                            Ok(val) => {
                                let actual = val.get("response").unwrap_or(&val);
                                let mut images = Vec::new();
                                if let Some(cands) =
                                    actual.get("candidates").and_then(Value::as_array)
                                {
                                    for cand in cands {
                                        if let Some(parts) =
                                            cand.pointer("/content/parts").and_then(Value::as_array)
                                        {
                                            for part in parts {
                                                let inline = part
                                                    .get("inlineData")
                                                    .or_else(|| part.get("inline_data"));
                                                if let Some(b64) = inline
                                                    .and_then(|d| d.get("data"))
                                                    .and_then(Value::as_str)
                                                    .filter(|s| !s.is_empty())
                                                {
                                                    let mime = inline
                                                        .and_then(|d| d.get("mimeType"))
                                                        .and_then(Value::as_str)
                                                        .unwrap_or("image/png");
                                                    if return_url {
                                                        images.push(json!({
                                                            "url": format!("data:{};base64,{}", mime, b64)
                                                        }));
                                                    } else {
                                                        images.push(json!({ "b64_json": b64 }));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if !images.is_empty() {
                                    state.balancer.record_success(&account.id);
                                    let created = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .map(|d| d.as_secs())
                                        .unwrap_or(0);
                                    let elapsed = start_time.elapsed().as_millis() as u64;
                                    state.stats.record_detailed_request(
                                        "POST",
                                        "/v1/images/generations",
                                        &upstream_model,
                                        200,
                                        0,
                                        elapsed,
                                        &account.name,
                                        "-",
                                        "",
                                        &req.prompt,
                                        &format!("[Generated {} image(s)]", images.len()),
                                        None,
                                    );
                                    return (
                                        StatusCode::OK,
                                        Json(json!({
                                            "created": created,
                                            "data": images
                                        })),
                                    )
                                        .into_response();
                                }
                                let (diag_status, diag_msg) = diagnose_empty_image_response(&val);
                                let friendly = format_amr_error_message(
                                    &diag_msg,
                                    diag_status,
                                    &lang,
                                    standardized,
                                );
                                state.stats.record_detailed_request(
                                    "POST",
                                    "/v1/images/generations",
                                    &upstream_model,
                                    diag_status.as_u16(),
                                    0,
                                    start_time.elapsed().as_millis() as u64,
                                    &account.name,
                                    "-",
                                    "",
                                    &req.prompt,
                                    &friendly,
                                    Some(&friendly),
                                );
                                return (
                                    diag_status,
                                    Json(json!({"error": {"message": friendly, "type": "image_generation_error", "code": diag_status.as_u16()}})),
                                )
                                    .into_response();
                            }
                            Err(_) => {
                                last_status = StatusCode::BAD_GATEWAY;
                                last_err = "Upstream returned non-JSON HTTP 200 body".to_string();
                            }
                        }
                    } else if status == StatusCode::UNAUTHORIZED {
                        last_status = status;
                        last_err = text;
                        break;
                    } else if is_non_retryable_auth_block(status, &text) {
                        super::mark_account_auth_error(&state, &account, status, &text);
                        let friendly =
                            format_amr_error_message(&text, status, &lang, standardized);
                        state.stats.record_detailed_request(
                            "POST",
                            "/v1/images/generations",
                            &upstream_model,
                            status.as_u16(),
                            0,
                            start_time.elapsed().as_millis() as u64,
                            &account.name,
                            "-",
                            "",
                            &req.prompt,
                            &friendly,
                            Some(&friendly),
                        );
                        return (
                            status,
                            Json(json!({"error": {"message": friendly, "type": "auth_error", "code": status.as_u16()}})),
                        )
                            .into_response();
                    } else if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                        let clean = crate::proxy::antigravity::extract_clean_error_message(&text);
                        crate::proxy::server::record_upstream_failure_and_lockout(
                            &state,
                            &account,
                            Some(&upstream_model),
                            status,
                            &text,
                            &clean,
                            false,
                            false,
                            true,
                            300,
                            15,
                            false,
                        );
                        last_status = status;
                        last_err = text;
                        break;
                    } else {
                        last_status = status;
                        last_err = text;
                    }
                }
                Err(e) => {
                    last_err = e.to_string();
                }
            }
        }
        if last_status != StatusCode::UNAUTHORIZED {
            break;
        }
    }

    if matches!(
        last_status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) && is_non_retryable_auth_block(last_status, &last_err)
    {
        super::mark_account_auth_error(&state, &account, last_status, &last_err);
    }

    let friendly = format_amr_error_message(&last_err, last_status, &lang, standardized);
    state.stats.record_detailed_request(
        "POST",
        "/v1/images/generations",
        &upstream_model,
        last_status.as_u16(),
        0,
        start_time.elapsed().as_millis() as u64,
        &account.name,
        "-",
        "",
        &req.prompt,
        &friendly,
        Some(&friendly),
    );
    (
        last_status,
        Json(json!({"error": {"message": friendly, "type": "upstream_error", "code": last_status.as_u16()}})),
    )
        .into_response()
}
