use super::{
    apply_fingerprint, build_upstream_headers, build_upstream_headers_json,
    refresh_account_token_and_save, AppState,
};
use axum::http::StatusCode;

#[derive(Debug, Clone)]
pub struct AccountErrorClassification {
    pub kind: &'static str, // "verify", "appeal", "relogin", "quota", "other"
    pub action_url: String,
    pub localized_summary: String,
}

fn extract_all_https_urls(text: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = text;
    while let Some(idx) = rest.find("https://") {
        let slice = &rest[idx..];
        let end = slice
            .find(|c: char| {
                c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ']' || c == '>'
            })
            .unwrap_or(slice.len());
        let url = slice[..end].trim_end_matches(['.', ',', ';']);
        if url.len() > "https://".len() {
            urls.push(url.to_string());
        }
        rest = &slice[end..];
    }
    urls
}

fn is_generic_google_help_url(url: &str) -> bool {
    url.to_ascii_lowercase()
        .contains("support.google.com/accounts/answer/")
}

fn extract_action_url(raw: &str, prefer_verify: bool) -> Option<String> {
    if prefer_verify {
        if let Some(url) = crate::proxy::antigravity::extract_validation_url(raw) {
            return Some(url);
        }
        let lower = raw.to_ascii_lowercase();
        for marker in ["validation_url:", "validation_url=", "validationurl:"] {
            if let Some(pos) = lower.find(marker) {
                let after = &raw[pos + marker.len()..];
                if let Some(url) = extract_all_https_urls(after).into_iter().next() {
                    if !is_generic_google_help_url(&url) {
                        return Some(url);
                    }
                }
            }
        }
    }

    let non_help_urls: Vec<String> = extract_all_https_urls(raw)
        .into_iter()
        .filter(|u| !is_generic_google_help_url(u))
        .collect();

    if prefer_verify {
        if let Some(acct_url) = non_help_urls.iter().find(|u| {
            let l = u.to_ascii_lowercase();
            l.contains("accounts.google.com") || l.contains("myaccount.google.com")
        }) {
            return Some(acct_url.clone());
        }
    }

    non_help_urls.into_iter().next()
}

fn requires_appeal(lower: &str) -> bool {
    lower.contains("terms of service")
        || lower.contains("tos_violation")
        || lower.contains("account_disabled")
        || lower.contains("submit an appeal")
        || lower.contains("service has been disabled")
}

fn requires_verification(lower: &str) -> bool {
    lower.contains("validation_required")
        || lower.contains("validation_url")
        || lower.contains("validationurl")
        || lower.contains("verify your account")
        || lower.contains("account verification")
}

pub(super) fn requires_account_action(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    requires_appeal(&lower) || requires_verification(&lower)
}

pub fn classify_account_error(raw: &str, lang: &str) -> AccountErrorClassification {
    let lower = raw.to_ascii_lowercase();
    let lang_norm = lang.to_ascii_lowercase();

    // Both verification and appeal links can arrive under validation_url.
    if !requires_appeal(&lower) && requires_verification(&lower) {
        let summary = match lang_norm.as_str() {
            "ru" => "Требуется подтверждение личности (верификация Google-аккаунта). Перейдите по ссылке ниже и подтвердите аккаунт, затем нажмите «Тест аккаунта».".to_string(),
            "zh" => "需要验证 Google 账号身份 (VALIDATION_REQUIRED)。请点击下方链接完成验证后再次测试账号。".to_string(),
            _ => "Google account verification required (VALIDATION_REQUIRED). Open the verification link below, complete verification, then re-test the account.".to_string(),
        };
        return AccountErrorClassification {
            kind: "verify",
            action_url: extract_action_url(raw, true)
                .unwrap_or_else(|| "https://accounts.google.com/".to_string()),
            localized_summary: summary,
        };
    }

    if requires_appeal(&lower) {
        let summary = match lang_norm.as_str() {
            "ru" => "Доступ к сервису для этого аккаунта отключён Google (нарушение Terms of Service). Можно подать апелляцию по ссылке или заменить аккаунт.".to_string(),
            "zh" => "Google 已停用该账号的此项服务（违反 Terms of Service）。可点击下方链接提交申诉或更换账号。".to_string(),
            _ => "Service disabled by Google for this account (Terms of Service violation). Submit an appeal via the link below or switch to another account.".to_string(),
        };
        return AccountErrorClassification {
            kind: "appeal",
            action_url: extract_action_url(raw, false)
                .unwrap_or_else(|| "https://support.google.com/accounts/contact/suspended".to_string()),
            localized_summary: summary,
        };
    }

    if lower.contains("invalid_grant")
        || lower.contains("token expired")
        || lower.contains("401")
        || lower.contains("unauthenticated")
        || lower.contains("re-login")
    {
        let summary = match lang_norm.as_str() {
            "ru" => "OAuth-сессия истекла или токен отозван. Требуется повторный вход через браузер (Browser Login).".to_string(),
            "zh" => "OAuth 会话已过期或被吊销，请重新通过浏览器登录授权。".to_string(),
            _ => "OAuth session expired or revoked. Please re-authenticate using Browser Login (OAuth).".to_string(),
        };
        return AccountErrorClassification {
            kind: "relogin",
            action_url: String::new(),
            localized_summary: summary,
        };
    }

    if lower.contains("429") || lower.contains("quota") || lower.contains("resource_exhausted") {
        let summary = match lang_norm.as_str() {
            "ru" => "Временное ограничение или исчерпание квоты запросов (HTTP 429).".to_string(),
            "zh" => "请求配额已耗尽或触发速率限制 (HTTP 429)。".to_string(),
            _ => "Temporary rate limit or quota exhaustion (HTTP 429).".to_string(),
        };
        return AccountErrorClassification {
            kind: "quota",
            action_url: String::new(),
            localized_summary: summary,
        };
    }

    AccountErrorClassification {
        kind: "relogin",
        action_url: extract_action_url(raw, false).unwrap_or_default(),
        localized_summary: raw.to_string(),
    }
}

pub async fn run_account_health_check(
    state: &AppState,
    account_id: &str,
) -> (bool, u64, String, Option<String>) {
    let t0 = std::time::Instant::now();
    let (mut account, platform, ide_ver, spoof_arch, lang) = {
        let cfg = state.config.read();
        let Some(acc) = cfg.accounts.iter().find(|a| a.id == account_id).cloned() else {
            return (false, 0, "Account not found".to_string(), None);
        };
        (
            acc,
            cfg.resolved_platform().to_string(),
            cfg.spoof_ide_version.clone(),
            cfg.spoof_arch.clone(),
            cfg.language.clone(),
        )
    };

    let client = match state.get_client_for_account(&account) {
        Ok(client) => client,
        Err(_) => return (false, 0, "Invalid account proxy configuration".to_string(), None),
    };
    let mut token = account.api_key.clone();
    if token.trim().is_empty() || token.trim() == "demo" {
        if let Some(fresh) = refresh_account_token_and_save(state, &account).await {
            token = fresh;
            account.api_key = token.clone();
        }
    }

    let test_model = account
        .available_models
        .iter()
        .find(|m| !m.disabled && m.modality != "image" && m.id.to_lowercase().contains("flash"))
        .or_else(|| {
            account
                .available_models
                .iter()
                .find(|m| !m.disabled && m.modality != "image")
        })
        .map(|m| m.id.clone())
        .unwrap_or_else(|| "gemini-2.5-flash".to_string());

    let project_id = account
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("aicode-consumers");
    let (request_id, _) = crate::proxy::antigravity::build_official_request_id("agent", None, None, 1);
    let mut payload = serde_json::json!({
        "project": project_id,
        "requestId": request_id,
        "request": {
            "contents": [{ "role": "user", "parts": [{ "text": "ping" }] }],
            "generationConfig": { "maxOutputTokens": 4, "temperature": 0.0 }
        },
        "model": crate::proxy::antigravity::normalize_antigravity_upstream_model(&test_model),
        "userAgent": "antigravity",
    });
    if let Some(rt) = crate::proxy::antigravity::configured_request_type_mode() {
        payload["requestType"] = serde_json::json!(rt);
    }
    crate::proxy::antigravity::align_official_envelope(&mut payload);

    let mut last_err = "No response from upstream".to_string();
    let mut ok = false;

    for attempt in 0..2 {
        let mut req_headers = build_upstream_headers_json(
            &token,
            &platform,
            &ide_ver,
            &spoof_arch,
            &test_model,
        );
        super::apply_user_project_header(&mut req_headers, account.project_id.as_deref());

        let endpoint = crate::proxy::antigravity::GENERATE_ENDPOINTS[0];
        match client
            .post(endpoint)
            .headers(req_headers)
            .timeout(std::time::Duration::from_secs(12))
            .json(&payload)
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    ok = true;
                    break;
                }
                let body = resp.text().await.unwrap_or_default();
                if status == StatusCode::UNAUTHORIZED && attempt == 0 && !super::is_non_retryable_auth_block(status, &body) {
                    if let Some(fresh) = refresh_account_token_and_save(state, &account).await {
                        token = fresh;
                        account.api_key = token.clone();
                        continue;
                    }
                }
                let clean = crate::proxy::antigravity::extract_clean_error_message(&body);
                last_err = format!("HTTP {}: {}", status.as_u16(), clean);
                // If upstream returned a validation_url or appeal URL in raw JSON, preserve it in last_err
                if let Some(raw_url) = crate::proxy::antigravity::extract_validation_url(&body)
                    .or_else(|| extract_action_url(&body, false))
                {
                    if !last_err.contains(&raw_url) {
                        last_err.push_str(&format!(" ({})", raw_url));
                    }
                }
                break;
            }
            Err(e) => {
                last_err = format!("Network error: {}", e);
                break;
            }
        }
    }

    let elapsed_ms = t0.elapsed().as_millis() as u64;
    {
        let mut cfg = state.config.write();
        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == account_id) {
            if ok {
                if acc.status == "ERROR" && acc.error_message != account.error_message {
                    return (false, elapsed_ms, acc.error_message.clone().unwrap_or_default(), None);
                }
                acc.status = if acc.is_active {
                    "ACTIVE".to_string()
                } else if acc.auto_disabled_by_quota_reserve {
                    "QUOTA_RESERVE".to_string()
                } else {
                    "DISABLED".to_string()
                };
                acc.error_message = None;
                state.balancer.reset_health(account_id);
            } else {
                acc.status = "ERROR".to_string();
                acc.is_active = false;
                acc.auto_disabled_by_quota_reserve = false;
                acc.error_message = Some(last_err.clone());
                state.balancer.reset_health(account_id);
            }
            cfg.rebuild_models_from_accounts();
        }
    }
    crate::config::AppConfig::save_in_background(&state.config);
    state
        .cfg_version
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    if ok {
        let ok_msg = match lang.to_ascii_lowercase().as_str() {
            "ru" => format!("Аккаунт работает ({} мс)", elapsed_ms),
            "zh" => format!("账号正常可用 ({} ms)", elapsed_ms),
            _ => format!("Account healthy ({} ms)", elapsed_ms),
        };
        (true, elapsed_ms, ok_msg, None)
    } else {
        (false, elapsed_ms, last_err.clone(), Some(last_err))
    }
}

/// Build the 403 body when a model cannot be served. Distinguishes an explicit
/// admin/upstream disable from "all accounts are banned or switched off", which
/// otherwise looked like an administrator decision and confused users.
pub fn model_rejection_message(cfg: &crate::config::AppConfig, model: &str) -> String {
    let (base, _) = crate::config::AppConfig::strip_effort_suffix(model);
    let clean_base = base.strip_suffix("-disabled").unwrap_or(base);
    let entry = cfg.models.iter().find(|m| {
        m.id.eq_ignore_ascii_case(model)
            || m.id.eq_ignore_ascii_case(base)
            || m.id.eq_ignore_ascii_case(clean_base)
    });
    if let Some(m) = entry {
        if m.is_enabled && m.availability_status == "unavailable" {
            return format!(
                "Model '{}' is currently unavailable: no active account can serve it (all accounts are disabled, cooling down or banned). Re-enable an account or add a new one.",
                model
            );
        }
        if m.is_enabled && m.availability_status == "exhausted" {
            return format!(
                "Model '{}' is out of quota on every active account. Wait for the quota reset or add another account.",
                model
            );
        }
    }
    format!("Model '{}' is disabled by administrator in settings.", model)
}

use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static RUNTIME_STANDARDIZED_ERRORS: AtomicBool = AtomicBool::new(true);

fn runtime_lang_lock() -> &'static RwLock<String> {
    static LOCK: OnceLock<RwLock<String>> = OnceLock::new();
    LOCK.get_or_init(|| RwLock::new("en".to_string()))
}

pub fn set_runtime_error_formatting(standardized: bool, lang: &str) {
    RUNTIME_STANDARDIZED_ERRORS.store(standardized, Ordering::Relaxed);
    *runtime_lang_lock().write() = lang.trim().to_string();
}

pub fn runtime_standardized_error_handling() -> bool {
    RUNTIME_STANDARDIZED_ERRORS.load(Ordering::Relaxed)
}

pub fn format_runtime_safety_block_message() -> String {
    let standardized = RUNTIME_STANDARDIZED_ERRORS.load(Ordering::Relaxed);
    let lang = runtime_lang_lock().read().clone();
    format_amr_error_message(
        "safety_block: Model aborted generation due to its built-in safety filter (content_filter).",
        StatusCode::UNPROCESSABLE_ENTITY,
        &lang,
        standardized,
    )
}

pub fn format_amr_error_message(raw: &str, status: StatusCode, lang: &str, standardized: bool) -> String {
    if !standardized {
        return raw.to_string();
    }
    if raw.starts_with("AMR: ") {
        return raw.to_string();
    }
    let lang_norm = lang.to_lowercase();
    let lower_raw = raw.to_lowercase();
    let is_ru = lang_norm == "ru";
    let is_zh = lang_norm == "zh";

    let prefix = match status {
        StatusCode::TOO_MANY_REQUESTS => {
            if lower_raw.contains("model_capacity_exhausted") || lower_raw.contains("capacity") {
                if is_ru { "AMR: Нагрузка серверов — " } else if is_zh { "AMR: 服务器拥堵 — " } else { "AMR: Server Capacity — " }
            } else if is_ru {
                "AMR: Лимит — "
            } else if is_zh {
                "AMR: 限流/配额 — "
            } else {
                "AMR: Limit — "
            }
        }
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::PAYLOAD_TOO_LARGE => {
            if is_ru { "AMR: Ошибка запроса — " } else if is_zh { "AMR: 请求错误 — " } else { "AMR: Request Error — " }
        }
        StatusCode::UNPROCESSABLE_ENTITY => {
            if is_ru { "AMR: Блокировка безопасности — " } else if is_zh { "AMR: 安全拦截 — " } else { "AMR: Safety Block — " }
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            if lower_raw.contains("disabled") && (lower_raw.contains("model") || lower_raw.contains("модел") || lower_raw.contains("unavailable")) {
                ""
            } else if requires_account_action(raw)
                || lower_raw.contains("subscription_required")
                || lower_raw.contains("account_disabled")
                || lower_raw.contains("tos_violation")
                || lower_raw.contains("invalid_grant")
                || lower_raw.contains("expired")
                || lower_raw.contains("unauthenticated")
            {
                if is_ru { "AMR: Ошибка аккаунта — " } else if is_zh { "AMR: 账号认证 — " } else { "AMR: Auth Error — " }
            } else if is_ru {
                "AMR: Ошибка доступа / спуфинга — "
            } else if is_zh {
                "AMR: 访问/伪装错误 — "
            } else {
                "AMR: Access / Spoof Error — "
            }
        }
        StatusCode::SERVICE_UNAVAILABLE => {
            if lower_raw.contains("overloaded") || lower_raw.contains("capacity") || lower_raw.contains("upstream") {
                if is_ru { "AMR: Ошибка сервера — " } else if is_zh { "AMR: 服务器错误 — " } else { "AMR: Server Error — " }
            } else if is_ru {
                "AMR: Пул аккаунтов — "
            } else if is_zh {
                "AMR: 账号池 — "
            } else {
                "AMR: Pool — "
            }
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT | StatusCode::BAD_GATEWAY | StatusCode::INTERNAL_SERVER_ERROR => {
            if is_ru { "AMR: Ошибка сервера — " } else if is_zh { "AMR: 服务器错误 — " } else { "AMR: Server Error — " }
        }
        _ => {
            if is_ru { "AMR: Ошибка — " } else if is_zh { "AMR: 错误 — " } else { "AMR: Error — " }
        }
    };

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
        StatusCode::BAD_REQUEST => {
            if lower_raw.contains("location is not supported")
                || lower_raw.contains("not supported for the api use")
                || lower_raw.contains("not available in your country")
                || lower_raw.contains("country_not_supported")
                || lower_raw.contains("region_not_supported")
                || (lower_raw.contains("failed_precondition")
                    && (lower_raw.contains("location")
                        || lower_raw.contains("region")
                        || lower_raw.contains("country")))
            {
                match lang_norm.as_str() {
                    "ru" => "Геоблокировка Google: ваш текущий IP / регион (или VPN) не поддерживается для этой модели (HTTP 400 FAILED_PRECONDITION). Смените страну VPN или прокси.".to_string(),
                    "zh" => "Google 地区限制：当前 IP 所在国家/地区（或 VPN 节点）不支持该 API (HTTP 400 FAILED_PRECONDITION)，请更换代理或 VPN 地区。".to_string(),
                    _ => "Google Geo-Block: Your current IP location/region (or VPN exit) is not supported for this API (HTTP 400 FAILED_PRECONDITION). Switch VPN region or proxy.".to_string(),
                }
            } else if lower_raw.contains("context")
                || lower_raw.contains("too many tokens")
                || lower_raw.contains("exceeds the maximum")
            {
                match lang_norm.as_str() {
                    "ru" => "Превышен лимит контекста / токенов модели (HTTP 400). Сократите историю или размер запроса.".to_string(),
                    "zh" => "请求上下文或 Token 数量超出模型上限 (HTTP 400)，请精简对话历史后重试。".to_string(),
                    _ => "Context length or token limit exceeded for this model (HTTP 400). Shorten the conversation or payload.".to_string(),
                }
            } else if !raw.trim().is_empty() {
                match lang_norm.as_str() {
                    "ru" => format!("Некорректный запрос или параметры модели (HTTP 400): {}", raw.trim()),
                    "zh" => format!("请求格式或模型参数错误 (HTTP 400): {}", raw.trim()),
                    _ => format!("Invalid request or model parameters (HTTP 400): {}", raw.trim()),
                }
            } else {
                match lang_norm.as_str() {
                    "ru" => "Некорректный формат запроса или параметров модели (HTTP 400 INVALID_ARGUMENT).".to_string(),
                    "zh" => "请求格式或模型参数无效 (HTTP 400 INVALID_ARGUMENT)。".to_string(),
                    _ => "Invalid request payload or model parameters (HTTP 400 INVALID_ARGUMENT).".to_string(),
                }
            }
        }
        StatusCode::PAYLOAD_TOO_LARGE => match lang_norm.as_str() {
            "ru" => "Слишком большой размер запроса или вложений (HTTP 413).".to_string(),
            "zh" => "请求体或附件体积过大 (HTTP 413)。".to_string(),
            _ => "Request payload or attachment size is too large (HTTP 413).".to_string(),
        },
        StatusCode::SERVICE_UNAVAILABLE => {
            if lower_raw.contains("overloaded") || lower_raw.contains("capacity") || lower_raw.contains("upstream") {
                match lang_norm.as_str() {
                    "ru" => "Сервер Google временно перегружен (HTTP 503). Повторите запрос чуть позже.".to_string(),
                    "zh" => "Google 上游服务当前过载不可用 (HTTP 503)，请稍后重试。".to_string(),
                    _ => "Upstream Google service is temporarily overloaded (HTTP 503). Please retry shortly.".to_string(),
                }
            } else {
                match lang_norm.as_str() {
                    "ru" => "Нет доступных активных аккаунтов в пуле AMR. Добавьте или включите аккаунт во вкладке Accounts.".to_string(),
                    "zh" => "AMR 账号池中没有可用的活跃账号，请在 Accounts 页面添加或启用账号。".to_string(),
                    _ => "No active accounts available in AMR pool. Add or enable an account in the Accounts tab.".to_string(),
                }
            }
        }
        StatusCode::UNPROCESSABLE_ENTITY => {
            match lang_norm.as_str() {
                "ru" => "Модель прервала генерацию из-за встроенного фильтра безопасности (пустой ответ / content_filter).".to_string(),
                "zh" => "模型因内置安全过滤器中止了生成（空响应 / content_filter）。".to_string(),
                _ => "Model aborted generation due to its built-in safety filter (empty output / content_filter).".to_string(),
            }
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            if lower_raw.contains("disabled") && (lower_raw.contains("model") || lower_raw.contains("модел") || lower_raw.contains("unavailable")) {
                raw.to_string()
            } else if lower_raw.contains("location is not supported")
                || lower_raw.contains("not supported for the api use")
                || lower_raw.contains("not available in your country")
                || lower_raw.contains("country_not_supported")
                || lower_raw.contains("region_not_supported")
            {
                match lang_norm.as_str() {
                    "ru" => "Геоблокировка Google: ваш текущий IP / регион (или VPN) не поддерживается для этой модели (HTTP 403). Смените страну VPN или прокси.".to_string(),
                    "zh" => "Google 地区限制：当前 IP 所在国家/地区（或 VPN 节点）不支持该 API (HTTP 403)，请更换代理或 VPN 地区。".to_string(),
                    _ => "Google Geo-Block: Your current IP location/region (or VPN exit) is not supported for this API (HTTP 403). Switch VPN region or proxy.".to_string(),
                }
            } else if !requires_appeal(&lower_raw) && requires_verification(&lower_raw) {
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
            } else if requires_appeal(&lower_raw) {
                match lang_norm.as_str() {
                    "ru" => "Аккаунт заблокирован или отключён со стороны Google (403 ACCOUNT_DISABLED / TOS_VIOLATION).".to_string(),
                    "zh" => "该 Google 账号已被封禁或停用 (403 ACCOUNT_DISABLED / TOS_VIOLATION)。".to_string(),
                    _ => "Google account has been disabled or flagged for ToS violation (403).".to_string(),
                }
            } else if lower_raw.contains("invalid_grant") || lower_raw.contains("expired") || lower_raw.contains("unauthenticated") {
                match lang_norm.as_str() {
                    "ru" => "OAuth-токен Google истёк или отозван. Перелогиньтесь через браузер во вкладке Accounts.".to_string(),
                    "zh" => "Google OAuth 令牌已过期或被吊销，请在 Accounts 页面重新登录。".to_string(),
                    _ => "Google OAuth token expired or revoked. Please re-login via browser in Accounts.".to_string(),
                }
            } else {
                match lang_norm.as_str() {
                    "ru" => "Ошибка авторизации Google OAuth или доступ запрещен (HTTP 401/403).".to_string(),
                    "zh" => "Google OAuth 认证失败或权限不足 (HTTP 401/403)。".to_string(),
                    _ => "Authentication failure or permission denied (HTTP 401/403).".to_string(),
                }
            }
        }
        StatusCode::NOT_FOUND => match lang_norm.as_str() {
            "ru" => "Запрошенная модель или ресурс не найден (HTTP 404). Проверьте ID модели в настройках.".to_string(),
            "zh" => "请求的模型或资源未找到 (HTTP 404)，请检查设置中的模型 ID。".to_string(),
            _ => "The requested model or resource was not found (HTTP 404). Please verify model ID in settings.".to_string(),
        },
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => match lang_norm.as_str() {
            "ru" => "Истекло время ожидания ответа от сервера Google (таймаут). Повторите запрос.".to_string(),
            "zh" => "等待 Google 上游响应超时，请稍后重试。".to_string(),
            _ => "Timed out waiting for upstream Google response. Please retry.".to_string(),
        },
        StatusCode::BAD_GATEWAY => {
            if lower_raw.contains("proxy") || lower_raw.contains("socks") || lower_raw.contains("dns") || lower_raw.contains("connection refused") {
                match lang_norm.as_str() {
                    "ru" => "Ошибка сетевого подключения или прокси-сервера при обращении к Google (HTTP 502). Проверьте прокси в настройках аккаунта.".to_string(),
                    "zh" => "连接 Google 时发生网络或代理错误 (HTTP 502)，请检查账号代理配置。".to_string(),
                    _ => "Network or proxy connection error reaching Google (HTTP 502). Check account proxy settings.".to_string(),
                }
            } else {
                match lang_norm.as_str() {
                    "ru" => "Вышестоящий сервис Google Antigravity вернул ошибку шлюза (HTTP 502).".to_string(),
                    "zh" => "上游 Google Antigravity 服务网关异常 (HTTP 502)。".to_string(),
                    _ => "Upstream Google Antigravity gateway error (HTTP 502).".to_string(),
                }
            }
        }
        _ => raw.to_string(),
    };
    format!("{}{}", prefix, detail)
}

pub async fn test_proxy_connection(proxy_url: &str) -> Result<u64, String> {
    let clean = proxy_url.trim();
    if clean.is_empty() {
        return Err("Proxy URL is empty".to_string());
    }
    let client = super::build_gfe_wreq_client(usize::MAX, Some(clean))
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
        return (403, 0, model_rejection_message(&cfg, model_id));
    }

    // 1. Audio STT (Gemini Transcribe) diagnostics
    if model_id.contains("whisper") || model_id.contains("transcrib") {
        use base64::Engine;
        let sample_pcm = vec![0u8; 3200];
        let wav_data = crate::proxy::audio::wrap_pcm_in_wav(&sample_pcm, 16000, 1, 16);
        let base64_audio = base64::engine::general_purpose::STANDARD.encode(&wav_data);
        let gemini_model = crate::proxy::audio::pick_dynamic_gemini_model(state, "chat", Some(model_id));
        let res = crate::proxy::server::upstream::execute_generate_content(state, &gemini_model, |acc| {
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
                crate::proxy::balancer::RoutingError::ModelNotAvailable { .. } => 404,
                _ => 429,
            };
            return (code, t0.elapsed().as_millis() as u64, format!("Routing failed: {}", e));
        }
    };

    let _slot_guard = state
        .balancer
        .acquire_account_slot(&account.id, cfg.max_concurrent_per_account, cfg.request_pacing_ms)
        .await;

    let (target_model, _) = crate::proxy::router::resolve_model_with_effort(model_id, &account, None);
    let client = match state.get_client_for_account(&account) {
        Ok(client) => client,
        Err(_) => return (502, t0.elapsed().as_millis() as u64, "Invalid account proxy configuration".to_string()),
    };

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

    let platform = cfg.resolved_platform();
    let ide_ver = cfg.spoof_ide_version.clone();
    let spoof_arch = cfg.spoof_arch.clone();

    let is_chat = !target_model.contains("transcrib") && target_model != "web-search";
    let mut headers = if is_chat {
        build_upstream_headers(
&account.api_key,
platform,
&ide_ver,
&spoof_arch,
&target_model,
)
    } else {
        build_upstream_headers_json(
&account.api_key,
platform,
&ide_ver,
&spoof_arch,
&target_model,
)
    };
    super::apply_user_project_header(&mut headers, account.project_id.as_deref());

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
                }
                let code = resp.status();
                let err_text = resp.text().await.unwrap_or_default();
                if super::is_non_retryable_auth_block(code, &err_text) || status == 403 {
                    let message = crate::proxy::antigravity::extract_clean_error_message(&err_text);
                    super::mark_account_auth_error(state, &account, code, &message);
                    return (status, latency, format!("Upstream HTTP {status}: {message}"));
                }
                if status == 401 && account.refresh_token.is_some() {
                    if let Some(fresh_token) = refresh_account_token_and_save(state, &account).await {
                            account.api_key = fresh_token;
                            let mut retry_headers = if is_chat {
                                build_upstream_headers(
&account.api_key,
platform,
&ide_ver,
&spoof_arch,
&target_model,
)
                            } else {
                                build_upstream_headers_json(
&account.api_key,
platform,
&ide_ver,
&spoof_arch,
&target_model,
)
                            };
                            super::apply_user_project_header(&mut retry_headers, account.project_id.as_deref());
                            if let Ok(retry_resp) = client.post(endpoint_url).headers(retry_headers).json(&test_payload).send().await {
                                let retry_status = retry_resp.status().as_u16();
                                let retry_lat = t0.elapsed().as_millis() as u64;
                                if retry_resp.status().is_success() {
                                    state.balancer.record_success(&account.id);
                                    return (retry_status, retry_lat, "OK: Model is responsive and healthy (token auto-refreshed)".to_string());
                                } else {
                                    let code = retry_resp.status();
                                    let err_text = retry_resp.text().await.unwrap_or_default();
                                    if matches!(retry_status, 401 | 403) || super::is_non_retryable_auth_block(code, &err_text) {
                                        super::mark_account_auth_error(state, &account, code, &crate::proxy::antigravity::extract_clean_error_message(&err_text));
                                    }
                                    return (retry_status, retry_lat, format!("Upstream HTTP {}: {}", retry_status, err_text));
                                }
                            }
                        }
                    return (status, latency, format!("Upstream HTTP {}: Authentication failed", status));
                } else {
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
