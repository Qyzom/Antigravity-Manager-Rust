use super::{configured_ua_for_config, refresh_account_token_and_save, AppState};
use crate::config::AppConfig;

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
    if ensure_project_id {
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

    if quota_res.is_err() {
        {
            if let Some(fresh_token) =
                refresh_account_token_and_save(app_state, &acc_snapshot).await
            {
                token = fresh_token;
                if ensure_project_id {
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
                    acc.available_models = acc_models;
                    acc.quota_used = used;
                    acc.quota_limit = limit;
                    acc.quota_reset = reset;
                    acc.claude_percent = detailed_quota.claude_percent;
                    acc.claude_reset = detailed_quota.claude_reset;
                    acc.claude_weekly_percent = detailed_quota.claude_weekly_percent;
                    acc.claude_weekly_reset = detailed_quota.claude_weekly_reset;
                    acc.gemini_percent = detailed_quota.gemini_percent;
                    acc.gemini_reset = detailed_quota.gemini_reset;
                    acc.gemini_weekly_percent = detailed_quota.gemini_weekly_percent;
                    acc.gemini_weekly_reset = detailed_quota.gemini_weekly_reset;
                    if acc.status != "ERROR" {
                        acc.error_message = None;
                        acc.status = if acc.is_active {
                            "ACTIVE".to_string()
                        } else {
                            "DISABLED".to_string()
                        };
                    }
                    acc.tier = crate::proxy::antigravity::refine_tier_from_models(
                        fetched_tier.as_deref().unwrap_or(&acc.tier),
                        &acc.available_models,
                        detailed_quota.claude_percent,
                    );
                }
                cfg.rebuild_models_from_accounts();
            }
            AppConfig::save_async(&app_state.config).await;
            app_state
                .cfg_version
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            true
        }
        Err(e) => {
            let err_str = e.to_string();
            let is_auth = err_str.contains("401")
                || err_str.contains("403")
                || err_str.contains("invalid_grant");
            if is_auth || mark_error_on_any_failure {
                {
                    let mut cfg = app_state.config.write();
                    if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                        acc.status = "ERROR".to_string();
                        if acc.refresh_token.is_none() {
                            acc.error_message = Some("Google OAuth access token (ya29...) has expired. Please Login via Browser to obtain a persistent session.".to_string());
                        } else if is_auth {
                            acc.error_message = Some(format!("Authentication failed: {}", err_str));
                        } else {
                            acc.error_message = Some(err_str.clone());
                        }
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
