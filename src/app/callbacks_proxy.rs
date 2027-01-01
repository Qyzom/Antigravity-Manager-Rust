use amr::config::AppConfig;
use amr::i18n::{get_translations, Language};
use amr::proxy::server::AppState;
use amr::proxy::stats::ProxyStats;
use parking_lot::RwLock;
use slint::VecModel;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

use crate::app::ui_helpers::*;
use crate::{MainWindow, ModelItemData};

#[allow(clippy::too_many_arguments)]
pub fn register_proxy_callbacks(
    main_window: &MainWindow,
    window_handle: slint::Weak<MainWindow>,
    config_arc: Arc<RwLock<AppConfig>>,
    stats_arc: Arc<ProxyStats>,
    cfg_version: Arc<AtomicU64>,
    shared_app_state: Arc<AppState>,
    proxy_running: Arc<AtomicBool>,
    proxy_enable_tx: watch::Sender<bool>,
    proxy_reload_tx: watch::Sender<u64>,
    models_model: Rc<VecModel<ModelItemData>>,
) {
    // Toggle model callback
    let c_mod = Arc::clone(&config_arc);
    let v_mod = Arc::clone(&cfg_version);
    let h_mod = window_handle.clone();
    main_window.on_toggle_model(move |id_slint| {
        let id_str = id_slint.to_string();
        let snapshot = {
            let mut cfg = c_mod.write();
            let mut new_enabled = None;
            if let Some(item) = cfg.models.iter_mut().find(|m| m.id == id_str) {
                item.is_enabled = !item.is_enabled;
                new_enabled = Some(item.is_enabled);
            }
            if let Some(enabled) = new_enabled {
                for acc in &mut cfg.accounts {
                    for am in &mut acc.available_models {
                        if am.id == id_str
                            || amr::config::AppConfig::canonical_catalog_id(&am.id) == id_str
                        {
                            am.disabled = !enabled;
                        }
                    }
                }
                cfg.rebuild_models_from_accounts();
            }
            cfg.clone()
        };
        AppConfig::save_in_background(&c_mod);
        if let Some(h) = h_mod.upgrade() {
            refresh_connectors_ui(&h, &snapshot);
        }
        let h_bg = h_mod.clone();
        let c_bg = Arc::clone(&c_mod);
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&snapshot);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_bg.upgrade() {
                    let cfg = c_bg.read();
                    refresh_connectors_ui(&h, &cfg);
                }
            });
        });
        v_mod.fetch_add(1, Ordering::SeqCst);
    });

    // Toggle reasoning clones grouping callback
    let c_grp = Arc::clone(&config_arc);
    let v_grp = Arc::clone(&cfg_version);
    let h_grp = window_handle.clone();
    let m_grp = models_model.clone();
    main_window.on_toggle_reasoning_clones_grouping(move || {
        let (next_val, cfg_snapshot) = {
            let mut cfg = c_grp.write();
            cfg.group_reasoning_clones = !cfg.group_reasoning_clones;
            cfg.rebuild_models_from_accounts();
            let _ = cfg.save();
            (cfg.group_reasoning_clones, cfg.clone())
        };
        if let Some(h) = h_grp.upgrade() {
            h.set_group_reasoning_clones(next_val);
            m_grp.set_vec(get_display_models(&cfg_snapshot));
            refresh_connectors_ui(&h, &cfg_snapshot);
        }
        v_grp.fetch_add(1, Ordering::SeqCst);
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&cfg_snapshot);
        });
    });

    // Toggle proxy server state
    let p_running = Arc::clone(&proxy_running);
    let p_enable_tx = proxy_enable_tx.clone();
    let h_weak = window_handle.clone();
    main_window.on_toggle_proxy(move || {
        let current = p_running.load(Ordering::SeqCst);
        let next = !current;
        let _ = p_enable_tx.send(next);
        p_running.store(next, Ordering::SeqCst);
        if let Some(h) = h_weak.upgrade() {
            h.set_proxy_running(next);
        }
    });

    // Logging controls
    let s_clear = Arc::clone(&stats_arc);
    main_window.on_clear_logs(move || {
        s_clear.clear_logs();
    });

    let s_max_logs = Arc::clone(&stats_arc);
    let c_max_logs = Arc::clone(&config_arc);
    let h_max_logs = window_handle.clone();
    main_window.on_set_max_logs(move |count| {
        let cnt = (count as usize).max(10);
        s_max_logs.max_log_capacity.store(cnt, Ordering::Relaxed);
        {
            let mut logs = s_max_logs.recent_logs.write();
            while logs.len() > cnt {
                logs.pop_back();
            }
        }
        s_max_logs.logs_version.fetch_add(1, Ordering::Relaxed);
        {
            let mut cfg = c_max_logs.write();
            cfg.max_log_entries = cnt;
        }
        AppConfig::save_in_background(&c_max_logs);
        if let Some(h) = h_max_logs.upgrade() {
            h.set_max_log_capacity(cnt as i32);
        }
    });


    let c_mkey = Arc::clone(&config_arc);
    let h_mkey = window_handle.clone();
    main_window.on_copy_master_key(move || {
        let (key, lang) = {
            let cfg = c_mkey.read();
            (cfg.master_api_key.clone(), cfg.language.clone())
        };
        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(key));
        if let Some(h) = h_mkey.upgrade() {
            let t = amr::i18n::get_translations(amr::i18n::Language::from_str_code(&lang));
            h.set_master_key_status_text(t.lbl_copied.into());
        }
        let h_timer = h_mkey.clone();
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(2000)).await;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_timer.upgrade() {
                    h.set_master_key_status_text("".into());
                }
            });
        });
    });

    // Initial connectors migration, auto-sync, and UI population
    {
        let (migrated, snapshot) = {
            let mut cfg = config_arc.write();
            let mig = amr::connectors::migrate_legacy_connector_ids(&mut cfg);
            (mig, cfg.clone())
        };
        if migrated {
            AppConfig::save_in_background(&config_arc);
        }
        refresh_connectors_ui(main_window, &snapshot);
        let h_init = window_handle.clone();
        let c_init = Arc::clone(&config_arc);
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&snapshot);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_init.upgrade() {
                    let cfg = c_init.read();
                    refresh_connectors_ui(&h, &cfg);
                }
            });
        });
    }

    let c_conn_toggle = Arc::clone(&config_arc);
    let h_conn_toggle = window_handle.clone();
    main_window.on_toggle_connector(move |id_slint, enable| {
        let id = id_slint.to_string();
        let snapshot = {
            let mut cfg = c_conn_toggle.write();
            if enable {
                if !cfg.enabled_connectors.contains(&id) {
                    cfg.enabled_connectors.push(id.clone());
                }
            } else {
                cfg.enabled_connectors.retain(|x| x != &id);
            }
            cfg.clone()
        };
        AppConfig::save_in_background(&c_conn_toggle);
        let h_bg = h_conn_toggle.clone();
        let c_bg = Arc::clone(&c_conn_toggle);
        tokio::task::spawn_blocking(move || {
            let _ = amr::connectors::sync_connector(&id, &snapshot, enable);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_bg.upgrade() {
                    let cfg = c_bg.read();
                    refresh_connectors_ui(&h, &cfg);
                }
            });
        });
    });

    let c_conn_sync = Arc::clone(&config_arc);
    let h_conn_sync = window_handle.clone();
    main_window.on_sync_connector_now(move |id_slint| {
        let id = id_slint.to_string();
        if let Some(h) = h_conn_sync.upgrade() {
            if h.get_conn_syncing_id().as_str() == id {
                return;
            }
            h.set_conn_sync_flash_id("".into());
            h.set_conn_syncing_id(id.clone().into());
        }
        let c_task = Arc::clone(&c_conn_sync);
        let h_task = h_conn_sync.clone();
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(420)).await;
            let cfg_snapshot = c_task.read().clone();
            let id_sync = id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = amr::connectors::sync_connector(&id_sync, &cfg_snapshot, true);
            })
            .await;

            let id_done = id.clone();
            let c_ui = Arc::clone(&c_task);
            let h_done = h_task.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_done.upgrade() {
                    if h.get_conn_syncing_id().as_str() == id_done {
                        h.set_conn_syncing_id("".into());
                    }
                    let cfg = c_ui.read();
                    refresh_connectors_ui(&h, &cfg);
                    h.set_conn_sync_flash_id(id_done.into());
                }
            });

            tokio::time::sleep(tokio::time::Duration::from_millis(1400)).await;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_task.upgrade() {
                    if h.get_conn_sync_flash_id().as_str() == id {
                        h.set_conn_sync_flash_id("".into());
                    }
                }
            });
        });
    });

    let c_regen = Arc::clone(&config_arc);
    let h_regen = window_handle.clone();
    main_window.on_regenerate_master_key(move || {
        let new_key = format!(
            "sk-amr-{}",
            uuid::Uuid::new_v4().simple()
        );
        let (lang, snapshot) = {
            let mut cfg = c_regen.write();
            cfg.master_api_key = new_key.clone();
            (cfg.language.clone(), cfg.clone())
        };
        AppConfig::save_in_background(&c_regen);
        if let Some(h) = h_regen.upgrade() {
            let t = amr::i18n::get_translations(amr::i18n::Language::from_str_code(&lang));
            h.set_master_api_key(new_key.into());
            h.set_master_key_status_text(t.lbl_updated.into());
            refresh_connectors_ui(&h, &snapshot);
        }
        let h_sync = h_regen.clone();
        let c_sync = Arc::clone(&c_regen);
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&snapshot);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_sync.upgrade() {
                    let cfg = c_sync.read();
                    refresh_connectors_ui(&h, &cfg);
                }
            });
        });
        let h_timer = h_regen.clone();
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_millis(2000)).await;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_timer.upgrade() {
                    h.set_master_key_status_text("".into());
                }
            });
        });
    });

    // GitHub Update Check Callback
    let h_gh = window_handle.clone();
    let c_gh_lang = Arc::clone(&config_arc);
    let latest_update_tag: Arc<parking_lot::RwLock<Option<String>>> =
        Arc::new(parking_lot::RwLock::new(None));
    let latest_tag_for_click = Arc::clone(&latest_update_tag);
    let latest_tag_for_startup = Arc::clone(&latest_update_tag);
    let h_gh_startup = window_handle.clone();
    let c_gh_startup = Arc::clone(&config_arc);

    main_window.on_check_github_updates(move || {
        if latest_tag_for_click.read().is_some() {
            open_in_system("https://github.com/Qyzom/Antigravity-Manager-Rust/releases/latest");
            return;
        }

        let (lang_code, notify_upd) = {
            let c = c_gh_lang.read();
            (c.language.clone(), c.notify_on_updates)
        };
        let t_init = amr::i18n::get_translations(amr::i18n::Language::from_str_code(&lang_code));
        if let Some(h) = h_gh.upgrade() {
            h.set_github_checking_update(true);
            h.set_github_update_status(t_init.lbl_checking_updates.into());
        }
        let h_res = h_gh.clone();
        let h_gh_reset = h_gh.clone();
        let lang_for_async = lang_code.clone();
        let latest_tag_async = Arc::clone(&latest_tag_for_click);
        tokio::spawn(async move {
            let client = wreq::Client::builder()
                .emulation(wreq_util::Emulation::Chrome136)
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .unwrap_or_default();
            let res = client
                .get("https://api.github.com/repos/Qyzom/Antigravity-Manager-Rust/releases/latest")
                .header("User-Agent", "AMR-Client")
                .send()
                .await;

            let t =
                amr::i18n::get_translations(amr::i18n::Language::from_str_code(&lang_for_async));
            let current_ver = concat!("v", env!("CARGO_PKG_VERSION"));
            let mut has_update = false;
            let status_str = match res {
                Ok(resp) if resp.status().is_success() => {
                    if let Ok(json) = resp.json::<serde_json::Value>().await {
                        if let Some(tag) = json.get("tag_name").and_then(|v| v.as_str()) {
                            if is_newer_version(tag, env!("CARGO_PKG_VERSION")) {
                                has_update = true;
                                *latest_tag_async.write() = Some(tag.to_string());
                                if notify_upd {
                                    amr::send_system_notification(
                                        "AMR Update Available",
                                        &format!("New version {} is available on GitHub.", tag),
                                    );
                                }
                                format!("{} {}", t.btn_download_update, tag)
                            } else {
                                format!("{} ({})", current_ver, t.lbl_latest_version)
                            }
                        } else {
                            format!("{} ({})", current_ver, t.lbl_latest_version)
                        }
                    } else {
                        format!("{} ({})", current_ver, t.lbl_latest_version)
                    }
                }
                _ => format!("{} ({})", current_ver, t.lbl_latest_version),
            };

            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_res.upgrade() {
                    h.set_github_checking_update(false);
                    h.set_github_update_status(status_str.into());
                }
            });

            // Automatically revert button text only if no update was found
            if !has_update {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(h) = h_gh_reset.upgrade() {
                        let t_rev = amr::i18n::get_translations(amr::i18n::Language::from_str_code(
                            &lang_for_async,
                        ));
                        h.set_github_update_status(t_rev.btn_check_updates.into());
                    }
                });
            }
        });
    });

    // Check for updates on startup if enabled
    if config_arc.read().check_updates_startup {
        let h_startup = h_gh_startup.clone();
        let c_startup = c_gh_startup.clone();
        let latest_tag_startup = Arc::clone(&latest_tag_for_startup);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let client = wreq::Client::builder()
                .emulation(wreq_util::Emulation::Chrome136)
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap_or_default();
            if let Ok(resp) = client
                .get("https://api.github.com/repos/Qyzom/Antigravity-Manager-Rust/releases/latest")
                .header("User-Agent", "AMR-Client")
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(json) = resp.json::<serde_json::Value>().await {
                        if let Some(tag) = json.get("tag_name").and_then(|v| v.as_str()) {
                            if is_newer_version(tag, env!("CARGO_PKG_VERSION")) {
                                *latest_tag_startup.write() = Some(tag.to_string());
                                let (lang_code, notify_upd) = {
                                    let c = c_startup.read();
                                    (c.language.clone(), c.notify_on_updates)
                                };
                                if notify_upd {
                                    amr::send_system_notification(
                                        "AMR Update Available",
                                        &format!("New version {} is available on GitHub.", tag),
                                    );
                                }
                                let t = amr::i18n::get_translations(
                                    amr::i18n::Language::from_str_code(&lang_code),
                                );
                                let status_str = format!("{} {}", t.btn_download_update, tag);
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(h) = h_startup.upgrade() {
                                        h.set_github_update_status(status_str.into());
                                    }
                                });
                            }
                        }
                    }
                }
            }
        });
    }

    let h_diag_dlg = window_handle.clone();
    let c_diag_dlg = Arc::clone(&config_arc);
    main_window.on_open_diagnostic_dialog(move |model_id_slint| {
        let model_id = model_id_slint.to_string();
        if let Some(h) = h_diag_dlg.upgrade() {
            let cfg = c_diag_dlg.read();
            let lang = Language::from_str_code(&cfg.language);
            let t = get_translations(lang);

            let (model_name, thinking) = if let Some(m) = cfg.models.iter().find(|m| m.id == model_id) {
                (m.display_name.clone(), m.supports_thinking)
            } else {
                (model_id.clone(), false)
            };

            // Accounts breakdown
            let mut breakdown_lines = Vec::new();
            for acc in &cfg.accounts {
                let acc_label = if !acc.name.is_empty() { &acc.name } else { &acc.id };
                if !acc.is_active {
                    breakdown_lines.push(format!("{}: {}", acc_label, t.lbl_status_disabled));
                    continue;
                }
                if let Some(m) = acc.available_models.iter().find(|m| m.id == model_id || m.id.starts_with(&model_id) || model_id.starts_with(&m.id)) {
                    if m.disabled {
                        breakdown_lines.push(format!("{}: {}", acc_label, t.lbl_model_disabled));
                    } else {
                        let pct = (m.remaining_fraction * 100.0).round() as i32;
                        breakdown_lines.push(format!("{}: {}% quota", acc_label, pct));
                    }
                } else {
                    breakdown_lines.push(format!("{}: Not in catalog", acc_label));
                }
            }
            let breakdown_text = if breakdown_lines.is_empty() {
                "No accounts configured".to_string()
            } else {
                breakdown_lines.join("\n")
            };

            let notice = cfg.models.iter().find(|m| m.id == model_id).map(|m| m.notice.clone()).unwrap_or_default();
            h.set_diag_model_id(model_id.into());
            h.set_diag_model_name(model_name.into());
            h.set_diag_model_notice(notice.into());
            h.set_diag_model_thinking(thinking);
            h.set_diag_accounts_breakdown(breakdown_text.into());
            h.set_diag_status_text("".into());
            h.set_diag_latency_text("—".into());
            h.set_diag_last_error("".into());
            h.set_diag_is_running(false);

            h.set_show_diagnostic_dialog(true);
        }
    });

    let c_conc = Arc::clone(&config_arc);
    let h_conc = window_handle.clone();
    main_window.on_set_max_concurrent_per_account(move |val| {
        let clamped = val.max(0) as u32;
        {
            let mut cfg = c_conc.write();
            cfg.max_concurrent_per_account = clamped;
        }
        AppConfig::save_in_background(&c_conc);
        if let Some(h) = h_conc.upgrade() {
            h.set_max_concurrent_per_account(clamped as i32);
            h.set_stealth_max_concurrent_per_account(clamped as i32);
        }
    });

    let c_req_type = Arc::clone(&config_arc);
    let h_req_type = window_handle.clone();
    main_window.on_set_request_type_mode(move |mode| {
        let mode_str = mode.to_string();
        let normalized = match mode_str.as_str() {
            "standard" => "standard",
            "none" => "none",
            _ => "agent",
        }
        .to_string();
        {
            let mut cfg = c_req_type.write();
            cfg.request_type_mode = normalized.clone();
        }
        amr::proxy::antigravity::set_request_type_mode(&normalized);
        AppConfig::save_in_background(&c_req_type);
        if let Some(h) = h_req_type.upgrade() {
            h.set_request_type_mode(normalized.clone().into());
            h.set_stealth_request_type_mode(normalized.into());
        }
    });

    // Run Model Diagnostic Check callback
    let h_run_diag = window_handle.clone();
    let state_diag = Arc::clone(&shared_app_state);
    main_window.on_run_model_diagnostic(move |model_id_slint| {
        let model_id = model_id_slint.to_string();
        if let Some(h) = h_run_diag.upgrade() {
            h.set_diag_is_running(true);
            h.set_diag_status_text("Running diagnostic check...".into());
            h.set_diag_latency_text("—".into());
            h.set_diag_last_error("".into());
        }
        let h_inner = h_run_diag.clone();
        let st = Arc::clone(&state_diag);
        tokio::spawn(async move {
            let (status, latency_ms, msg) = amr::proxy::server::run_diagnostic_check(&st, &model_id).await;
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_inner.upgrade() {
                    h.set_diag_is_running(false);
                    h.set_diag_latency_text(format!("{} ms", latency_ms).into());
                    if status == 200 {
                        h.set_diag_status_text("Success (200 OK)".into());
                        h.set_diag_last_error("".into());
                    } else {
                        h.set_diag_status_text(format!("Failed (HTTP {})", status).into());
                        h.set_diag_last_error(msg.into());
                    }
                }
            });
        });
    });

    // Open MCP Configuration Dialog callback
    let h_mcp_cfg_dlg = window_handle.clone();
    main_window.on_open_mcp_config_dialog(move || {
        if let Some(h) = h_mcp_cfg_dlg.upgrade() {
            h.set_show_mcp_config_dialog(true);
        }
    });

    // Run MCP Tools Diagnostic Check callback
    let h_mcp_diag = window_handle.clone();
    let state_mcp = Arc::clone(&shared_app_state);
    main_window.on_run_mcp_diagnostic(move || {
        if let Some(h) = h_mcp_diag.upgrade() {
            h.set_mcp_is_testing(true);
            h.set_mcp_test_status("Testing...".into());
            h.set_mcp_test_result_text("".into());
        }
        let h_inner = h_mcp_diag.clone();
        let st = Arc::clone(&state_mcp);
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let fetch_res = amr::proxy::mcp::execute_mcp_tool_direct(&st, "fetch_web_page", "https://example.com").await;
            let search_res = amr::proxy::mcp::execute_mcp_tool_direct(&st, "google_web_search", "Rust").await;
            let elapsed = t0.elapsed().as_millis();

            let fetch_ok = !fetch_res.is_empty()
                && !fetch_res.starts_with("Failed")
                && !fetch_res.starts_with("Error")
                && !fetch_res.starts_with("Security error")
                && !fetch_res.starts_with("Invalid")
                && !fetch_res.starts_with("Too many redirects");
            let search_ok = !search_res.is_empty()
                && !search_res.starts_with("Search failed")
                && !search_res.starts_with("Error");

            let (state_code, summary) = if search_ok && fetch_ok {
                (0, format!("Success (Search & Fetch active • {} ms)", elapsed))
            } else if search_ok {
                (1, format!("Partial: Search OK, Fetch failed ({} ms)", elapsed))
            } else if fetch_ok {
                (1, format!("Partial: Fetch OK, Search failed ({} ms)", elapsed))
            } else {
                (2, format!("Failed (Search & Fetch failed • {} ms)", elapsed))
            };

            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_inner.upgrade() {
                    h.set_mcp_is_testing(false);
                    h.set_mcp_test_status("Test MCP Tools".into());
                    h.set_mcp_test_state(state_code);
                    h.set_mcp_test_result_text(summary.into());
                }
            });
        });
    });

    // MCP Search Max Results callback
    let c_mcp_limit = Arc::clone(&config_arc);
    let h_mcp_limit = window_handle.clone();
    main_window.on_set_mcp_search_max_results(move |val| {
        let limit = (val as u32).clamp(1, 25);
        {
            let mut cfg = c_mcp_limit.write();
            cfg.mcp_search_max_results = limit;
            let _ = cfg.save();
        }
        if let Some(h) = h_mcp_limit.upgrade() {
            h.set_mcp_search_max_results(limit as i32);
        }
    });

    // Open Log Details Modal callback
    let s_log_modal = Arc::clone(&stats_arc);
    let h_log_modal = window_handle.clone();
    main_window.on_open_log_details(move |id_slint| {
        let id_str = id_slint.to_string();
        if let Some(h) = h_log_modal.upgrade() {
            h.set_modal_log_copied(false);
            let logs = s_log_modal.recent_logs.read();
            if let Some(item) = logs.iter().find(|l| l.id == id_str) {
                h.set_modal_log_time(item.time.clone().into());
                h.set_modal_log_method(item.method.clone().into());
                h.set_modal_log_path(item.path.clone().into());
                h.set_modal_log_model(item.model.clone().into());
                h.set_modal_log_effort(item.reasoning_effort.clone().into());
                h.set_modal_log_status(if item.status == 200 {
                    "200 OK".into()
                } else {
                    format!("{} Error", item.status).into()
                });
                let tok_str = if item.prompt_tokens > 0 || item.completion_tokens > 0 {
                    format!(
                        "{} (in: {}, out: {})",
                        item.tokens, item.prompt_tokens, item.completion_tokens
                    )
                } else {
                    item.tokens.to_string()
                };
                h.set_modal_log_tokens(tok_str.into());
                h.set_modal_log_latency(format!("{} ms", item.latency_ms).into());
                h.set_modal_log_account(item.account.clone().into());
                h.set_modal_log_headers(item.request_headers.clone().into());
                let truncate_ui = |s: &str| -> String {
                    const MAX_UI_BYTES: usize = 12_000;
                    if s.len() <= MAX_UI_BYTES {
                        s.to_string()
                    } else {
                        let mut end = MAX_UI_BYTES;
                        while !s.is_char_boundary(end) && end > 0 {
                            end -= 1;
                        }
                        format!(
                            "{}\n\n... [Truncated {} bytes for UI smoothness — click Copy for full payload]",
                            &s[..end],
                            s.len() - end
                        )
                    }
                };
                let req_full = if item.request_body.is_empty() {
                    "{}".to_string()
                } else {
                    item.request_body.clone()
                };
                let resp_full = if item.response_body.is_empty() {
                    if let Some(ref err) = item.error_msg {
                        err.clone()
                    } else {
                        "(empty or streaming response)".to_string()
                    }
                } else {
                    item.response_body.clone()
                };
                h.set_modal_log_req_body(truncate_ui(&req_full).into());
                h.set_modal_log_resp_body(truncate_ui(&resp_full).into());
                h.set_modal_log_req_body_full(req_full.into());
                h.set_modal_log_resp_body_full(resp_full.into());
                h.set_modal_log_error(item.error_msg.clone().unwrap_or_default().into());
                h.set_modal_inspector_tab(0);
                h.set_show_log_modal(true);
            }
        }
    });


    main_window.on_open_config_folder(move || {
        let (p, _) = AppConfig::config_folder_info();
        open_in_system(&p.to_string_lossy());
    });

    let s_reset = Arc::clone(&stats_arc);
    let h_reset = window_handle.clone();
    main_window.on_reset_stats(move || {
        s_reset.reset_stats();
        if let Some(h) = h_reset.upgrade() {
            h.set_stat_prompt_tokens("0".into());
            h.set_stat_completion_tokens("0".into());
            h.set_stat_thinking_tokens("0".into());
            h.set_total_tokens("0".into());
            h.set_total_requests("0".into());
            h.set_avg_latency("0 ms".into());
            h.set_stat_success_rate("0%".into());
            h.set_stat_success_pct(0);
            h.set_stat_success_count("0".into());
            h.set_stat_error_count("0".into());
            h.set_stat_error_pct(0);
            h.set_stat_max_latency("0 ms".into());
            h.set_stat_prompt_pct(0);
            h.set_stat_comp_pct(0);
            h.set_stat_think_pct(0);
            h.set_stat_claude_pct(0);
            h.set_stat_gemini_pct(0);
            h.set_stat_cache_hit_rate("0.0%".into());
            h.set_stat_p50_latency("0 ms".into());
            h.set_stat_p95_latency("0 ms".into());
            h.set_stat_p99_latency("0 ms".into());
            h.set_stat_mcp_total("0".into());
            h.set_stat_mcp_search("0".into());
            h.set_stat_mcp_fetch("0".into());
            h.set_stat_catalog_refreshes("0".into());
        }
    });

    main_window.on_copy_text_to_clipboard(move |text_slint| {
        let text = text_slint.to_string();
        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text));
    });

    let h_copy_model = window_handle.clone();
    main_window.on_copy_model_id(move |model_id_slint| {
        let model_id = model_id_slint.to_string();
        let _ = arboard::Clipboard::new().and_then(|mut cb| cb.set_text(model_id));
        if let Some(ui) = h_copy_model.upgrade() {
            ui.set_copied_model_id(model_id_slint);
            let ui_weak = h_copy_model.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_copied_model_id("".into());
                    }
                });
            });
        }
    });

    main_window.on_open_github_releases(move || {
        open_in_system("https://github.com/Qyzom/Antigravity-Manager-Rust/releases");
    });

    let c_pport = Arc::clone(&config_arc);
    let h_pport = window_handle.clone();
    let p_reload_port = proxy_reload_tx.clone();
    main_window.on_set_proxy_port_str(move |s| {
        if let Ok(p) = s.to_string().trim().parse::<u16>() {
            let mut cfg = c_pport.write();
            cfg.port = p;
            let _ = cfg.save();
            if let Some(h) = h_pport.upgrade() {
                h.set_proxy_port(p as i32);
            }
            p_reload_port.send_modify(|v| *v += 1);
        }
    });

    let c_phost = Arc::clone(&config_arc);
    let h_phost = window_handle.clone();
    let p_reload_host = proxy_reload_tx.clone();
    main_window.on_set_proxy_host_str(move |s| {
        let host_str = s.to_string().trim().to_string();
        if !host_str.is_empty() {
            let mut cfg = c_phost.write();
            cfg.host = host_str.clone();
            let _ = cfg.save();
            if let Some(h) = h_phost.upgrade() {
                h.set_proxy_host(host_str.into());
            }
            p_reload_host.send_modify(|v| *v += 1);
        }
    });

    let c_ptim = Arc::clone(&config_arc);
    main_window.on_set_proxy_timeout_str(move |s| {
        if let Ok(t) = s.to_string().trim().parse::<u64>() {
            {
                let mut cfg = c_ptim.write();
                cfg.request_timeout_secs = t.clamp(10, 3600);
            }
            AppConfig::save_in_background(&c_ptim);
        }
    });

    let c_phb = Arc::clone(&config_arc);
    main_window.on_set_proxy_heartbeat_str(move |s| {
        if let Ok(hb) = s.to_string().trim().parse::<u64>() {
            {
                let mut cfg = c_phb.write();
                cfg.heartbeat_interval_secs = hb.clamp(1, 300);
            }
            AppConfig::save_in_background(&c_phb);
        }
    });

    let c_qpt = Arc::clone(&config_arc);
    let v_qpt = Arc::clone(&cfg_version);
    let h_qpt = window_handle.clone();
    main_window.on_set_quota_protection_threshold(move |val| {
        let clamped = val.clamp(0, 95) as u8;
        let snapshot = {
            let mut cfg = c_qpt.write();
            cfg.quota_protection_threshold = clamped;
            if cfg.apply_quota_reserve_all() {
                cfg.rebuild_models_from_accounts();
            }
            cfg.clone()
        };
        AppConfig::save_in_background(&c_qpt);
        v_qpt.fetch_add(1, Ordering::SeqCst);
        let h_bg = h_qpt.clone();
        let c_bg = Arc::clone(&c_qpt);
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&snapshot);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_bg.upgrade() {
                    let cfg = c_bg.read();
                    refresh_connectors_ui(&h, &cfg);
                }
            });
        });
        if let Some(h) = h_qpt.upgrade() {
            h.set_quota_protection_threshold(clamped as i32);
        }
    });
}
