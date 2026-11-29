use super::{
    apply_fingerprint, build_upstream_headers, build_upstream_headers_json,
    refresh_account_token_and_save, AppState,
};
use axum::http::StatusCode;

pub fn format_amr_error_message(raw: &str, status: StatusCode, lang: &str, standardized: bool) -> String {
    if !standardized {
        return raw.to_string();
    }
    let lang_norm = lang.to_lowercase();
    let prefix = match lang_norm.as_str() {
        "ru" => "AMR: Ошибка спуфинга — ",
        "zh" => "AMR: 伪装错误 — ",
        _ => "AMR: Spoof error — ",
    };
    if raw.starts_with(prefix) {
        return raw.to_string();
    }
    let lower_raw = raw.to_lowercase();
    let detail = match status {
        StatusCode::TOO_MANY_REQUESTS => {
            if lower_raw.contains("probing") || lower_raw.contains("probe") {
                match lang_norm.as_str() {
                    "ru" => "Аккаунт проходит проверку восстановления после лимита (probing). Повторите запрос через пару секунд.".to_string(),
                    "zh" => "账号正在进行限流恢复探测 (probing)，请稍等几秒后重试。".to_string(),
                    _ => "Account is currently probing recovery after rate limit. Please retry in a few seconds.".to_string(),
                }
            } else if lower_raw.contains("cooling down") || lower_raw.contains("retry in") || lower_raw.contains("quarantine") {
                let retry_part = lower_raw
                    .find("retry in ")
                    .and_then(|pos| raw[pos + 9..].split([')', '.', ' ']).next())
                    .map(|s| s.trim_end_matches('s'))
                    .and_then(|s| s.parse::<u64>().ok());
                match (lang_norm.as_str(), retry_part) {
                    ("ru", Some(secs)) => format!("Все аккаунты на карантине / временной паузе после 429 (повтор через {}с).", secs),
                    ("ru", None) => "Все аккаунты на карантине / временной паузе после 429. Повторите запрос через несколько секунд.".to_string(),
                    ("zh", Some(secs)) => format!("所有账号均处于 429 冷却隔离期（{} 秒后重试）。", secs),
                    ("zh", None) => "所有账号均处于 429 冷却隔离期，请稍后重试。".to_string(),
                    (_, Some(secs)) => format!("All accounts are in 429 cooldown/quarantine (retry in {}s).", secs),
                    (_, None) => "All accounts are in 429 cooldown/quarantine. Please retry shortly.".to_string(),
                }
            } else if lower_raw.contains("quota exhausted") || lower_raw.contains("reset in") || lower_raw.contains("reset:") || lower_raw.contains("сброс через") {
                let reset_hint = lower_raw
                    .find("reset in ")
                    .map(|pos| pos + 9)
                    .or_else(|| lower_raw.find("resets ").map(|pos| pos + 7))
                    .or_else(|| lower_raw.find("reset: ").map(|pos| pos + 7))
                    .map(|start| {
                        let s = raw[start..].trim().trim_end_matches([')', '.']);
                        s.strip_prefix("in ").unwrap_or(s).to_string()
                    });
                match (lang_norm.as_str(), reset_hint) {
                    ("ru", Some(r)) if !r.is_empty() => format!("Лимиты аккаунтов исчерпаны (квота 0%). Сброс через {}.", r),
                    ("ru", _) => "Лимиты подключённых аккаунтов исчерпаны (квота 0%). Дождитесь сброса или добавьте ещё аккаунт.".to_string(),
                    ("zh", Some(r)) if !r.is_empty() => format!("账号配额已耗尽 (0%)，将在 {} 后重置。", r),
                    ("zh", _) => "已连接账号的配额均已耗尽 (0%)，请等待重置或添加新账号。".to_string(),
                    (_, Some(r)) if !r.is_empty() => format!("Account quota exhausted (0% remaining). Reset in {}.", r),
                    (_, _) => "Connected accounts exhausted their quota (0% remaining). Wait for reset or add another account.".to_string(),
                }
            } else if lower_raw.contains("model_capacity_exhausted") || lower_raw.contains("capacity") {
                match lang_norm.as_str() {
                    "ru" => "Серверы Google перегружены для этой модели (HTTP 429 MODEL_CAPACITY_EXHAUSTED). Повторите запрос чуть позже.".to_string(),
                    "zh" => "Google 上游该模型当前算力拥堵 (HTTP 429 MODEL_CAPACITY_EXHAUSTED)，请稍后重试。".to_string(),
                    _ => "Upstream Google servers are at capacity for this model (HTTP 429 MODEL_CAPACITY_EXHAUSTED). Retry shortly.".to_string(),
                }
            } else {
                match lang_norm.as_str() {
                    "ru" => "Превышен лимит запросов / сработал рейт-лимит сервера Google (HTTP 429). Повторите запрос позже.".to_string(),
                    "zh" => "触发 Google 上游速率限制或配额已满 (HTTP 429)，请稍后再试。".to_string(),
                    _ => "Upstream Google rate limit or quota exceeded (HTTP 429). Please retry later.".to_string(),
                }
            }
        }
        StatusCode::SERVICE_UNAVAILABLE => match lang_norm.as_str() {
            "ru" => "Нет доступных активных аккаунтов в пуле AMR.".to_string(),
            "zh" => "AMR 账号池中没有可用的活跃账号。".to_string(),
            _ => "No active accounts available in AMR pool.".to_string(),
        },
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            if lower_raw.contains("disabled") || lower_raw.contains("unavailable") || lower_raw.contains("отключен") {
                raw.to_string()
            } else if lower_raw.contains("validation_required") {
                match lang_norm.as_str() {
                    "ru" => "Требуется верификация Google-аккаунта (403 VALIDATION_REQUIRED).".to_string(),
                    "zh" => "Google 账号需要身份验证 (403 VALIDATION_REQUIRED)。".to_string(),
                    _ => "Google account requires verification (403 VALIDATION_REQUIRED).".to_string(),
                }
            } else if lower_raw.contains("subscription_required") {
                match lang_norm.as_str() {
                    "ru" => "Для этого запроса требуется активная подписка (403 SUBSCRIPTION_REQUIRED).".to_string(),
                    "zh" => "该请求需要有效的订阅权限 (403 SUBSCRIPTION_REQUIRED)。".to_string(),
                    _ => "Active subscription required for this request (403 SUBSCRIPTION_REQUIRED).".to_string(),
                }
            } else {
                match lang_norm.as_str() {
                    "ru" => "Ошибка авторизации Google OAuth или доступ запрещен.".to_string(),
                    "zh" => "Google OAuth 认证失败或权限不足。".to_string(),
                    _ => "Authentication failure or permission denied.".to_string(),
                }
            }
        }
        StatusCode::NOT_FOUND => match lang_norm.as_str() {
            "ru" => "Запрошенная модель или ресурс не найден (HTTP 404). Проверьте ID модели в настройках.".to_string(),
            "zh" => "请求的模型或资源未找到 (HTTP 404)，请检查设置中的模型 ID。".to_string(),
            _ => "The requested model or resource was not found (HTTP 404). Please verify model ID in settings.".to_string(),
        },
        StatusCode::BAD_GATEWAY => match lang_norm.as_str() {
            "ru" => "Вышестоящий сервис Google Antigravity вернул ошибку шлюза (HTTP 502).".to_string(),
            "zh" => "上游 Google Antigravity 服务网关异常 (HTTP 502)。".to_string(),
            _ => "Upstream Google Antigravity gateway error (HTTP 502).".to_string(),
        },
        _ => raw.to_string(),
    };
    format!("{}{}", prefix, detail)
}

pub async fn test_proxy_connection(proxy_url: &str) -> Result<u64, String> {
    let clean = proxy_url.trim();
    if clean.is_empty() {
        return Err("Proxy URL is empty".to_string());
    }
    let proxy = wreq::Proxy::all(clean).map_err(|e| format!("Invalid proxy URL: {}", e))?;
    let client = wreq::Client::builder()
        .emulation(wreq_util::Emulation::Chrome136)
        .proxy(proxy)
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|e| format!("Failed to build proxy client: {}", e))?;

    let t0 = std::time::Instant::now();
    let res = client
        .get("https://daily-cloudcode-pa.googleapis.com")
        .send()
        .await
        .map_err(|e| format!("Connection failed: {}", e))?;

    let _ = res.status();
    Ok(t0.elapsed().as_millis() as u64)
}

pub async fn run_diagnostic_check(state: &AppState, model_id: &str) -> (u16, u64, String) {
    let t0 = std::time::Instant::now();
    let cfg = state.config.read().clone();
    if !cfg.is_model_enabled(model_id) {
        return (403, 0, "Model is disabled in settings".to_string());
    }

    // 1. Audio STT (Gemini Transcribe) diagnostics
    if model_id.contains("whisper") || model_id.contains("transcrib") {
        use base64::Engine;
        let sample_pcm = vec![0u8; 3200];
        let wav_data = crate::proxy::audio::wrap_pcm_in_wav(&sample_pcm, 16000, 1, 16);
        let base64_audio = base64::engine::general_purpose::STANDARD.encode(&wav_data);
        let gemini_model = crate::proxy::audio::pick_dynamic_gemini_model(state, "chat", Some(model_id));
        let res = crate::proxy::audio::execute_generate_content(state, &gemini_model, &gemini_model, |acc| {
            let project_id = acc
                .project_id
                .clone()
                .unwrap_or_else(|| "aicode-consumers".to_string());
            let (request_id, _) = crate::proxy::antigravity::build_official_request_id("agent", None, None, 1);
            serde_json::json!({
                "project": project_id,
                "requestId": request_id,
                "userAgent": "antigravity",
                "requestType": "agent",
                "model": gemini_model,
                "request": {
                    "contents": [{
                        "role": "user",
                        "parts": [
                            {
                                "inlineData": {
                                    "mimeType": "audio/wav",
                                    "data": base64_audio
                                }
                            },
                            {
                                "text": "Transcribe."
                            }
                        ]
                    }]
                }
            })
        }).await;
        let latency = t0.elapsed().as_millis() as u64;
        return match res {
            Ok(_) => (200, latency, "OK: Audio Transcription (STT) is responsive and healthy".to_string()),
            Err((status, msg)) => (status.as_u16(), latency, format!("Whisper Diagnostic failed (HTTP {}): {}", status, msg)),
        };
    }

    let acc_res = state.balancer.select_account(&cfg, model_id, None);
    let mut account = match acc_res {
        Ok(a) => a,
        Err(e) => {
            let code = match e {
                crate::proxy::balancer::RoutingError::NoAccounts => 503,
                _ => 429,
            };
            return (code, t0.elapsed().as_millis() as u64, format!("Routing failed: {}", e));
        }
    };

    let (target_model, _) = crate::proxy::router::resolve_model_with_effort(model_id, &account, None);
    let client = state.get_client_for_account(&account);

    if account.provider == "anthropic" {
        let mut req_headers = wreq::header::HeaderMap::new();
        if let Ok(v) = account.api_key.trim().parse() {
            req_headers.insert("x-api-key", v);
        }
        apply_fingerprint(&mut req_headers, &account.fingerprint);
        let upstream_url = format!("{}/v1/messages", account.base_url.trim_end_matches('/'));
        let body = serde_json::json!({
            "model": target_model,
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "Hello, diagnostic test."}]
        });
        return match client.post(&upstream_url).headers(req_headers).json(&body).send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let latency = t0.elapsed().as_millis() as u64;
                if resp.status().is_success() {
                    state.balancer.record_success(&account.id);
                    (status, latency, "OK: Anthropic endpoint is responsive and healthy".to_string())
                } else {
                    let err_text = resp.text().await.unwrap_or_default();
                    (status, latency, format!("Upstream HTTP {}: {}", status, err_text))
                }
            }
            Err(e) => (502, t0.elapsed().as_millis() as u64, format!("Network error: {}", e)),
        };
    } else if account.provider != "antigravity" {
        let mut req_headers = wreq::header::HeaderMap::new();
        if let Ok(v) = format!("Bearer {}", account.api_key.trim()).parse() {
            req_headers.insert("authorization", v);
        }
        apply_fingerprint(&mut req_headers, &account.fingerprint);
        let upstream_url = format!("{}/v1/chat/completions", account.base_url.trim_end_matches('/'));
        let body = serde_json::json!({
            "model": target_model,
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "Hello, diagnostic test."}]
        });
        return match client.post(&upstream_url).headers(req_headers).json(&body).send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let latency = t0.elapsed().as_millis() as u64;
                if resp.status().is_success() {
                    state.balancer.record_success(&account.id);
                    (status, latency, "OK: OpenAI-compatible endpoint is responsive and healthy".to_string())
                } else {
                    let err_text = resp.text().await.unwrap_or_default();
                    (status, latency, format!("Upstream HTTP {}: {}", status, err_text))
                }
            }
            Err(e) => (502, t0.elapsed().as_millis() as u64, format!("Network error: {}", e)),
        };
    }

    let client_id = account
        .device_profile
        .as_ref()
        .map(|p| p.dev_device_id.clone())
        .unwrap_or_else(|| "device-id-fallback".to_string());
    let machine_id = account
        .device_profile
        .as_ref()
        .map(|p| p.machine_id.clone())
        .unwrap_or_else(|| "machine-id-fallback".to_string());

    let platform = cfg.resolved_platform();
    let ide_ver = cfg.spoof_ide_version.clone();
    let spoof_arch = cfg.spoof_arch.clone();
    let spoof_channel = cfg.spoof_channel.clone();
    let spoof_go = cfg.spoof_go_sdk;
    let inject_meta = cfg.inject_ide_metadata;

    let is_chat = !target_model.contains("whisper") && !target_model.contains("transcrib") && target_model != "web-search";
    let headers = if is_chat {
        build_upstream_headers(
            &account.api_key,
            &client_id,
            &machine_id,
            platform,
            &ide_ver,
            &spoof_arch,
            &spoof_channel,
            spoof_go,
            inject_meta,
            &target_model,
        )
    } else {
        build_upstream_headers_json(
            &account.api_key,
            &client_id,
            &machine_id,
            platform,
            &ide_ver,
            &spoof_arch,
            &spoof_channel,
            spoof_go,
            inject_meta,
            &target_model,
        )
    };

    let test_req = crate::proxy::mappers::openai::OpenAIChatRequest {
        model: target_model.clone(),
        messages: vec![crate::proxy::mappers::openai::OpenAIMessage {
            role: "user".to_string(),
            content: serde_json::Value::String("Hello, diagnostic test.".to_string()),
            reasoning_content: None,
            refusal: None,
            name: None,
            tool_calls: None,
            tool_call_id: None,
        }],
        stream: false,
        temperature: Some(0.2),
        max_tokens: Some(10),
        max_completion_tokens: None,
        reasoning_effort: None,
        stream_options: None,
        tools: None,
        tool_choice: None,
        extra: std::collections::HashMap::new(),
    };

    let test_payload = crate::proxy::antigravity::build_antigravity_payload(
        &test_req,
        &target_model,
        account.project_id.as_deref(),
        None,
    );

    let endpoints = if is_chat {
        if cfg.lock_production_endpoints {
            &crate::proxy::antigravity::STREAM_ENDPOINTS[..1]
        } else {
            &crate::proxy::antigravity::STREAM_ENDPOINTS[..]
        }
    } else if cfg.lock_production_endpoints {
        &crate::proxy::antigravity::GENERATE_ENDPOINTS[..1]
    } else {
        &crate::proxy::antigravity::GENERATE_ENDPOINTS[..]
    };

    let mut last_status = 502;
    let mut last_err = "No response from upstream".to_string();

    for &endpoint_url in endpoints {
        match client.post(endpoint_url).headers(headers.clone()).json(&test_payload).send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                last_status = status;
                let latency = t0.elapsed().as_millis() as u64;
                if resp.status().is_success() {
                    state.balancer.record_success(&account.id);
                    return (status, latency, "OK: Model is responsive and healthy".to_string());
                } else if (status == 401 || status == 403) && account.refresh_token.is_some() {
                    if let Some(fresh_token) = refresh_account_token_and_save(state, &account).await {
                            account.api_key = fresh_token;
                            let retry_headers = if is_chat {
                                build_upstream_headers(
                                    &account.api_key,
                                    &client_id,
                                    &machine_id,
                                    platform,
                                    &ide_ver,
                                    &spoof_arch,
                                    &spoof_channel,
                                    spoof_go,
                                    inject_meta,
                                    &target_model,
                                )
                            } else {
                                build_upstream_headers_json(
                                    &account.api_key,
                                    &client_id,
                                    &machine_id,
                                    platform,
                                    &ide_ver,
                                    &spoof_arch,
                                    &spoof_channel,
                                    spoof_go,
                                    inject_meta,
                                    &target_model,
                                )
                            };
                            if let Ok(retry_resp) = client.post(endpoint_url).headers(retry_headers).json(&test_payload).send().await {
                                let retry_status = retry_resp.status().as_u16();
                                let retry_lat = t0.elapsed().as_millis() as u64;
                                if retry_resp.status().is_success() {
                                    state.balancer.record_success(&account.id);
                                    return (retry_status, retry_lat, "OK: Model is responsive and healthy (token auto-refreshed)".to_string());
                                } else {
                                    let err_text = retry_resp.text().await.unwrap_or_default();
                                    return (retry_status, retry_lat, format!("Upstream HTTP {}: {}", retry_status, err_text));
                                }
                            }
                        }
                    return (status, latency, format!("Upstream HTTP {}: Authentication failed", status));
                } else {
                    let err_text = resp.text().await.unwrap_or_default();
                    last_err = format!("Upstream HTTP {}: {}", status, err_text);
                }
            }
            Err(e) => {
                last_err = format!("Network error: {}", e);
            }
        }
    }

    (last_status, t0.elapsed().as_millis() as u64, last_err)
}
