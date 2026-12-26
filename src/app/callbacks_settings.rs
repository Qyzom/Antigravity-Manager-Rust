use amr::autostart::set_autostart;
use amr::config::{AppConfig, RoutingStrategy};
use amr::i18n::{get_translations, Language};
use amr::tray::SystemTray;
use parking_lot::RwLock;
use slint::VecModel;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::app::i18n_bridge::apply_translations;
use crate::app::ui_helpers::*;
use crate::{MainWindow, ModelItemData};

pub fn register_settings_callbacks(
    main_window: &MainWindow,
    window_handle: slint::Weak<MainWindow>,
    config_arc: Arc<RwLock<AppConfig>>,
    cfg_version: Arc<AtomicU64>,
    tray_holder: Rc<std::cell::RefCell<Option<SystemTray>>>,
    models_model: Rc<VecModel<ModelItemData>>,
) {
    // Language switcher callback
    let c_lang = Arc::clone(&config_arc);
    let h_lang = window_handle.clone();
    let tray_lang = Rc::clone(&tray_holder);
    let v_lang = Arc::clone(&cfg_version);
    main_window.on_set_language(move |idx| {
        let lang = Language::from_index(idx);
        {
            let mut cfg = c_lang.write();
            cfg.language = lang.to_code().to_string();
        }
        AppConfig::save_in_background(&c_lang);
        let t = get_translations(lang);
        if let Some(tray) = tray_lang.borrow().as_ref() {
            tray.update_labels(&t.lbl_tray_show, &t.lbl_tray_exit, &t.lbl_tray_tooltip);
        }
        if let Some(h) = h_lang.upgrade() {
            apply_translations(&h, lang);
        }
        v_lang.fetch_add(1, Ordering::SeqCst);
    });

    // Quota hundredths display callback
    let c_qdm = Arc::clone(&config_arc);
    let h_qdm = window_handle.clone();
    let v_qdm = Arc::clone(&cfg_version);
    main_window.on_toggle_quota_show_hundredths(move || {
        let next_val = {
            let mut cfg = c_qdm.write();
            cfg.quota_show_hundredths = !cfg.quota_show_hundredths;
            let _ = cfg.save();
            cfg.quota_show_hundredths
        };
        if let Some(h) = h_qdm.upgrade() {
            h.set_quota_show_hundredths(next_val);
        }
        v_qdm.fetch_add(1, Ordering::SeqCst);
    });

    // Toggle hide brand callback
    let c_hb = Arc::clone(&config_arc);
    let h_hb = window_handle.clone();
    main_window.on_toggle_hide_brand(move || {
        let next_val = {
            let mut cfg = c_hb.write();
            cfg.hide_sidebar_brand = !cfg.hide_sidebar_brand;
            let _ = cfg.save();
            cfg.hide_sidebar_brand
        };
        if let Some(h) = h_hb.upgrade() {
            h.set_hide_sidebar_brand(next_val);
        }
    });

    // Toggle stepped number animations callback
    let c_anim = Arc::clone(&config_arc);
    let h_anim = window_handle.clone();
    let v_anim = Arc::clone(&cfg_version);
    main_window.on_toggle_animate_ui_numbers(move || {
        let next_val = {
            let mut cfg = c_anim.write();
            cfg.animate_ui_numbers = !cfg.animate_ui_numbers;
            cfg.animate_ui_numbers
        };
        AppConfig::save_in_background(&c_anim);
        if let Some(h) = h_anim.upgrade() {
            h.set_animate_ui_numbers(next_val);
        }
        v_anim.fetch_add(1, Ordering::SeqCst);
    });

    // Toggle auto quota reserve callback
    let c_res = Arc::clone(&config_arc);
    let h_res = window_handle.clone();
    let v_res = Arc::clone(&cfg_version);
    main_window.on_toggle_auto_quota_reserve(move || {
        let (next_val, cfg_snapshot) = {
            let mut cfg = c_res.write();
            cfg.auto_quota_reserve_enabled = !cfg.auto_quota_reserve_enabled;
            cfg.apply_quota_reserve_all();
            cfg.rebuild_models_from_accounts();
            (cfg.auto_quota_reserve_enabled, cfg.clone())
        };
        AppConfig::save_in_background(&c_res);
        if let Some(h) = h_res.upgrade() {
            h.set_auto_quota_reserve_enabled(next_val);
            refresh_connectors_ui(&h, &cfg_snapshot);
        }
        v_res.fetch_add(1, Ordering::SeqCst);
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&cfg_snapshot);
        });
    });

    // Set routing strategy callback
    let c_strat = Arc::clone(&config_arc);
    let h_strat = window_handle.clone();
    main_window.on_set_routing_strategy(move |index| {
        let strat = RoutingStrategy::from_index(index);
        {
            let mut cfg = c_strat.write();
            cfg.routing_strategy = strat;
            let _ = cfg.save();
        }
        if let Some(h) = h_strat.upgrade() {
            h.set_routing_strategy_index(index);
        }
    });

    // Set cache affinity mode callback
    let c_cam = Arc::clone(&config_arc);
    let h_cam = window_handle.clone();
    main_window.on_set_cache_affinity_mode(move |index| {
        let mode = amr::config::CacheAffinityMode::from_index(index);
        {
            let mut cfg = c_cam.write();
            cfg.cache_affinity_mode = mode;
            let _ = cfg.save();
        }
        if let Some(h) = h_cam.upgrade() {
            h.set_cache_affinity_mode_index(index);
        }
    });

    // Toggle 429 failover callback
    let c_fo = Arc::clone(&config_arc);
    let h_fo = window_handle.clone();
    main_window.on_toggle_failover_429(move || {
        let next_val = {
            let mut cfg = c_fo.write();
            cfg.failover_on_429 = !cfg.failover_on_429;
            let _ = cfg.save();
            cfg.failover_on_429
        };
        if let Some(h) = h_fo.upgrade() {
            h.set_failover_on_429(next_val);
        }
    });

    // Instant Auto-Save Preferences Callbacks
    let c_tray = Arc::clone(&config_arc);
    let h_tray = window_handle.clone();
    main_window.on_toggle_minimize_tray(move || {
        let next_val = {
            let mut cfg = c_tray.write();
            cfg.minimize_to_tray = !cfg.minimize_to_tray;
            let _ = cfg.save();
            cfg.minimize_to_tray
        };
        if let Some(h) = h_tray.upgrade() {
            h.set_setting_minimize_tray(next_val);
        }
    });

    let c_auto = Arc::clone(&config_arc);
    let h_auto = window_handle.clone();
    main_window.on_toggle_autostart(move || {
        let next_val = {
            let mut cfg = c_auto.write();
            cfg.autostart = !cfg.autostart;
            let _ = cfg.save();
            cfg.autostart
        };
        let _ = set_autostart(next_val);
        if let Some(h) = h_auto.upgrade() {
            h.set_setting_autostart(next_val);
        }
    });

    let c_asp = Arc::clone(&config_arc);
    let h_asp = window_handle.clone();
    main_window.on_toggle_auto_start_proxy(move || {
        let next_val = {
            let mut cfg = c_asp.write();
            cfg.auto_start_proxy = !cfg.auto_start_proxy;
            cfg.auto_start_proxy
        };
        AppConfig::save_in_background(&c_asp);
        if let Some(h) = h_asp.upgrade() {
            h.set_setting_auto_start_proxy(next_val);
        }
    });

    let c_nerr = Arc::clone(&config_arc);
    let h_nerr = window_handle.clone();
    main_window.on_toggle_notify_on_errors(move || {
        let next_val = {
            let mut cfg = c_nerr.write();
            cfg.notify_on_errors = !cfg.notify_on_errors;
            cfg.notify_on_errors
        };
        AppConfig::save_in_background(&c_nerr);
        if let Some(h) = h_nerr.upgrade() {
            h.set_setting_notify_on_errors(next_val);
        }
    });

    let c_nupd = Arc::clone(&config_arc);
    let h_nupd = window_handle.clone();
    main_window.on_toggle_notify_on_updates(move || {
        let next_val = {
            let mut cfg = c_nupd.write();
            cfg.notify_on_updates = !cfg.notify_on_updates;
            cfg.notify_on_updates
        };
        AppConfig::save_in_background(&c_nupd);
        if let Some(h) = h_nupd.upgrade() {
            h.set_setting_notify_on_updates(next_val);
        }
    });

    let c_nlq = Arc::clone(&config_arc);
    let h_nlq = window_handle.clone();
    main_window.on_toggle_notify_on_low_quota(move || {
        let next_val = {
            let mut cfg = c_nlq.write();
            cfg.notify_on_low_quota = !cfg.notify_on_low_quota;
            cfg.notify_on_low_quota
        };
        AppConfig::save_in_background(&c_nlq);
        if let Some(h) = h_nlq.upgrade() {
            h.set_setting_notify_on_low_quota(next_val);
        }
    });

    let c_nqt = Arc::clone(&config_arc);
    let h_nqt = window_handle.clone();
    main_window.on_set_notify_quota_threshold(move |val| {
        let clamped = val.clamp(1, 99) as u8;
        {
            let mut cfg = c_nqt.write();
            cfg.notify_quota_threshold = clamped;
        }
        AppConfig::save_in_background(&c_nqt);
        if let Some(h) = h_nqt.upgrade() {
            h.set_notify_quota_threshold(clamped as i32);
        }
    });

    let c_nqs = Arc::clone(&config_arc);
    let h_nqs = window_handle.clone();
    main_window.on_set_notify_quota_scope(move |scope| {
        let norm = if scope.as_str() == "overall" {
            "overall".to_string()
        } else {
            "active".to_string()
        };
        {
            let mut cfg = c_nqs.write();
            cfg.notify_quota_scope = norm.clone();
        }
        AppConfig::save_in_background(&c_nqs);
        if let Some(h) = h_nqs.upgrade() {
            h.set_notify_quota_scope(norm.into());
        }
    });

    let c_rtm = Arc::clone(&config_arc);
    let h_rtm = window_handle.clone();
    main_window.on_set_stealth_request_type_mode(move |mode| {
        let norm = match mode.as_str().trim().to_ascii_lowercase().as_str() {
            "standard" => "standard",
            "none" => "none",
            _ => "agent",
        }
        .to_string();
        {
            let mut cfg = c_rtm.write();
            cfg.request_type_mode = norm.clone();
        }
        amr::proxy::antigravity::set_request_type_mode(&norm);
        AppConfig::save_in_background(&c_rtm);
        if let Some(h) = h_rtm.upgrade() {
            h.set_stealth_request_type_mode(norm.into());
        }
    });

    let c_port = Arc::clone(&config_arc);
    let h_port = window_handle.clone();
    main_window.on_toggle_portable_mode(move || {
        let next_val = {
            let mut cfg = c_port.write();
            let next = !cfg.portable_mode;
            let _ = cfg.migrate_portable_storage(next);
            cfg.portable_mode
        };
        let (f_path, f_size) = AppConfig::config_folder_info_for(next_val);
        let size_mb = (f_size as f64) / (1024.0 * 1024.0);
        let size_display = if size_mb < 0.1 {
            format!("{} KB", f_size.div_ceil(1024))
        } else {
            format!("{:.1} MB", size_mb)
        };
        if let Some(h) = h_port.upgrade() {
            h.set_setting_portable_mode(next_val);
            h.set_config_folder_path(f_path.to_string_lossy().to_string().into());
            h.set_config_folder_size(size_display.into());
        }
    });

    let c_upd = Arc::clone(&config_arc);
    let h_upd = window_handle.clone();
    main_window.on_toggle_check_updates(move || {
        let next_val = {
            let mut cfg = c_upd.write();
            cfg.check_updates_startup = !cfg.check_updates_startup;
            let _ = cfg.save();
            cfg.check_updates_startup
        };
        if let Some(h) = h_upd.upgrade() {
            h.set_setting_check_updates(next_val);
        }
    });

    let c_slog = Arc::clone(&config_arc);
    let h_slog = window_handle.clone();
    main_window.on_toggle_show_logs(move || {
        let next_val = {
            let mut cfg = c_slog.write();
            cfg.show_logs_tab = !cfg.show_logs_tab;
            let _ = cfg.save();
            cfg.show_logs_tab
        };
        if let Some(h) = h_slog.upgrade() {
            h.set_show_logs_tab(next_val);
        }
    });

    let c_sstat = Arc::clone(&config_arc);
    let h_sstat = window_handle.clone();
    main_window.on_toggle_show_stats(move || {
        let next_val = {
            let mut cfg = c_sstat.write();
            cfg.show_stats_tab = !cfg.show_stats_tab;
            let _ = cfg.save();
            cfg.show_stats_tab
        };
        if let Some(h) = h_sstat.upgrade() {
            h.set_show_stats_tab(next_val);
        }
    });

    let c_sconn = Arc::clone(&config_arc);
    let h_sconn = window_handle.clone();
    main_window.on_toggle_show_connectors(move || {
        let next_val = {
            let mut cfg = c_sconn.write();
            cfg.show_connectors_tab = !cfg.show_connectors_tab;
            let _ = cfg.save();
            cfg.show_connectors_tab
        };
        if let Some(h) = h_sconn.upgrade() {
            h.set_show_connectors_tab(next_val);
        }
    });

    let c_def_reason = Arc::clone(&config_arc);
    let h_def_reason = window_handle.clone();
    main_window.on_set_default_reasoning_mode(move |mode| {
        let m = mode.to_string();
        {
            let mut cfg = c_def_reason.write();
            cfg.default_reasoning_mode = m.clone();
            let _ = cfg.save();
        }
        if let Some(h) = h_def_reason.upgrade() {
            h.set_default_reasoning_mode(m.into());
        }
    });

    let c_mcp = Arc::clone(&config_arc);
    let h_mcp = window_handle.clone();
    main_window.on_toggle_mcp_enabled(move || {
        let next_val = {
            let mut cfg = c_mcp.write();
            cfg.mcp_enabled = !cfg.mcp_enabled;
            let _ = cfg.save();
            cfg.mcp_enabled
        };
        if let Some(h) = h_mcp.upgrade() {
            h.set_mcp_enabled(next_val);
        }
    });

    let c_err_norm = Arc::clone(&config_arc);
    let h_err_norm = window_handle.clone();
    main_window.on_toggle_standardized_error_handling(move || {
        let next_val = {
            let mut cfg = c_err_norm.write();
            cfg.standardized_error_handling = !cfg.standardized_error_handling;
            amr::proxy::server::diagnostics::set_runtime_error_formatting(
                cfg.standardized_error_handling,
                &cfg.language,
            );
            let _ = cfg.save();
            cfg.standardized_error_handling
        };
        if let Some(h) = h_err_norm.upgrade() {
            h.set_standardized_error_handling(next_val);
        }
    });

    let c_to_low = Arc::clone(&config_arc);
    let h_to_low = window_handle.clone();
    main_window.on_toggle_thinking_off_to_low(move || {
        let next_val = {
            let mut cfg = c_to_low.write();
            cfg.thinking_off_to_low = !cfg.thinking_off_to_low;
            let _ = cfg.save();
            cfg.thinking_off_to_low
        };
        if let Some(h) = h_to_low.upgrade() {
            h.set_thinking_off_to_low(next_val);
        }
    });

    let c_show_exp = Arc::clone(&config_arc);
    let h_show_exp = window_handle.clone();
    let m_show_exp = models_model.clone();
    main_window.on_toggle_show_experimental_models(move || {
        let (next_val, display_models, cfg_snapshot) = {
            let mut cfg = c_show_exp.write();
            cfg.show_experimental_models = !cfg.show_experimental_models;
            cfg.rebuild_models_from_accounts();
            let _ = cfg.save();
            (
                cfg.show_experimental_models,
                get_display_models(&cfg),
                cfg.clone(),
            )
        };
        m_show_exp.set_vec(display_models);
        if let Some(h) = h_show_exp.upgrade() {
            h.set_show_experimental_models(next_val);
        }
        let h_show_exp_done = h_show_exp.clone();
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&cfg_snapshot);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_show_exp_done.upgrade() {
                    refresh_connectors_ui(&h, &cfg_snapshot);
                }
            });
        });
    });

    let c_hide_unavail = Arc::clone(&config_arc);
    let h_hide_unavail = window_handle.clone();
    let m_hide_unavail = models_model.clone();
    main_window.on_toggle_hide_unavailable_models(move || {
        let (next_val, display_models, cfg_snapshot) = {
            let mut cfg = c_hide_unavail.write();
            cfg.hide_unavailable_models = !cfg.hide_unavailable_models;
            cfg.rebuild_models_from_accounts();
            let _ = cfg.save();
            (
                cfg.hide_unavailable_models,
                get_display_models(&cfg),
                cfg.clone(),
            )
        };
        m_hide_unavail.set_vec(display_models);
        if let Some(h) = h_hide_unavail.upgrade() {
            h.set_hide_unavailable_models(next_val);
        }
        let h_hide_unavail_done = h_hide_unavail.clone();
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&cfg_snapshot);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_hide_unavail_done.upgrade() {
                    refresh_connectors_ui(&h, &cfg_snapshot);
                }
            });
        });
    });

    let c_dm = Arc::clone(&config_arc);
    let h_dm = window_handle.clone();
    main_window.on_toggle_dash_show_metrics(move || {
        let next_val = {
            let mut cfg = c_dm.write();
            cfg.dash_show_metrics = !cfg.dash_show_metrics;
            let _ = cfg.save();
            cfg.dash_show_metrics
        };
        if let Some(h) = h_dm.upgrade() {
            h.set_dash_show_metrics(next_val);
        }
    });

    let c_dc = Arc::clone(&config_arc);
    let h_dc = window_handle.clone();
    main_window.on_toggle_dash_show_claude_quota(move || {
        let next_val = {
            let mut cfg = c_dc.write();
            cfg.dash_show_claude_quota = !cfg.dash_show_claude_quota;
            let _ = cfg.save();
            cfg.dash_show_claude_quota
        };
        if let Some(h) = h_dc.upgrade() {
            h.set_dash_show_claude_quota(next_val);
        }
    });

    let c_dg = Arc::clone(&config_arc);
    let h_dg = window_handle.clone();
    main_window.on_toggle_dash_show_gemini_quota(move || {
        let next_val = {
            let mut cfg = c_dg.write();
            cfg.dash_show_gemini_quota = !cfg.dash_show_gemini_quota;
            let _ = cfg.save();
            cfg.dash_show_gemini_quota
        };
        if let Some(h) = h_dg.upgrade() {
            h.set_dash_show_gemini_quota(next_val);
        }
    });

    let c_dr = Arc::clone(&config_arc);
    let h_dr = window_handle.clone();
    main_window.on_toggle_dash_show_nearest_reset(move || {
        let next_val = {
            let mut cfg = c_dr.write();
            cfg.dash_show_nearest_reset = !cfg.dash_show_nearest_reset;
            let _ = cfg.save();
            cfg.dash_show_nearest_reset
        };
        if let Some(h) = h_dr.upgrade() {
            h.set_dash_show_nearest_reset(next_val);
        }
    });

    let c_bill = Arc::clone(&config_arc);
    let h_bill = window_handle.clone();
    main_window.on_toggle_billing_emulation(move || {
        let next_val = {
            let mut cfg = c_bill.write();
            cfg.enable_billing_emulation = !cfg.enable_billing_emulation;
            let _ = cfg.save();
            cfg.enable_billing_emulation
        };
        if let Some(h) = h_bill.upgrade() {
            h.set_enable_billing_emulation(next_val);
        }
    });

    let c_jitter = Arc::clone(&config_arc);
    let h_jitter = window_handle.clone();
    main_window.on_set_cadence_jitter_percent(move |val| {
        {
            let mut cfg = c_jitter.write();
            cfg.cadence_jitter_percent = val.clamp(5, 50) as u8;
            let _ = cfg.save();
        }
        if let Some(h) = h_jitter.upgrade() {
            h.set_cadence_jitter_percent(val);
        }
    });

    let c_qvm = Arc::clone(&config_arc);
    let h_qvm = window_handle.clone();
    main_window.on_set_quota_view_mode(move |mode_slint| {
        let mode_str = mode_slint.to_string();
        {
            let mut cfg = c_qvm.write();
            cfg.quota_view_mode = mode_str.clone();
            let _ = cfg.save();
        }
        if let Some(h) = h_qvm.upgrade() {
            h.set_quota_view_mode(mode_str.into());
        }
    });


    let c_slock = Arc::clone(&config_arc);
    let h_slock = window_handle.clone();
    main_window.on_toggle_stealth_lock_prod(move || {
        let new_val = {
            let mut cfg = c_slock.write();
            cfg.lock_production_endpoints = !cfg.lock_production_endpoints;
            let _ = cfg.save();
            cfg.lock_production_endpoints
        };
        if let Some(h) = h_slock.upgrade() {
            h.set_stealth_lock_prod(new_val);
        }
    });

    let c_scd = Arc::clone(&config_arc);
    let h_scd = window_handle.clone();
    main_window.on_toggle_stealth_cooldown_429(move || {
        let new_val = {
            let mut cfg = c_scd.write();
            cfg.cooldown_on_429 = !cfg.cooldown_on_429;
            let _ = cfg.save();
            cfg.cooldown_on_429
        };
        if let Some(h) = h_scd.upgrade() {
            h.set_stealth_cooldown_429(new_val);
        }
    });

    let c_scdd = Arc::clone(&config_arc);
    let h_scdd = window_handle.clone();
    main_window.on_set_stealth_cooldown_duration(move |dur| {
        {
            let mut cfg = c_scdd.write();
            cfg.cooldown_duration_secs = dur as u64;
            let _ = cfg.save();
        }
        if let Some(h) = h_scdd.upgrade() {
            h.set_stealth_cooldown_duration(dur);
        }
    });

    let c_splat = Arc::clone(&config_arc);
    let h_splat = window_handle.clone();
    main_window.on_set_stealth_platform(move |plat| {
        let plat_str = plat.to_string();
        {
            let mut cfg = c_splat.write();
            cfg.spoof_platform = plat_str.clone();
            let _ = cfg.save();
        }
        if let Some(h) = h_splat.upgrade() {
            h.set_stealth_spoof_platform(plat_str.into());
        }
    });

    let c_side = Arc::clone(&config_arc);
    let h_side = window_handle.clone();
    main_window.on_set_stealth_ide_version(move |ver| {
        let ver_str = ver.to_string();
        {
            let mut cfg = c_side.write();
            cfg.spoof_ide_version = ver_str.clone();
            let _ = cfg.save();
        }
        if let Some(h) = h_side.upgrade() {
            h.set_stealth_spoof_ide_version(ver_str.into());
        }
    });

    let c_sarfp = Arc::clone(&config_arc);
    let h_sarfp = window_handle.clone();
    main_window.on_toggle_stealth_auto_rotate_fp(move || {
        let new_val = {
            let mut cfg = c_sarfp.write();
            cfg.auto_rotate_fp_on_limit = !cfg.auto_rotate_fp_on_limit;
            let _ = cfg.save();
            cfg.auto_rotate_fp_on_limit
        };
        if let Some(h) = h_sarfp.upgrade() {
            h.set_stealth_auto_rotate_fp(new_val);
        }
    });

    let c_scjit = Arc::clone(&config_arc);
    let h_scjit = window_handle.clone();
    main_window.on_set_stealth_cooldown_jitter(move |pct| {
        {
            let mut cfg = c_scjit.write();
            cfg.cooldown_jitter_percent = (pct as u8).clamp(0, 50);
            cfg.request_jitter = pct > 0;
            let _ = cfg.save();
        }
        if let Some(h) = h_scjit.upgrade() {
            h.set_stealth_cooldown_jitter_pct(pct);
        }
    });

    let c_smc = Arc::clone(&config_arc);
    let h_smc = window_handle.clone();
    main_window.on_set_stealth_max_concurrent(move |val| {
        let clamped = (val.max(0) as u32).min(32);
        {
            let mut cfg = c_smc.write();
            cfg.max_concurrent_per_account = clamped;
        }
        AppConfig::save_in_background(&c_smc);
        if let Some(h) = h_smc.upgrade() {
            h.set_stealth_max_concurrent_per_account(clamped as i32);
        }
    });

    let c_spm = Arc::clone(&config_arc);
    let h_spm = window_handle.clone();
    main_window.on_set_stealth_pacing_ms(move |ms| {
        let clamped = (ms.max(0) as u64).min(10000);
        {
            let mut cfg = c_spm.write();
            cfg.request_pacing_ms = clamped;
            let _ = cfg.save();
        }
        if let Some(h) = h_spm.upgrade() {
            h.set_stealth_request_pacing_ms(clamped as i32);
        }
    });

    let c_stls = Arc::clone(&config_arc);
    let h_stls = window_handle.clone();
    main_window.on_set_stealth_tls_profile(move |prof| {
        let prof_str = prof.to_string();
        {
            let mut cfg = c_stls.write();
            cfg.spoof_tls_profile = prof_str.clone();
            let _ = cfg.save();
        }
        if let Some(h) = h_stls.upgrade() {
            h.set_stealth_tls_profile(prof_str.into());
        }
    });

    let c_sscm = Arc::clone(&config_arc);
    let h_sscm = window_handle.clone();
    main_window.on_toggle_stealth_sanitize_client_markers(move || {
        let new_val = {
            let mut cfg = c_sscm.write();
            cfg.spoof_sanitize_client_markers = !cfg.spoof_sanitize_client_markers;
            amr::proxy::antigravity::set_client_marker_sanitization_enabled(
                cfg.spoof_sanitize_client_markers,
            );
            let _ = cfg.save();
            cfg.spoof_sanitize_client_markers
        };
        if let Some(h) = h_sscm.upgrade() {
            h.set_stealth_sanitize_client_markers(new_val);
        }
    });

    let c_sarch = Arc::clone(&config_arc);
    let h_sarch = window_handle.clone();
    main_window.on_set_stealth_arch(move |arch| {
        let arch_str = arch.to_string();
        {
            let mut cfg = c_sarch.write();
            cfg.spoof_arch = arch_str.clone();
            let _ = cfg.save();
        }
        if let Some(h) = h_sarch.upgrade() {
            h.set_stealth_spoof_arch(arch_str.into());
        }
    });

    let c_swfr = Arc::clone(&config_arc);
    let h_swfr = window_handle.clone();
    main_window.on_toggle_stealth_waf_fold_retry(move || {
        let new_val = {
            let mut cfg = c_swfr.write();
            cfg.waf_429_fold_retry = !cfg.waf_429_fold_retry;
            let _ = cfg.save();
            cfg.waf_429_fold_retry
        };
        if let Some(h) = h_swfr.upgrade() {
            h.set_stealth_waf_fold_retry(new_val);
        }
    });

    let c_su = Arc::clone(&config_arc);
    let h_su = window_handle.clone();
    main_window.on_confirm_unlock_spoofing(move || {
        {
            let mut cfg = c_su.write();
            cfg.spoofing_unlocked = true;
            let _ = cfg.save();
        }
        if let Some(h) = h_su.upgrade() {
            h.set_spoofing_unlocked(true);
        }
    });

    let c_rsd = Arc::clone(&config_arc);
    let h_rsd = window_handle.clone();
    main_window.on_reset_spoofing_defaults(move || {
        let def = AppConfig::default();
        {
            let mut cfg = c_rsd.write();
            cfg.lock_production_endpoints = def.lock_production_endpoints;
            cfg.spoof_anthropic_beta = def.spoof_anthropic_beta;
            cfg.spoof_session_id_fnv = def.spoof_session_id_fnv;
            cfg.spoof_thinking_signature = def.spoof_thinking_signature;
            cfg.spoof_claude_max_tokens = def.spoof_claude_max_tokens;
            cfg.spoof_platform = def.spoof_platform.clone();
            cfg.spoof_ide_version = def.spoof_ide_version.clone();
            cfg.spoof_arch = def.spoof_arch.clone();
            cfg.spoof_tls_profile = def.spoof_tls_profile.clone();
            cfg.request_type_mode = def.request_type_mode.clone();
            cfg.waf_429_fold_retry = def.waf_429_fold_retry;
            cfg.spoof_sanitize_client_markers = def.spoof_sanitize_client_markers;
            cfg.cooldown_on_429 = def.cooldown_on_429;
            cfg.cooldown_duration_secs = def.cooldown_duration_secs;
            cfg.cooldown_jitter_percent = def.cooldown_jitter_percent;
            cfg.auto_rotate_fp_on_limit = def.auto_rotate_fp_on_limit;
            cfg.max_concurrent_per_account = def.max_concurrent_per_account;
            cfg.request_pacing_ms = def.request_pacing_ms;
            cfg.thinking_off_to_low = def.thinking_off_to_low;
            cfg.spoof_strip_billing_markers = def.spoof_strip_billing_markers;
            cfg.spoof_sanitize_prompt_contents = def.spoof_sanitize_prompt_contents;
            cfg.spoof_sanitizer_replacement = def.spoof_sanitizer_replacement.clone();
            cfg.spoof_custom_sanitizer_markers = def.spoof_custom_sanitizer_markers.clone();
            cfg.spoof_hub_cl = def.spoof_hub_cl.clone();
            cfg.spoof_datacollection_opt_in = def.spoof_datacollection_opt_in;
            cfg.spoof_custom_user_agent = def.spoof_custom_user_agent.clone();
            cfg.spoof_inject_official_labels = def.spoof_inject_official_labels;
            cfg.spoof_sanitize_tool_schemas = def.spoof_sanitize_tool_schemas;
            cfg.spoof_max_images_per_request = def.spoof_max_images_per_request;
            cfg.apply_runtime_spoofing();
            let _ = cfg.save();
        }
        if let Some(h) = h_rsd.upgrade() {
            h.set_stealth_lock_prod(def.lock_production_endpoints);
            h.set_stealth_anthropic_beta(def.spoof_anthropic_beta);
            h.set_stealth_session_id_fnv(def.spoof_session_id_fnv);
            h.set_stealth_thinking_signature(def.spoof_thinking_signature);
            h.set_stealth_claude_max_tokens(def.spoof_claude_max_tokens as i32);
            h.set_stealth_spoof_platform(def.spoof_platform.into());
            h.set_stealth_spoof_ide_version(def.spoof_ide_version.into());
            h.set_stealth_spoof_arch(def.spoof_arch.into());
            h.set_stealth_tls_profile(def.spoof_tls_profile.into());
            h.set_stealth_request_type_mode(def.request_type_mode.into());
            h.set_stealth_waf_fold_retry(def.waf_429_fold_retry);
            h.set_stealth_sanitize_client_markers(def.spoof_sanitize_client_markers);
            h.set_stealth_cooldown_429(def.cooldown_on_429);
            h.set_stealth_cooldown_duration(def.cooldown_duration_secs as i32);
            h.set_stealth_cooldown_jitter_pct(def.cooldown_jitter_percent as i32);
            h.set_stealth_auto_rotate_fp(def.auto_rotate_fp_on_limit);
            h.set_stealth_max_concurrent_per_account(def.max_concurrent_per_account as i32);
            h.set_stealth_request_pacing_ms(def.request_pacing_ms as i32);
            h.set_thinking_off_to_low(def.thinking_off_to_low);
            h.set_stealth_strip_billing_markers(def.spoof_strip_billing_markers);
            h.set_stealth_sanitize_prompt_contents(def.spoof_sanitize_prompt_contents);
            h.set_stealth_sanitizer_replacement(def.spoof_sanitizer_replacement.into());
            h.set_stealth_custom_sanitizer_markers(def.spoof_custom_sanitizer_markers.into());
            h.set_stealth_hub_cl(def.spoof_hub_cl.into());
            h.set_stealth_datacollection_opt_in(def.spoof_datacollection_opt_in);
            h.set_stealth_custom_user_agent(def.spoof_custom_user_agent.into());
            h.set_stealth_inject_official_labels(def.spoof_inject_official_labels);
            h.set_stealth_sanitize_tool_schemas(def.spoof_sanitize_tool_schemas);
            h.set_stealth_max_images_per_request(def.spoof_max_images_per_request as i32);
        }
    });

    let c_sab = Arc::clone(&config_arc);
    let h_sab = window_handle.clone();
    main_window.on_toggle_stealth_anthropic_beta(move || {
        let new_val = {
            let mut cfg = c_sab.write();
            cfg.spoof_anthropic_beta = !cfg.spoof_anthropic_beta;
            amr::proxy::server::headers::set_spoof_anthropic_beta_enabled(cfg.spoof_anthropic_beta);
            let _ = cfg.save();
            cfg.spoof_anthropic_beta
        };
        if let Some(h) = h_sab.upgrade() {
            h.set_stealth_anthropic_beta(new_val);
        }
    });

    let c_scmt = Arc::clone(&config_arc);
    let h_scmt = window_handle.clone();
    main_window.on_set_stealth_claude_max_tokens(move |val| {
        let clamped = (val.max(1024) as u32).min(200000);
        {
            let mut cfg = c_scmt.write();
            cfg.spoof_claude_max_tokens = clamped;
            amr::proxy::antigravity::set_spoof_claude_max_tokens(clamped);
        }
        AppConfig::save_in_background(&c_scmt);
        if let Some(h) = h_scmt.upgrade() {
            h.set_stealth_claude_max_tokens(clamped as i32);
        }
    });

    let c_ssfnv = Arc::clone(&config_arc);
    let h_ssfnv = window_handle.clone();
    main_window.on_toggle_stealth_session_id_fnv(move || {
        let new_val = {
            let mut cfg = c_ssfnv.write();
            cfg.spoof_session_id_fnv = !cfg.spoof_session_id_fnv;
            amr::proxy::antigravity::set_spoof_session_id_fnv_enabled(cfg.spoof_session_id_fnv);
            let _ = cfg.save();
            cfg.spoof_session_id_fnv
        };
        if let Some(h) = h_ssfnv.upgrade() {
            h.set_stealth_session_id_fnv(new_val);
        }
    });

    let c_stsig = Arc::clone(&config_arc);
    let h_stsig = window_handle.clone();
    main_window.on_toggle_stealth_thinking_signature(move || {
        let new_val = {
            let mut cfg = c_stsig.write();
            cfg.spoof_thinking_signature = !cfg.spoof_thinking_signature;
            amr::proxy::antigravity::set_spoof_thinking_signature_enabled(
                cfg.spoof_thinking_signature,
            );
            let _ = cfg.save();
            cfg.spoof_thinking_signature
        };
        if let Some(h) = h_stsig.upgrade() {
            h.set_stealth_thinking_signature(new_val);
        }
    });

    let c_arc = Arc::clone(&config_arc);
    let h_arc = window_handle.clone();
    main_window.on_set_active_refresh_cadence(move |mins| {
        {
            let mut cfg = c_arc.write();
            cfg.active_account_refresh_mins = mins as u32;
            let _ = cfg.save();
        }
        if let Some(h) = h_arc.upgrade() {
            h.set_active_account_refresh_mins(mins);
        }
    });

    let c_prc = Arc::clone(&config_arc);
    let h_prc = window_handle.clone();
    main_window.on_set_pool_refresh_cadence(move |mins| {
        {
            let mut cfg = c_prc.write();
            cfg.pool_account_refresh_mins = mins as u32;
            let _ = cfg.save();
        }
        if let Some(h) = h_prc.upgrade() {
            h.set_pool_account_refresh_mins(mins);
        }
    });

    let c_sbm = Arc::clone(&config_arc);
    let h_sbm = window_handle.clone();
    main_window.on_toggle_stealth_strip_billing_markers(move || {
        let new_val = {
            let mut cfg = c_sbm.write();
            cfg.spoof_strip_billing_markers = !cfg.spoof_strip_billing_markers;
            amr::proxy::antigravity::set_strip_billing_markers_enabled(
                cfg.spoof_strip_billing_markers,
            );
            let _ = cfg.save();
            cfg.spoof_strip_billing_markers
        };
        if let Some(h) = h_sbm.upgrade() {
            h.set_stealth_strip_billing_markers(new_val);
        }
    });

    let c_spc = Arc::clone(&config_arc);
    let h_spc = window_handle.clone();
    main_window.on_toggle_stealth_sanitize_prompt_contents(move || {
        let new_val = {
            let mut cfg = c_spc.write();
            cfg.spoof_sanitize_prompt_contents = !cfg.spoof_sanitize_prompt_contents;
            amr::proxy::antigravity::set_sanitize_prompt_contents_enabled(
                cfg.spoof_sanitize_prompt_contents,
            );
            let _ = cfg.save();
            cfg.spoof_sanitize_prompt_contents
        };
        if let Some(h) = h_spc.upgrade() {
            h.set_stealth_sanitize_prompt_contents(new_val);
        }
    });

    let c_ssr = Arc::clone(&config_arc);
    main_window.on_set_stealth_sanitizer_replacement(move |val| {
        let mut cfg = c_ssr.write();
        let trimmed = val.trim();
        cfg.spoof_sanitizer_replacement = if trimmed.is_empty() {
            "the IDE".to_string()
        } else {
            trimmed.to_string()
        };
        amr::proxy::antigravity::set_sanitizer_replacement(&cfg.spoof_sanitizer_replacement);
        let _ = cfg.save();
    });

    let c_scm = Arc::clone(&config_arc);
    main_window.on_set_stealth_custom_sanitizer_markers(move |val| {
        let mut cfg = c_scm.write();
        cfg.spoof_custom_sanitizer_markers = val.trim().to_string();
        amr::proxy::antigravity::set_custom_sanitizer_markers(&cfg.spoof_custom_sanitizer_markers);
        let _ = cfg.save();
    });

    let c_shc = Arc::clone(&config_arc);
    main_window.on_set_stealth_hub_cl(move |val| {
        let mut cfg = c_shc.write();
        cfg.spoof_hub_cl = val.trim().to_string();
        amr::proxy::antigravity::set_spoof_hub_cl(&cfg.spoof_hub_cl);
        let _ = cfg.save();
    });

    let c_sdo = Arc::clone(&config_arc);
    let h_sdo = window_handle.clone();
    main_window.on_toggle_stealth_datacollection_opt_in(move || {
        let new_val = {
            let mut cfg = c_sdo.write();
            cfg.spoof_datacollection_opt_in = !cfg.spoof_datacollection_opt_in;
            amr::proxy::antigravity::set_spoof_datacollection_opt_in(
                cfg.spoof_datacollection_opt_in,
            );
            let _ = cfg.save();
            cfg.spoof_datacollection_opt_in
        };
        if let Some(h) = h_sdo.upgrade() {
            h.set_stealth_datacollection_opt_in(new_val);
        }
    });

    let c_scu = Arc::clone(&config_arc);
    main_window.on_set_stealth_custom_user_agent(move |val| {
        let mut cfg = c_scu.write();
        cfg.spoof_custom_user_agent = val.trim().to_string();
        amr::proxy::antigravity::set_spoof_custom_user_agent(&cfg.spoof_custom_user_agent);
        let _ = cfg.save();
    });

    let c_sil = Arc::clone(&config_arc);
    let h_sil = window_handle.clone();
    main_window.on_toggle_stealth_inject_official_labels(move || {
        let new_val = {
            let mut cfg = c_sil.write();
            cfg.spoof_inject_official_labels = !cfg.spoof_inject_official_labels;
            amr::proxy::antigravity::set_spoof_inject_official_labels_enabled(
                cfg.spoof_inject_official_labels,
            );
            let _ = cfg.save();
            cfg.spoof_inject_official_labels
        };
        if let Some(h) = h_sil.upgrade() {
            h.set_stealth_inject_official_labels(new_val);
        }
    });

    let c_sts = Arc::clone(&config_arc);
    let h_sts = window_handle.clone();
    main_window.on_toggle_stealth_sanitize_tool_schemas(move || {
        let new_val = {
            let mut cfg = c_sts.write();
            cfg.spoof_sanitize_tool_schemas = !cfg.spoof_sanitize_tool_schemas;
            amr::proxy::antigravity::set_spoof_sanitize_tool_schemas_enabled(
                cfg.spoof_sanitize_tool_schemas,
            );
            let _ = cfg.save();
            cfg.spoof_sanitize_tool_schemas
        };
        if let Some(h) = h_sts.upgrade() {
            h.set_stealth_sanitize_tool_schemas(new_val);
        }
    });

    let c_smi = Arc::clone(&config_arc);
    let h_smi = window_handle.clone();
    main_window.on_set_stealth_max_images_per_request(move |val| {
        let clamped = (val.max(0) as u32).min(64);
        {
            let mut cfg = c_smi.write();
            cfg.spoof_max_images_per_request = clamped;
            amr::proxy::antigravity::set_spoof_max_images_per_request(clamped);
            let _ = cfg.save();
        }
        if let Some(h) = h_smi.upgrade() {
            h.set_stealth_max_images_per_request(clamped as i32);
        }
    });

}
