use super::{configured_ua_for_config, refresh_account_token_and_save, AppState};
use crate::config::{AppConfig, UpstreamAccount};

fn pending_account_action(acc: &UpstreamAccount) -> bool {
    acc.status == "ERROR"
        && acc.error_message.as_deref().is_some_and(super::diagnostics::requires_account_action)
}

pub async fn sync_account_quota_and_models(
    app_state: &AppState,
    acc_id: &str,
    ensure_project_id: bool,
    mark_error_on_any_failure: bool,
) -> bool {
    let acc_snapshot = {
        let cfg = app_state.config.read();
        cfg.accounts.iter().find(|a| a.id == acc_id).cloned()
    };
    let Some(acc_snapshot) = acc_snapshot else {
        return false;
    };
    if pending_account_action(&acc_snapshot) {
        return false;
    }

    let mut token = acc_snapshot.api_key.clone();
    let mut pid = acc_snapshot.project_id.clone();
    let client = match app_state.get_client_for_account(&acc_snapshot) {
        Ok(client) => client,
        Err(_) => {
            log::warn!("Invalid proxy configuration for account {}", acc_id);
            return false;
        }
    };
    let ua = {
        let cfg = app_state.config.read();
        configured_ua_for_config(&cfg)
    };

    let mut fetched_tier = None;
    // A manual refresh previously paid for an extra loadCodeAssist round-trip even when the
    // account already had a valid project_id. Only resolve it when it is actually missing.
    let needs_project_lookup =
        ensure_project_id && (pid.is_none() || pid.as_deref() == Some("aicode-consumers"));
    if needs_project_lookup {
        let (pid_opt, tier) = crate::proxy::antigravity::fetch_project_and_optional_tier_with_ua(
            &client,
            &token,
            Some(&ua),
        )
        .await;
        if pid_opt.is_some() && (pid.is_none() || pid.as_deref() == Some("aicode-consumers")) {
            pid = pid_opt.clone();
        }
        {
            let mut cfg = app_state.config.write();
            if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                if let Some(new_pid) = pid_opt {
                    if acc.project_id.is_none()
                        || acc.project_id.as_deref() == Some("aicode-consumers")
                    {
                        acc.project_id = Some(new_pid);
                    }
                }
                fetched_tier = tier;
            }
        }
        AppConfig::save_async(&app_state.config).await;
    }

    let mut quota_res = crate::proxy::antigravity::fetch_account_models_and_quota_with_ua(
        &client,
        &token,
        pid.as_deref(),
        Some(&ua),
    )
    .await;

    if quota_res.as_ref().is_err_and(|err| err.starts_with("Upstream HTTP 401:")
        && !super::is_non_retryable_auth_block(axum::http::StatusCode::UNAUTHORIZED, err)) {
        {
            if let Some(fresh_token) =
                refresh_account_token_and_save(app_state, &acc_snapshot).await
            {
                token = fresh_token;
                if ensure_project_id
                    && (pid.is_none() || pid.as_deref() == Some("aicode-consumers"))
                {
                    let (pid_opt, tier) =
                        crate::proxy::antigravity::fetch_project_and_optional_tier_with_ua(
                            &client,
                            &token,
                            Some(&ua),
                        )
                        .await;
                    if pid_opt.is_some()
                        && (pid.is_none() || pid.as_deref() == Some("aicode-consumers"))
                    {
                        pid = pid_opt.clone();
                    }
                    {
                        let mut cfg = app_state.config.write();
                        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                            if let Some(new_pid) = pid_opt {
                                if acc.project_id.is_none()
                                    || acc.project_id.as_deref() == Some("aicode-consumers")
                                {
                                    acc.project_id = Some(new_pid);
                                }
                            }
                            fetched_tier = tier;
                        }
                    }
                    AppConfig::save_async(&app_state.config).await;
                }
                quota_res = crate::proxy::antigravity::fetch_account_models_and_quota_with_ua(
                    &client,
                    &token,
                    pid.as_deref(),
                    Some(&ua),
                )
                .await;
            }
        }
    }

    match quota_res {
        Ok((acc_models, _models, used, limit, reset, detailed_quota)) => {
            {
                let mut cfg = app_state.config.write();
                if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                    // A quota response is not proof that inference access was restored.
                    if pending_account_action(acc) {
                        return false;
                    }
                    acc.available_models = acc_models;
                    acc.quota_used = used;
                    acc.quota_limit = limit;
                    acc.quota_reset = reset;
                    acc.claude_percent = detailed_quota.claude_percent;
                    acc.claude_reset = detailed_quota.claude_reset;
                    acc.claude_reset_at = detailed_quota.claude_reset_at;
                    acc.claude_weekly_percent = detailed_quota.claude_weekly_percent;
                    acc.claude_weekly_reset = detailed_quota.claude_weekly_reset;
                    acc.claude_weekly_reset_at = detailed_quota.claude_weekly_reset_at;
                    acc.gemini_percent = detailed_quota.gemini_percent;
                    acc.gemini_reset = detailed_quota.gemini_reset;
                    acc.gemini_reset_at = detailed_quota.gemini_reset_at;
                    acc.gemini_weekly_percent = detailed_quota.gemini_weekly_percent;
                    acc.gemini_weekly_reset = detailed_quota.gemini_weekly_reset;
                    acc.gemini_weekly_reset_at = detailed_quota.gemini_weekly_reset_at;
                    acc.error_message = None;
                    acc.status = if acc.is_active {
                        "ACTIVE".to_string()
                    } else if acc.auto_disabled_by_quota_reserve {
                        "QUOTA_RESERVE".to_string()
                    } else {
                        "DISABLED".to_string()
                    };
                    acc.tier = crate::proxy::antigravity::refine_tier_from_models(
                        fetched_tier.as_deref().unwrap_or(&acc.tier),
                        &acc.available_models,
                        detailed_quota.claude_percent,
                    );
                    app_state
                        .balancer
                        .reconcile_synced_account_models(acc_id, &acc.available_models);
                }
                cfg.apply_quota_reserve_for_account(acc_id);
                cfg.rebuild_models_from_accounts();
            }
            {
                let cfg = app_state.config.read();
                if cfg.notify_on_low_quota {
                    let thr = cfg.notify_quota_threshold as i32;
                    if cfg.notify_quota_scope == "overall" {
                        let active: Vec<_> = cfg.accounts.iter().filter(|a| a.is_active && a.status != "ERROR").collect();
                        if !active.is_empty() {
                            let n = active.len() as i32;
                            let cl_5h = active.iter().map(|a| a.claude_percent).sum::<i32>() / n;
                            let cl_wk = active.iter().map(|a| a.claude_weekly_percent).sum::<i32>() / n;
                            let gm_5h = active.iter().map(|a| a.gemini_percent).sum::<i32>() / n;
                            let gm_wk = active.iter().map(|a| a.gemini_weekly_percent).sum::<i32>() / n;
                            if cl_5h <= thr || cl_wk <= thr || gm_5h <= thr || gm_wk <= thr {
                                crate::notify_error_throttled(
                                    "AMR Low Pool Quota",
                                    &format!("Pool quota <= {}% (Claude 5h: {}% / Wk: {}%, Gemini 5h: {}% / Wk: {}%)", thr, cl_5h, cl_wk, gm_5h, gm_wk),
                                );
                            }
                        }
                    } else if let Some(acc) = cfg.accounts.iter().find(|a| a.id == acc_id && a.is_active) {
                        if acc.claude_percent <= thr || acc.gemini_percent <= thr {
                            crate::notify_error_throttled(
                                "AMR Low Account Quota",
                                &format!("{} quota <= {}% (Claude: {}%, Gemini: {}%)", acc.name, thr, acc.claude_percent, acc.gemini_percent),
                            );
                        }
                    }
                }
            }
            AppConfig::save_async(&app_state.config).await;
            app_state
                .cfg_version
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            true
        }
        Err(e) => {
            let err_str = e.to_string();
            let is_auth = err_str.starts_with("Upstream HTTP 401:")
                || err_str.starts_with("Upstream HTTP 403:")
                || err_str.contains("invalid_grant")
                || super::diagnostics::requires_account_action(&err_str);
            if is_auth || mark_error_on_any_failure {
                {
                    let mut cfg = app_state.config.write();
                    if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                        if pending_account_action(acc) {
                            return false;
                        }
                        acc.status = "ERROR".to_string();
                        if is_auth {
                            acc.is_active = false;
                            acc.auto_disabled_by_quota_reserve = false;
                            app_state.balancer.clear_session_bindings(acc_id);
                        }
                        if acc.refresh_token.is_none() && err_str.starts_with("Upstream HTTP 401:") && !super::diagnostics::requires_account_action(&err_str) {
                            acc.error_message = Some("Google OAuth access token (ya29...) has expired. Please Login via Browser to obtain a persistent session.".to_string());
                        } else if is_auth {
                            acc.error_message = Some(format!("Authentication failed: {}", err_str));
                        } else {
                            acc.error_message = Some(err_str.clone());
                        }
                        cfg.rebuild_models_from_accounts();
                    }
                }
                AppConfig::save_async(&app_state.config).await;
                app_state
                    .cfg_version
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            false
        }
    }
}
