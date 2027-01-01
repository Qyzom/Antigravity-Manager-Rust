use amr::config::{AppConfig, UpstreamAccount};
use amr::i18n::{get_translations, Language};
use amr::proxy::antigravity;
use amr::proxy::balancer::LoadBalancer;
use amr::proxy::server::AppState;
use parking_lot::RwLock;
use slint::{Model, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::app::ui_helpers::*;
use crate::{AccountData, MainWindow};

#[allow(clippy::too_many_arguments)]
pub fn register_account_callbacks(
    main_window: &MainWindow,
    window_handle: slint::Weak<MainWindow>,
    config_arc: Arc<RwLock<AppConfig>>,
    balancer_arc: Arc<LoadBalancer>,
    cfg_version: Arc<AtomicU64>,
    shared_app_state: Arc<AppState>,
    account_update_states: Arc<RwLock<HashMap<String, (bool, String)>>>,
    accounts_model: Rc<VecModel<AccountData>>,
) {
    // Add account manually callback
    let c_add = Arc::clone(&config_arc);
    let v_add = Arc::clone(&cfg_version);
    let h_add = window_handle.clone();
    let s_add = Arc::clone(&shared_app_state);
    main_window.on_add_account(move || {
        if let Some(h) = h_add.upgrade() {
            if h.get_acc_adding_in_progress() {
                return;
            }
            let token = h.get_new_acc_token().to_string().trim().to_string();
            if token.is_empty() {
                return;
            }
            let proxy_input = h.get_new_acc_proxy().to_string().trim().to_string();
            let proxy_opt = if proxy_input.is_empty() {
                None
            } else {
                Some(proxy_input)
            };

            h.set_acc_adding_in_progress(true);
            h.set_acc_add_failed(false);
            h.set_acc_add_anim_tick(0);

            let c_clone = Arc::clone(&c_add);
            let v_clone = Arc::clone(&v_add);
            let state_add = Arc::clone(&s_add);
            let h_res = h_add.clone();

            let mark_failed = |h_weak: slint::Weak<MainWindow>| {
                let h_reset = h_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = h_weak.upgrade() {
                        w.set_acc_adding_in_progress(false);
                        w.set_acc_add_failed(true);
                    }
                });
                tokio::spawn(async move {
                    tokio::time::sleep(tokio::time::Duration::from_millis(3500)).await;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = h_reset.upgrade() {
                            if !w.get_acc_adding_in_progress() {
                                w.set_acc_add_failed(false);
                            }
                        }
                    });
                });
            };

            tokio::spawn(async move {
                let new_id = format!("acc-{}", uuid::Uuid::new_v4().simple());
                let (ua, tls_prof) = {
                    let cfg = c_clone.read();
                    (configured_ua_for_config(&cfg), cfg.spoof_tls_profile.clone())
                };
                let profile_idx = amr::proxy::server::resolve_tls_profile_idx(&tls_prof, &new_id);
                let http_client = match amr::proxy::server::build_gfe_wreq_client(
                    profile_idx,
                    proxy_opt.as_deref(),
                ) {
                    Ok(client) => client,
                    Err(_) => {
                        log::warn!("Invalid account proxy configuration");
                        mark_failed(h_res);
                        return;
                    }
                };
                let mut access_token = token.clone();
                let mut refresh_token_opt = None;

                if token.starts_with("1//") {
                    refresh_token_opt = Some(token.clone());
                    match antigravity::refresh_token_with_ua(&http_client, &token, Some(&ua)).await {
                        Ok(tok_res) => {
                            access_token = tok_res.access_token;
                            if tok_res.refresh_token.is_some() {
                                refresh_token_opt = tok_res.refresh_token;
                            }
                        }
                        Err(e) => {
                            log::warn!("Manual refresh token exchange failed: {}", e);
                            mark_failed(h_res);
                            return;
                        }
                    }
                }

                let user_info_res =
                    antigravity::fetch_user_info_with_ua(&http_client, &access_token, Some(&ua))
                        .await;

                let (project_id, tier) = antigravity::fetch_project_and_optional_tier_with_ua(
                    &http_client,
                    &access_token,
                    Some(&ua),
                )
                .await;

                let quota_res = antigravity::fetch_account_models_and_quota_with_ua(
                    &http_client,
                    &access_token,
                    project_id.as_deref(),
                    Some(&ua),
                )
                .await;

                let is_direct_key = access_token.starts_with("sk-");
                if !is_direct_key && user_info_res.is_err() && quota_res.is_err() {
                    log::warn!("Manual token validation failed: userinfo and quota both failed");
                    mark_failed(h_res);
                    return;
                }

                let email = match user_info_res {
                    Ok(info) => info.email,
                    Err(_) => {
                        if access_token.starts_with("sk-ant") {
                            "anthropic.direct@api".to_string()
                        } else if access_token.starts_with("sk-") {
                            "openai.direct@api".to_string()
                        } else {
                            format!(
                                "account-{}@antigravity",
                                &uuid::Uuid::new_v4().simple().to_string()[..6]
                            )
                        }
                    }
                };

                let (acc_models, _fetched_models, quota_used, quota_limit, quota_reset, detailed_quota) =
                    match quota_res {
                        Ok(res) => (res.0, Some(res.1), res.2, res.3, res.4, res.5),
                        Err(_) => {
                            let det = antigravity::fetch_user_quota_summary_with_ua(
                                &http_client,
                                &access_token,
                                Some(&ua),
                            )
                            .await;
                            (Vec::new(), None, 0, 100_000, "in 4h 00m".to_string(), det)
                        }
                    };

                let tier = antigravity::refine_tier_from_models(
                    tier.as_deref().unwrap_or("UNKNOWN"),
                    &acc_models,
                    detailed_quota.claude_percent,
                );

                let new_acc = UpstreamAccount {
                    id: new_id,
                    name: email,
                    provider: "antigravity".to_string(),
                    base_url: "https://api.anthropic.com".to_string(),
                    api_key: access_token,
                    fingerprint: "Google Antigravity Client (1.107.0)".to_string(),
                    tier,
                    quota_used,
                    quota_limit,
                    quota_reset,
                    claude_percent: detailed_quota.claude_percent,
                    claude_reset: detailed_quota.claude_reset,
                    claude_reset_at: detailed_quota.claude_reset_at,
                    claude_weekly_percent: detailed_quota.claude_weekly_percent,
                    claude_weekly_reset: detailed_quota.claude_weekly_reset,
                    claude_weekly_reset_at: detailed_quota.claude_weekly_reset_at,
                    gemini_percent: detailed_quota.gemini_percent,
                    gemini_reset: detailed_quota.gemini_reset,
                    gemini_reset_at: detailed_quota.gemini_reset_at,
                    gemini_weekly_percent: detailed_quota.gemini_weekly_percent,
                    gemini_weekly_reset: detailed_quota.gemini_weekly_reset,
                    gemini_weekly_reset_at: detailed_quota.gemini_weekly_reset_at,
                    status: "ACTIVE".to_string(),
                    error_message: None,
                    refresh_token: refresh_token_opt,
                    project_id,
                    is_active: true,
                    added_at: Some(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    ),
                    device_profile: Some(amr::config::DeviceProfile::generate()),
                    proxy_url: proxy_opt,
                    available_models: acc_models,
                    auto_disabled_by_quota_reserve: false,
                };

                let new_acc_id = new_acc.id.clone();
                {
                    let mut cfg = c_clone.write();
                    cfg.accounts.push(new_acc);
                    if cfg.active_account_id.is_none() {
                        cfg.active_account_id = Some(new_acc_id.clone());
                    }
                    cfg.rebuild_models_from_accounts();
                }
                AppConfig::save_async(&c_clone).await;

                v_clone.fetch_add(1, Ordering::SeqCst);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = h_res.upgrade() {
                        w.set_new_acc_token("".into());
                        w.set_new_acc_proxy("".into());
                        w.set_acc_adding_in_progress(false);
                        w.set_acc_add_failed(false);
                    }
                });
                let _ = amr::proxy::server::run_account_health_check(&state_add, &new_acc_id).await;
            });
        }
    });

    // Add account via Browser OAuth
    let c_oauth = Arc::clone(&config_arc);
    main_window.on_add_account_browser_oauth(move || {
        let port_oauth = c_oauth.read().port;
        let auth_url = antigravity::get_oauth_authorization_url(port_oauth);
        log::info!("Opening Google OAuth in browser: {}", auth_url);
        open_in_system(&auth_url);
    });

    // Copy Google OAuth authorization link to clipboard
    let c_oauth_copy = Arc::clone(&config_arc);
    main_window.on_copy_oauth_url(move || {
        let port_oauth = c_oauth_copy.read().port;
        let auth_url = antigravity::get_oauth_authorization_url(port_oauth);
        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(auth_url));
    });


    // Toggle account active state callback
    let c_tog = Arc::clone(&config_arc);
    let v_tog = Arc::clone(&cfg_version);
    let acc_model_tog = accounts_model.clone();
    let states_tog = Arc::clone(&account_update_states);
    let state_tog = Arc::clone(&shared_app_state);
    main_window.on_toggle_account_active(move |id_slint| {
        let id_str = id_slint.to_string();
        let (currently_active, lang) = {
            let cfg = c_tog.read();
            let act = cfg
                .accounts
                .iter()
                .find(|a| a.id == id_str)
                .map(|a| a.is_active)
                .unwrap_or(false);
            (act, Language::from_str_code(&cfg.language))
        };

        if currently_active {
            // Disabling is immediate
            {
                let mut cfg = c_tog.write();
                if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == id_str) {
                    acc.is_active = false;
                    acc.status = "DISABLED".to_string();
                    acc.auto_disabled_by_quota_reserve = false;
                }
                cfg.rebuild_models_from_accounts();
            }
            AppConfig::save_in_background(&c_tog);
            for i in 0..acc_model_tog.row_count() {
                if let Some(mut row) = acc_model_tog.row_data(i) {
                    if row.id == id_slint {
                        row.is_active = false;
                        row.status = "DISABLED".into();
                        acc_model_tog.set_row_data(i, row);
                        break;
                    }
                }
            }
            v_tog.fetch_add(1, Ordering::SeqCst);
        } else {
            // Enabling runs quota sync + real inference health check first; only enables if healthy
            let updating_lbl = match lang {
                Language::Ru => "Проверка...",
                Language::Zh => "验证中...",
                Language::Uk => "Перевірка...",
                Language::De => "Prüfe...",
                Language::Fr => "Vérif...",
                Language::Es => "Probando...",
                Language::Pt => "A testar...",
                Language::Ja => "確認中...",
                Language::Ko => "확인 중...",
                Language::It => "Verifica...",
                Language::Pl => "Sprawdzanie...",
                Language::Tr => "Kontrol...",
                Language::Vi => "Đang kiểm tra...",
                Language::En => "Checking...",
            };
            states_tog
                .write()
                .insert(id_str.clone(), (true, updating_lbl.to_string()));
            v_tog.fetch_add(1, Ordering::SeqCst);

            let c_clone = Arc::clone(&c_tog);
            let v_clone = Arc::clone(&v_tog);
            let states_clone = Arc::clone(&states_tog);
            let state_clone = Arc::clone(&state_tog);
            tokio::spawn(async move {
                let (_, health) = tokio::join!(
                    sync_account_quota_and_models(&state_clone, &id_str, true, true),
                    amr::proxy::server::run_account_health_check(&state_clone, &id_str)
                );
                let (can_enable, no_quota) = {
                    let cfg = c_clone.read();
                    cfg.accounts
                        .iter()
                        .find(|a| a.id == id_str)
                        .map(|a| {
                            let ok_err = a.status != "ERROR";
                            let has_q = a.has_usable_quota();
                            (health.0 && ok_err && has_q, health.0 && ok_err && !has_q)
                        })
                        .unwrap_or((false, false))
                };
                if can_enable {
                    {
                        let mut cfg = c_clone.write();
                        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == id_str) {
                            acc.is_active = true;
                            acc.status = "ACTIVE".to_string();
                            acc.error_message = None;
                            acc.auto_disabled_by_quota_reserve = false;
                        }
                        cfg.rebuild_models_from_accounts();
                    }
                    AppConfig::save_in_background(&c_clone);
                    state_clone.balancer.reset_health(&id_str);
                }

                let current_lang = Language::from_str_code(&c_clone.read().language);
                let result_str = if can_enable {
                    match current_lang {
                        Language::Ru => "Включён",
                        Language::Zh => "已启用",
                        Language::Uk => "Увімкнено",
                        Language::De => "Aktiv",
                        Language::Fr => "Activé",
                        Language::Es => "Activo",
                        Language::Pt => "Ativo",
                        Language::Ja => "有効",
                        Language::Ko => "활성",
                        Language::It => "Attivo",
                        Language::Pl => "Włączono",
                        Language::Tr => "Etkin",
                        Language::Vi => "Đã bật",
                        Language::En => "Enabled",
                    }
                } else if no_quota {
                    match current_lang {
                        Language::Ru => "Нет квоты",
                        Language::Zh => "无配额",
                        Language::Uk => "Немає квоти",
                        Language::De => "Kein Kontingent",
                        Language::Fr => "Sans quota",
                        Language::Es => "Sin cuota",
                        Language::Pt => "Sem cota",
                        Language::Ja => "クォータなし",
                        Language::Ko => "할당량 없음",
                        Language::It => "Nessuna quota",
                        Language::Pl => "Brak limitu",
                        Language::Tr => "Kota yok",
                        Language::Vi => "Hết hạn mức",
                        Language::En => "No Quota",
                    }
                } else {
                    match current_lang {
                        Language::Ru => "Ошибка",
                        Language::Zh => "失败",
                        Language::Uk => "Помилка",
                        Language::De => "Fehler",
                        Language::Fr => "Erreur",
                        Language::Es => "Error",
                        Language::Pt => "Erro",
                        Language::Ja => "失敗",
                        Language::Ko => "실패",
                        Language::It => "Errore",
                        Language::Pl => "Błąd",
                        Language::Tr => "Hata",
                        Language::Vi => "Lỗi",
                        Language::En => "Failed",
                    }
                };
                states_clone
                    .write()
                    .insert(id_str.clone(), (false, result_str.to_string()));
                v_clone.fetch_add(1, Ordering::SeqCst);

                tokio::time::sleep(tokio::time::Duration::from_millis(2500)).await;
                states_clone.write().remove(&id_str);
                v_clone.fetch_add(1, Ordering::SeqCst);
            });
        }
    });

    // Refresh quota callback with interactive feedback + real health check
    let c_ref = Arc::clone(&config_arc);
    let v_ref = Arc::clone(&cfg_version);
    let states_ref = Arc::clone(&account_update_states);
    let state_ref = Arc::clone(&shared_app_state);
    main_window.on_refresh_account_quota(move |id_slint| {
        let id_str = id_slint.to_string();
        let c_clone = Arc::clone(&c_ref);
        let v_clone = Arc::clone(&v_ref);
        let states_clone = Arc::clone(&states_ref);
        let state_clone = Arc::clone(&state_ref);

        let lang = Language::from_str_code(&c_ref.read().language);
        let updating_lbl = match lang {
            Language::Ru => "Обновление...",
            Language::Zh => "正在刷新...",
            Language::Uk => "Оновлення...",
            Language::De => "Aktualisiere...",
            Language::Fr => "Mise à jour...",
            Language::Es => "Actualizando...",
            Language::Pt => "Atualizando...",
            Language::Ja => "更新中...",
            Language::Ko => "새로고침 중...",
            Language::It => "Aggiornamento...",
            Language::Pl => "Odświeżanie...",
            Language::Tr => "Güncelleniyor...",
            Language::Vi => "Đang làm mới...",
            Language::En => "Updating...",
        };
        states_ref.write().insert(id_str.clone(), (true, updating_lbl.to_string()));
        v_ref.fetch_add(1, Ordering::SeqCst);

        tokio::spawn(async move {
            // Manual quota refresh is intentionally quota-only: the previous
            // sync+health join could keep the spinner for the full health-check
            // timeout (up to 12s) even after the quota had already been updated.
            // Health testing remains available via the separate "Test Account" action.
            let success = sync_account_quota_and_models(&state_clone, &id_str, true, true).await;
            if success {
                state_clone.balancer.reset_health(&id_str);
            }

            let current_lang = Language::from_str_code(&c_clone.read().language);
            let result_str = if success {
                match current_lang {
                    Language::Ru => "Обновлено",
                    Language::Zh => "已刷新",
                    Language::Uk => "Оновлено",
                    Language::De => "Aktualisiert",
                    Language::Fr => "À jour",
                    Language::Es => "Actualizada",
                    Language::Pt => "Atualizada",
                    Language::Ja => "更新完了",
                    Language::Ko => "업데이트됨",
                    Language::It => "Aggiornato",
                    Language::Pl => "Zaktualizowano",
                    Language::Tr => "Güncellendi",
                    Language::Vi => "Đã cập nhật",
                    Language::En => "Updated",
                }
            } else {
                match current_lang {
                    Language::Ru => "Ошибка",
                    Language::Zh => "失败",
                    Language::Uk => "Помилка",
                    Language::De => "Fehler",
                    Language::Fr => "Erreur",
                    Language::Es => "Error",
                    Language::Pt => "Erro",
                    Language::Ja => "失敗",
                    Language::Ko => "실패",
                    Language::It => "Errore",
                    Language::Pl => "Błąd",
                    Language::Tr => "Hata",
                    Language::Vi => "Lỗi",
                    Language::En => "Failed",
                }
            };

            states_clone.write().insert(id_str.clone(), (false, result_str.to_string()));
            v_clone.fetch_add(1, Ordering::SeqCst);

            tokio::time::sleep(tokio::time::Duration::from_millis(2500)).await;
            states_clone.write().remove(&id_str);
            v_clone.fetch_add(1, Ordering::SeqCst);
        });
    });

    // Open account details dialog callback
    let c_info = Arc::clone(&config_arc);
    let h_info = window_handle.clone();
    let b_info = Arc::clone(&balancer_arc);
    main_window.on_open_account_info(move |id_slint| {
        let id_str = id_slint.to_string();
        if let Some(h) = h_info.upgrade() {
            let cfg = c_info.read();
            if let Some(acc) = cfg.accounts.iter().find(|a| a.id == id_str) {
                h.set_info_account_id(acc.id.clone().into());
                let (dev_id, mach_id) = if let Some(ref dp) = acc.device_profile {
                    (dp.dev_device_id.clone(), dp.machine_id.clone())
                } else {
                    (String::new(), String::new())
                };
                h.set_info_account_device_id(dev_id.into());
                h.set_info_account_machine_id(mach_id.into());
                h.set_info_account_proxy_url(acc.proxy_url.clone().unwrap_or_default().into());
                h.set_info_account_name(acc.name.clone().into());
                h.set_info_account_status(acc.status.clone().into());
                h.set_info_account_claude_5h_pct(acc.claude_percent);
                h.set_info_account_claude_5h_reset(acc.claude_reset.clone().into());
                h.set_info_account_claude_week_pct(acc.claude_weekly_percent);
                h.set_info_account_claude_week_reset(acc.claude_weekly_reset.clone().into());
                h.set_info_account_gemini_5h_pct(acc.gemini_percent);
                h.set_info_account_gemini_5h_reset(acc.gemini_reset.clone().into());
                h.set_info_account_gemini_week_pct(acc.gemini_weekly_percent);
                h.set_info_account_gemini_week_reset(acc.gemini_weekly_reset.clone().into());
                let lang = Language::from_str_code(&cfg.language);
                let t = get_translations(lang);
                let visible_models: Vec<&amr::config::AccountModelStatus> = acc
                    .available_models
                    .iter()
                    .filter(|m| !m.is_internal && !m.id.starts_with("chat_") && !m.id.starts_with("tab_"))
                    .collect();
                let account_servable = acc.is_active && acc.status != "ERROR";
                let active_models_count = if account_servable {
                    visible_models
                        .iter()
                        .filter(|m| !m.disabled && m.remaining_fraction > 0.0)
                        .count()
                } else {
                    0
                };
                let total_models_count = visible_models.len();
                h.set_info_account_models(
                    format!("{} {}", active_models_count, t.lbl_upstream_models_suffix).into(),
                );
                h.set_info_account_models_summary(
                    format!("{} / {} models active & healthy", active_models_count, total_models_count).into(),
                );
                h.set_info_account_added_at(
                    format_elapsed_time(acc.added_at.unwrap_or(0), lang).into(),
                );
                let err_str = acc.error_message.clone().unwrap_or_default();
                h.set_info_account_error(err_str.clone().into());
                h.set_account_test_is_running(false);
                h.set_account_test_status("".into());
                if err_str.is_empty() {
                    h.set_info_account_error_summary("".into());
                    h.set_info_account_error_action("relogin".into());
                    h.set_info_account_error_url("".into());
                } else {
                    let cls = amr::proxy::server::classify_account_error(&err_str, &cfg.language);
                    h.set_info_account_error_summary(cls.localized_summary.into());
                    h.set_info_account_error_action(cls.kind.into());
                    h.set_info_account_error_url(cls.action_url.into());
                }

                // Health & Quarantine diagnosis (PROBING/Backoff only applies to active accounts)
                if !acc.is_active || acc.status == "ERROR" || acc.status == "DISABLED" {
                    let is_err = acc.status == "ERROR";
                    h.set_info_account_health_stage(
                        if is_err {
                            t.lbl_status_error.clone().into()
                        } else {
                            t.lbl_status_disabled.clone().into()
                        },
                    );
                    h.set_info_account_health_level(if is_err { 4 } else { 1 });
                    h.set_info_account_is_cooling(false);
                    h.set_info_account_health_remaining(
                        if is_err {
                            t.lbl_status_error.clone().into()
                        } else {
                            t.lbl_status_disabled.clone().into()
                        },
                    );
                    h.set_info_account_health_reason(
                        if !err_str.is_empty() {
                            err_str.clone().into()
                        } else {
                            t.lbl_modal_quarantine_no_error.clone().into()
                        },
                    );
                } else {
                    let health = b_info.get_detailed_health(&acc.id);
                    let (stage_text, is_cooling) = match health.stage {
                        amr::proxy::balancer::HealthStage::Healthy => {
                            (t.lbl_stage_healthy.clone(), false)
                        }
                        amr::proxy::balancer::HealthStage::SoftPause => {
                            (t.lbl_stage_soft_pause.clone(), true)
                        }
                        amr::proxy::balancer::HealthStage::Backoff => {
                            (t.lbl_stage_backoff.clone(), true)
                        }
                        amr::proxy::balancer::HealthStage::Cooldown => {
                            (t.lbl_stage_cooldown.clone(), true)
                        }
                        amr::proxy::balancer::HealthStage::Quarantine => {
                            (t.lbl_stage_quarantine.clone(), true)
                        }
                        amr::proxy::balancer::HealthStage::Probing => {
                            (t.lbl_stage_probing.clone(), false)
                        }
                    };
                    h.set_info_account_health_stage(stage_text.into());
                    h.set_info_account_health_level(health.stage_level as i32);
                    h.set_info_account_is_cooling(is_cooling);
                    if let Some(rem) = health.remaining_secs {
                        h.set_info_account_health_remaining(format!("{}s", rem).into());
                    } else {
                        h.set_info_account_health_remaining(
                            t.lbl_modal_quarantine_active.clone().into(),
                        );
                    }
                    if let Some(ref reason) = health.last_failure_reason {
                        h.set_info_account_health_reason(reason.clone().into());
                    } else {
                        h.set_info_account_health_reason(
                            t.lbl_modal_quarantine_no_error.clone().into(),
                        );
                    }
                }

                h.set_proxy_test_status("".into());
                h.set_proxy_test_is_running(false);

                h.set_show_account_info(true);
            }
        }
    });

    // Reset account quarantine callback
    let b_reset = Arc::clone(&balancer_arc);
    let h_reset = window_handle.clone();
    let c_reset = Arc::clone(&config_arc);
    main_window.on_reset_account_quarantine(move |id_slint| {
        let id_str = id_slint.to_string();
        b_reset.reset_health(&id_str);
        if let Some(h) = h_reset.upgrade() {
            let cfg = c_reset.read();
            let lang = Language::from_str_code(&cfg.language);
            let t = get_translations(lang);
            h.set_info_account_health_stage(t.lbl_stage_healthy.into());
            h.set_info_account_health_level(0);
            h.set_info_account_is_cooling(false);
            h.set_info_account_health_remaining(t.lbl_modal_quarantine_active.into());
            h.set_info_account_health_reason(t.lbl_modal_quarantine_no_error.into());
        }
    });

    // Save individual account proxy
    let c_save_proxy = Arc::clone(&config_arc);
    let v_save_proxy = Arc::clone(&cfg_version);
    main_window.on_save_account_proxy(move |id_slint, proxy_slint| {
        let id_str = id_slint.to_string();
        let p_str = proxy_slint.to_string().trim().to_string();
        let p_opt = if p_str.is_empty() { None } else { Some(p_str) };
        {
            let mut cfg = c_save_proxy.write();
            if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == id_str) {
                acc.proxy_url = p_opt;
            }
            let _ = cfg.save();
        }
        v_save_proxy.fetch_add(1, Ordering::SeqCst);
    });

    main_window.on_open_external_url(move |url_slint| {
        let url = url_slint.to_string();
        if url.starts_with("https://") || url.starts_with("http://") {
            open_in_system(&url);
        }
    });

    let s_test_acc = Arc::clone(&shared_app_state);
    let c_test_acc = Arc::clone(&config_arc);
    let h_test_acc = window_handle.clone();
    main_window.on_test_account_connection(move |acc_id_slint| {
        let acc_id = acc_id_slint.to_string();
        if let Some(h) = h_test_acc.upgrade() {
            h.set_account_test_is_running(true);
            h.set_account_test_status("".into());
        }
        let state_bg = Arc::clone(&s_test_acc);
        let cfg_bg = Arc::clone(&c_test_acc);
        let h_ui = h_test_acc.clone();
        tokio::spawn(async move {
            let (ok, _lat, status_msg, err_opt) =
                amr::proxy::server::run_account_health_check(&state_bg, &acc_id).await;
            let lang = cfg_bg.read().language.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_ui.upgrade() {
                    h.set_account_test_is_running(false);
                    h.set_account_test_status(status_msg.into());
                    if ok {
                        h.set_info_account_status("ACTIVE".into());
                        h.set_info_account_error("".into());
                        h.set_info_account_error_summary("".into());
                        h.set_info_account_error_action("relogin".into());
                        h.set_info_account_error_url("".into());
                    } else if let Some(err_str) = err_opt {
                        h.set_info_account_status("ERROR".into());
                        h.set_info_account_error(err_str.clone().into());
                        let cls = amr::proxy::server::classify_account_error(&err_str, &lang);
                        h.set_info_account_error_summary(cls.localized_summary.into());
                        h.set_info_account_error_action(cls.kind.into());
                        h.set_info_account_error_url(cls.action_url.into());
                    }
                }
            });
        });
    });

    // Test account proxy connection callback
    let h_test_proxy = window_handle.clone();
    main_window.on_test_account_proxy(move |proxy_url_slint| {
        let proxy_url = proxy_url_slint.to_string();
        if let Some(h) = h_test_proxy.upgrade() {
            h.set_proxy_test_is_running(true);
            h.set_proxy_test_status("Testing connection...".into());
        }
        let h_inner = h_test_proxy.clone();
        tokio::spawn(async move {
            let res = amr::proxy::server::test_proxy_connection(&proxy_url).await;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_inner.upgrade() {
                    h.set_proxy_test_is_running(false);
                    match res {
                        Ok(ms) => h.set_proxy_test_status(format!("Online ({} ms)", ms).into()),
                        Err(e) => h.set_proxy_test_status(format!("Failed: {}", e).into()),
                    }
                }
            });
        });
    });

    // Regenerate account device fingerprint (isolation on par with Antigravity-Manager)
    let c_regen_fp = Arc::clone(&config_arc);
    let v_regen_fp = Arc::clone(&cfg_version);
    let h_regen_fp = window_handle.clone();
    main_window.on_regenerate_account_device_fingerprint(move |id_slint| {
        let id_str = id_slint.to_string();
        let new_dp = amr::config::DeviceProfile::generate();
        {
            let mut cfg = c_regen_fp.write();
            if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == id_str) {
                acc.device_profile = Some(new_dp.clone());
            }
            let _ = cfg.save();
        }
        if let Some(h) = h_regen_fp.upgrade() {
            h.set_info_account_device_id(new_dp.dev_device_id.into());
            h.set_info_account_machine_id(new_dp.machine_id.into());
        }
        v_regen_fp.fetch_add(1, Ordering::SeqCst);
    });

    let c_del = Arc::clone(&config_arc);
    let b_del = Arc::clone(&balancer_arc);
    let v_del = Arc::clone(&cfg_version);
    main_window.on_delete_account(move |id_slint| {
        let id_str = id_slint.to_string();
        b_del.clear_session_bindings(&id_str);
        {
            let mut cfg = c_del.write();
            cfg.accounts.retain(|a| a.id != id_str);
            if cfg.active_account_id.as_deref() == Some(id_str.as_str()) {
                cfg.active_account_id = cfg.accounts.first().map(|a| a.id.clone());
            }
            cfg.rebuild_models_from_accounts();
        }
        AppConfig::save_in_background(&c_del);
        v_del.fetch_add(1, Ordering::SeqCst);
    });
}
