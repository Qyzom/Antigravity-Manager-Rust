#![windows_subsystem = "windows"]

slint::include_modules!();

mod instance;

use amr::autostart::set_autostart;
use amr::cli::CliArgs;
use amr::config::{AppConfig, RoutingStrategy, UpstreamAccount};
use amr::i18n::{get_translations, Language};
mod app;
use app::desktop::capture_and_save_screenshots;
#[cfg(target_os = "linux")]
use app::desktop::setup_linux_desktop_integration;
use app::i18n_bridge::apply_translations;
use amr::proxy::antigravity;
use amr::proxy::server::{create_proxy_router, AppState};
use amr::proxy::stats::ProxyStats;
use amr::sys_metrics::get_process_memory_string;
use amr::tray::{SystemTray, TrayAction};
use clap::Parser;
use parking_lot::RwLock;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

use app::ui_helpers::*;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let args = CliArgs::parse();
    if let Some(target_dir) = args.take_screenshots.as_ref() {
        return capture_and_save_screenshots(target_dir);
    }

    let mut single_instance_guard = match instance::acquire_single_instance(!args.start_minimized) {
        instance::InstanceAcquireResult::Primary(guard) => Some(guard),
        instance::InstanceAcquireResult::AlreadyRunning => {
            log::info!("AMR is already running; signaled existing instance and exiting.");
            return Ok(());
        }
    };

    #[cfg(target_os = "linux")]
    std::thread::spawn(setup_linux_desktop_integration);

    if let Some(ref cfg_path) = args.config {
        AppConfig::set_custom_config_path(std::path::PathBuf::from(cfg_path));
    }

    let mut config = AppConfig::load();
    if let Some(port) = args.port {
        config.port = port;
    }

    let config_arc = Arc::new(RwLock::new(config));
    let stats_arc = Arc::new(ProxyStats::new());
    let balancer_arc = Arc::new(amr::proxy::balancer::LoadBalancer::new());
    let cfg_version = Arc::new(AtomicU64::new(1));
    let (stop_sender, stop_receiver) = watch::channel(false);
    let initial_proxy_enabled = config_arc.read().auto_start_proxy;
    let (proxy_enable_tx, mut proxy_enable_rx) = watch::channel(initial_proxy_enabled);
    let (proxy_reload_tx, mut proxy_reload_rx) = watch::channel(0u64);

    let proxy_running = Arc::new(AtomicBool::new(false));

    // Shared AppState for server and direct UI actions (diagnostics, MCP, proxy testing)
    let shared_http_client = amr::proxy::server::build_gfe_wreq_client(usize::MAX, None).unwrap_or_default();

    let shared_app_state = Arc::new(AppState {
        config: Arc::clone(&config_arc),
        stats: Arc::clone(&stats_arc),
        balancer: Arc::clone(&balancer_arc),
        http_client: shared_http_client,
        cfg_version: Arc::clone(&cfg_version),
        proxy_clients: Arc::new(parking_lot::RwLock::new(std::collections::HashMap::new())),
    });

    // Spawn proxy server in background
    let s_cfg = Arc::clone(&config_arc);
    let mut s_stop_rx = stop_receiver.clone();
    let p_running_srv = Arc::clone(&proxy_running);
    let s_state = (*shared_app_state).clone();

    tokio::spawn(async move {
        let state = s_state;

        loop {
            if *s_stop_rx.borrow() {
                break;
            }

            if !*proxy_enable_rx.borrow_and_update() {
                p_running_srv.store(false, Ordering::SeqCst);
                tokio::select! {
                    _ = proxy_enable_rx.changed() => {
                        continue;
                    }
                    _ = s_stop_rx.changed() => {
                        break;
                    }
                }
            }

            let (host, port) = {
                let cfg = s_cfg.read();
                (cfg.host.clone(), cfg.port)
            };
            let addr = format!("{}:{}", host, port);
            log::info!("Starting AMR core server on http://{}", addr);

            // Resilient bind: retry with backoff if port is temporarily in TIME_WAIT / in use
            let mut listener_opt = None;
            for attempt in 1..=10 {
                match tokio::net::TcpListener::bind(&addr).await {
                    Ok(l) => {
                        listener_opt = Some(l);
                        break;
                    }
                    Err(e) => {
                        log::warn!(
                            "Bind attempt {} failed for {}: {}. Retrying in 300ms...",
                            attempt,
                            addr,
                            e
                        );
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                }
            }

            let listener = match listener_opt {
                Some(l) => {
                    log::info!(
                        "AMR core server successfully bound and listening on http://{}",
                        addr
                    );
                    p_running_srv.store(true, Ordering::SeqCst);
                    l
                }
                None => {
                    log::error!("AMR failed to bind to {} after 10 attempts", addr);
                    let bind_err = format!("Port {} is already in use or cannot be bound", addr);
                    state.stats.record_detailed_request(
                        "BIND",
                        &addr,
                        "proxy-listener",
                        500,
                        0,
                        0,
                        "System",
                        "-",
                        "",
                        "",
                        "",
                        Some(bind_err.as_str()),
                    );
                    p_running_srv.store(false, Ordering::SeqCst);
                    tokio::select! {
                        _ = proxy_enable_rx.changed() => continue,
                        _ = s_stop_rx.changed() => break,
                    }
                }
            };

            let app = create_proxy_router(state.clone());
            let server = axum::serve(listener, app);

            tokio::select! {
                res = server => {
                    if let Err(e) = res {
                        log::error!("AMR server error: {}", e);
                    }
                }
                _ = proxy_enable_rx.changed() => {
                    log::info!("AMR server shutting down listener per user toggle.");
                }
                _ = proxy_reload_rx.changed() => {
                    log::info!("AMR server reloading listener with new network config.");
                }
                _ = s_stop_rx.changed() => {
                    log::info!("AMR server received application shutdown signal.");
                    break;
                }
            }

            p_running_srv.store(false, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });

    // Background dual-cadence account refresh task
    let bg_cfg = Arc::clone(&config_arc);
    let bg_balancer = Arc::clone(&balancer_arc);
    let bg_state = Arc::clone(&shared_app_state);
    let mut bg_stop_rx = stop_receiver.clone();

    tokio::spawn(async move {
        let (init_active_mins, init_pool_mins, init_jitter) = {
            let cfg = bg_cfg.read();
            (
                cfg.active_account_refresh_mins.clamp(1, 10),
                cfg.pool_account_refresh_mins.clamp(1, 60),
                cfg.cadence_jitter_percent.clamp(0, 50),
            )
        };
        let mut next_active_check = tokio::time::Instant::now()
            + Duration::from_secs(AppConfig::calculate_jittered_secs(
                init_active_mins,
                init_jitter,
            ));
        // Offset pool check so active and pool refreshes never collide
        let mut next_pool_check = tokio::time::Instant::now()
            + Duration::from_secs(
                AppConfig::calculate_jittered_secs(init_pool_mins, init_jitter) + 45,
            );

        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = bg_stop_rx.changed() => {
                    break;
                }
            }

            bg_balancer.cleanup_expired_sessions(3600);

            let (active_id, active_mins, pool_mins, jitter_pct) = {
                let cfg = bg_cfg.read();
                (
                    cfg.active_account_id.clone(),
                    cfg.active_account_refresh_mins.clamp(1, 10),
                    cfg.pool_account_refresh_mins.clamp(1, 60),
                    cfg.cadence_jitter_percent.clamp(0, 50),
                )
            };

            let now = tokio::time::Instant::now();
            let check_active = now >= next_active_check;
            let check_pool = now >= next_pool_check;

            // 1. Process active account check if due
            if check_active {
                next_active_check = tokio::time::Instant::now()
                    + Duration::from_secs(AppConfig::calculate_jittered_secs(
                        active_mins,
                        jitter_pct,
                    ));
                // Prevent overlap with upcoming pool check
                if next_pool_check > next_active_check
                    && (next_pool_check - next_active_check) < Duration::from_secs(30)
                {
                    next_pool_check += Duration::from_secs(45);
                }

                let active_acc_id = {
                    let cfg = bg_cfg.read();
                    cfg.accounts
                        .iter()
                        .find(|a| active_id.as_deref() == Some(&a.id) && a.is_active)
                        .map(|a| a.id.clone())
                };

                if let Some(id) = active_acc_id {
                    sync_account_quota_and_models(&bg_state, &id, false, false).await;
                }
            }

            // 2. Process pool accounts check if due (staggered and non-simultaneous)
            if check_pool {
                next_pool_check = tokio::time::Instant::now()
                    + Duration::from_secs(AppConfig::calculate_jittered_secs(
                        pool_mins, jitter_pct,
                    ));
                // Prevent collision with next active check
                if next_active_check > next_pool_check
                    && (next_active_check - next_pool_check) < Duration::from_secs(30)
                {
                    next_active_check += Duration::from_secs(45);
                }

                let pool_account_ids: Vec<String> = {
                    let cfg = bg_cfg.read();
                    cfg.accounts
                        .iter()
                        .filter(|a| {
                            a.is_active
                                && active_id.as_deref() != Some(&a.id)
                                && !(a.status == "ERROR" && a.refresh_token.is_none())
                        })
                        .map(|a| a.id.clone())
                        .collect()
                };

                for (idx, id) in pool_account_ids.into_iter().enumerate() {
                    if idx > 0 {
                        tokio::time::sleep(Duration::from_millis(AppConfig::random_delay_ms(
                            250, 750,
                        )))
                        .await;
                    }
                    sync_account_quota_and_models(&bg_state, &id, false, false).await;
                }
            }
        }
    });

    // Startup dynamic catalog & quota sync across all active accounts (in parallel)
    let startup_cfg = Arc::clone(&config_arc);
    let startup_state = Arc::clone(&shared_app_state);
    tokio::spawn(async move {
        let active_account_ids: Vec<String> = {
            let cfg = startup_cfg.read();
            cfg.accounts
                .iter()
                .filter(|a| a.is_active && !a.api_key.is_empty())
                .map(|a| a.id.clone())
                .collect()
        };

        if active_account_ids.is_empty() {
            return;
        }

        log::info!(
            "Synchronizing {} active upstream account(s) on proxy launch...",
            active_account_ids.len()
        );

        let futs = active_account_ids.into_iter().map(|acc_id| {
            let st = Arc::clone(&startup_state);
            async move {
                if sync_account_quota_and_models(&st, &acc_id, true, false).await {
                    log::info!("Synchronized upstream models for {} on startup", acc_id);
                }
            }
        });
        futures_util::future::join_all(futs).await;
    });

    #[cfg(not(windows))]
    {
        let start_minimized = args.start_minimized;
        // Enforce Winit backend with FemtoVG renderer for hardware-accelerated OpenGL and embedded fonts
        std::env::set_var("SLINT_BACKEND", "winit");
        // Ensure Wayland / X11 window manager associates window with amr.desktop / GNOME dock icon
        let mut backend_builder = i_slint_backend_winit::Backend::builder();
        backend_builder = backend_builder.with_window_attributes_hook(move |attrs| {
            let attrs = attrs.with_visible(!start_minimized);
            #[cfg(target_os = "linux")]
            {
                use i_slint_backend_winit::winit::platform::wayland::WindowAttributesExtWayland;
                use i_slint_backend_winit::winit::platform::x11::WindowAttributesExtX11;
                let attrs = WindowAttributesExtWayland::with_name(attrs, "amr", "amr");
                let attrs = WindowAttributesExtX11::with_name(attrs, "amr", "amr");
                let icon_bytes = include_bytes!("../assets/icons/tray_32x32.rgba");
                if let Ok(icon) = i_slint_backend_winit::winit::window::Icon::from_rgba(
                    icon_bytes.to_vec(),
                    32,
                    32,
                ) {
                    attrs.with_window_icon(Some(icon))
                } else {
                    attrs
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                attrs
            }
        });
        if let Ok(backend) = backend_builder.build() {
            let _ = slint::platform::set_platform(Box::new(backend));
        }
        let _ = slint::set_xdg_app_id("amr");
    }

    #[cfg(target_os = "linux")]
    {
        if let Err(e) = gtk::init() {
            log::warn!("Failed to initialize GTK for system tray: {:?}", e);
        }
    }

    thread_local! {
        static AMR_WIN: std::cell::RefCell<Option<MainWindow>> = const { std::cell::RefCell::new(None) };
        static AMR_WIN_FACTORY: std::cell::RefCell<Option<Box<dyn Fn() -> Option<MainWindow>>>> = const { std::cell::RefCell::new(None) };
        static AMR_TIMER: std::cell::RefCell<Option<slint::Timer>> = const { std::cell::RefCell::new(None) };
    }

    fn ensure_main_window() -> Option<slint::Weak<MainWindow>> {
        AMR_WIN.with(|cell| {
            if let Some(w) = cell.borrow().as_ref() {
                return Some(w.as_weak());
            }
            let created = AMR_WIN_FACTORY.with(|f| f.borrow().as_ref().and_then(|func| func()));
            if let Some(w) = created {
                let weak = w.as_weak();
                *cell.borrow_mut() = Some(w);
                Some(weak)
            } else {
                None
            }
        })
    }

    let initial_visible = !args.start_minimized;
    let is_window_visible = Arc::new(AtomicBool::new(initial_visible));

    // System Tray Instance Holder
    let tray_holder: Rc<std::cell::RefCell<Option<SystemTray>>> =
        Rc::new(std::cell::RefCell::new(None));
    {
        let initial_lang = Language::from_str_code(&config_arc.read().language);
        let t_init = get_translations(initial_lang);
        let vis_tray = Arc::clone(&is_window_visible);
        if let Ok(tray) = SystemTray::new(
            &t_init.lbl_tray_show,
            &t_init.lbl_tray_exit,
            &t_init.lbl_tray_tooltip,
            move |action| {
                let vis = Arc::clone(&vis_tray);
                if action == TrayAction::Exit {
                    std::thread::spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(350));
                        std::process::exit(0);
                    });
                }
                let _ = slint::invoke_from_event_loop(move || match action {
                    TrayAction::Show => {
                        if let Some(w) = ensure_main_window().and_then(|wk| wk.upgrade()) {
                            show_and_focus_window(&w);
                            vis.store(true, Ordering::SeqCst);
                        }
                    }
                    TrayAction::Toggle => {
                        if let Some(w) = ensure_main_window().and_then(|wk| wk.upgrade()) {
                            use i_slint_backend_winit::WinitWindowAccessor;
                            let is_showing = w
                                .window()
                                .with_winit_window(|win| {
                                    win.is_visible().unwrap_or(true)
                                        && !win.is_minimized().unwrap_or(false)
                                })
                                .unwrap_or_else(|| vis.load(Ordering::SeqCst));
                            if is_showing {
                                hide_window_to_tray(&w);
                                vis.store(false, Ordering::SeqCst);
                            } else {
                                show_and_focus_window(&w);
                                vis.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    TrayAction::Exit => {
                        let _ = slint::quit_event_loop();
                    }
                });
            },
        ) {
            *tray_holder.borrow_mut() = Some(tray);
        }
    }

    if let Some(ref mut guard) = single_instance_guard {
        let vis_ipc = Arc::clone(&is_window_visible);
        guard.start_activation_listener(move || {
            let vis = Arc::clone(&vis_ipc);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ensure_main_window().and_then(|wk| wk.upgrade()) {
                    show_and_focus_window(&w);
                    vis.store(true, Ordering::SeqCst);
                }
            });
        });
    }

    #[cfg(target_os = "linux")]
    let _gtk_timer = {
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(50),
            move || {
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }
            },
        );
        timer
    };

    {
        let config_arc = Arc::clone(&config_arc);
        let stats_arc = Arc::clone(&stats_arc);
        let balancer_arc = Arc::clone(&balancer_arc);
        let cfg_version = Arc::clone(&cfg_version);
        let proxy_running = Arc::clone(&proxy_running);
        let proxy_enable_tx = proxy_enable_tx.clone();
        let proxy_reload_tx = proxy_reload_tx.clone();
        let tray_holder = Rc::clone(&tray_holder);

        AMR_WIN_FACTORY.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(move || {
                let main_window = match MainWindow::new() {
                    Ok(w) => w,
                    Err(e) => {
                        log::error!("Failed to create MainWindow: {:?}", e);
                        return None;
                    }
                };
                let window_handle = main_window.as_weak();

    // Accounts model
    let accounts_model = Rc::new(VecModel::<AccountData>::default());
    main_window.set_accounts(ModelRc::from(accounts_model.clone()));

    // Models catalog model
    let models_model = Rc::new(VecModel::<ModelItemData>::default());
    main_window.set_models(ModelRc::from(models_model.clone()));

    // Traffic logs model
    let logs_model = Rc::new(VecModel::<LogEntryData>::default());
    main_window.set_log_entries(ModelRc::from(logs_model.clone()));

    // Initial state populate from config
    {
        let cfg = config_arc.read();
        let lang = Language::from_str_code(&cfg.language);
        apply_translations(&main_window, lang);

        main_window.set_proxy_running(initial_proxy_enabled);
        main_window.set_proxy_port(cfg.port as i32);
        main_window.set_proxy_host(cfg.host.clone().into());
        main_window.set_proxy_port_input(cfg.port.to_string().into());
        main_window.set_proxy_host_input(cfg.host.clone().into());
        main_window.set_setting_timeout_str(cfg.request_timeout_secs.to_string().into());
        main_window.set_setting_heartbeat_str(cfg.heartbeat_interval_secs.to_string().into());
        main_window.set_group_reasoning_clones(cfg.group_reasoning_clones);
        main_window.set_quota_show_hundredths(cfg.quota_show_hundredths);
        main_window.set_quota_view_mode(cfg.quota_view_mode.clone().into());
        main_window.set_hide_sidebar_brand(cfg.hide_sidebar_brand);
        main_window.set_show_logs_tab(cfg.show_logs_tab);
        main_window.set_show_stats_tab(cfg.show_stats_tab);
        main_window.set_show_connectors_tab(cfg.show_connectors_tab);
        main_window.set_default_reasoning_mode(cfg.default_reasoning_mode.clone().into());
        main_window.set_mcp_enabled(cfg.mcp_enabled);
        main_window.set_mcp_search_max_results(cfg.mcp_search_max_results as i32);
        main_window.set_standardized_error_handling(cfg.standardized_error_handling);
        main_window.set_hide_unavailable_models(cfg.hide_unavailable_models);
        main_window.set_thinking_off_to_low(cfg.thinking_off_to_low);
        main_window.set_show_experimental_models(cfg.show_experimental_models);
        main_window.set_dash_show_metrics(cfg.dash_show_metrics);
        main_window.set_dash_show_claude_quota(cfg.dash_show_claude_quota);
        main_window.set_dash_show_gemini_quota(cfg.dash_show_gemini_quota);
        main_window.set_dash_show_nearest_reset(cfg.dash_show_nearest_reset);
        main_window.set_enable_billing_emulation(cfg.enable_billing_emulation);
        main_window.set_cadence_jitter_percent(cfg.cadence_jitter_percent as i32);
        main_window.set_setting_check_updates(cfg.check_updates_startup);
        main_window.set_setting_clear_logs_exit(cfg.clear_logs_on_exit);
        main_window.set_quota_protection_threshold(cfg.quota_protection_threshold as i32);
        main_window.set_stealth_lock_prod(cfg.lock_production_endpoints);
        main_window.set_stealth_cooldown_429(cfg.cooldown_on_429);
        main_window.set_stealth_cooldown_duration(cfg.cooldown_duration_secs as i32);
        main_window.set_stealth_spoof_platform(cfg.spoof_platform.clone().into());
        main_window.set_stealth_spoof_ide_version(cfg.spoof_ide_version.clone().into());
        main_window.set_stealth_auto_rotate_fp(cfg.auto_rotate_fp_on_limit);
        main_window.set_stealth_cooldown_jitter_pct(cfg.cooldown_jitter_percent as i32);
        main_window.set_stealth_max_concurrent_per_account(cfg.max_concurrent_per_account as i32);
        main_window.set_stealth_request_pacing_ms(cfg.request_pacing_ms as i32);
        main_window.set_stealth_tls_profile(cfg.spoof_tls_profile.clone().into());
        main_window.set_stealth_sanitize_client_markers(cfg.spoof_sanitize_client_markers);
        main_window.set_stealth_spoof_arch(cfg.spoof_arch.clone().into());
        main_window.set_stealth_waf_fold_retry(cfg.waf_429_fold_retry);
        main_window.set_spoofing_unlocked(cfg.spoofing_unlocked);
        main_window.set_stealth_anthropic_beta(cfg.spoof_anthropic_beta);
        main_window.set_stealth_claude_max_tokens(cfg.spoof_claude_max_tokens as i32);
        main_window.set_stealth_session_id_fnv(cfg.spoof_session_id_fnv);
        main_window.set_stealth_thinking_signature(cfg.spoof_thinking_signature);
        main_window.set_active_account_refresh_mins(cfg.active_account_refresh_mins as i32);
        main_window.set_pool_account_refresh_mins(cfg.pool_account_refresh_mins as i32);
        main_window.set_setting_minimize_tray(cfg.minimize_to_tray);
        main_window.set_setting_autostart(cfg.autostart);
        main_window.set_setting_auto_start_proxy(cfg.auto_start_proxy);
        if cfg.autostart {
            let _ = set_autostart(true);
        }
        main_window.set_setting_portable_mode(cfg.portable_mode);
        main_window.set_routing_strategy_index(cfg.routing_strategy.to_index());
        main_window.set_cache_affinity_mode_index(cfg.cache_affinity_mode.to_index());
        main_window.set_failover_on_429(cfg.failover_on_429);
        main_window.set_logging_enabled(cfg.log_enabled);
        main_window.set_max_log_capacity(cfg.max_log_entries as i32);
        main_window.set_master_api_key(cfg.master_api_key.clone().into());

        let (f_path, f_size) = AppConfig::config_folder_info();
        main_window.set_config_folder_path(f_path.to_string_lossy().to_string().into());
        let size_mb = (f_size as f64) / (1024.0 * 1024.0);
        let size_display = if size_mb < 0.1 {
            format!("{} KB", f_size.div_ceil(1024))
        } else {
            format!("{:.1} MB", size_mb)
        };
        main_window.set_config_folder_size(size_display.into());

        let is_ru = cfg.language.eq_ignore_ascii_case("ru");
        let is_zh = cfg.language.eq_ignore_ascii_case("zh");

        for acc in &cfg.accounts {
            accounts_model.push(AccountData {
                id: acc.id.clone().into(),
                name: acc.name.clone().into(),
                provider: acc.provider.clone().into(),
                base_url: acc.base_url.clone().into(),
                api_key_masked: if acc.api_key.is_empty() {
                    "No key".into()
                } else {
                    "••••••••".into()
                },
                fingerprint: acc.fingerprint.clone().into(),
                tier: acc.tier.clone().into(),
                quota_used: acc.quota_used as i32,
                quota_limit: acc.quota_limit as i32,
                quota_percent: acc.claude_percent,
                quota_reset: AppConfig::localize_reset_str(&acc.claude_reset, is_ru, is_zh)
                    .into(),
                claude_percent: acc.claude_percent,
                claude_pct_text: cfg.format_percent_num(acc.claude_percent as f64).into(),
                claude_reset: AppConfig::localize_reset_str(
                    &acc.claude_reset,
                    is_ru,
                    is_zh,
                )
                .into(),
                claude_weekly_percent: acc.claude_weekly_percent,
                claude_weekly_pct_text: cfg.format_percent_num(acc.claude_weekly_percent as f64).into(),
                claude_weekly_reset: AppConfig::localize_reset_str(
                    &acc.claude_weekly_reset,
                    is_ru,
                    is_zh,
                )
                .into(),
                gemini_percent: acc.gemini_percent,
                gemini_pct_text: cfg.format_percent_num(acc.gemini_percent as f64).into(),
                gemini_reset: AppConfig::localize_reset_str(&acc.gemini_reset, is_ru, is_zh).into(),
                gemini_weekly_percent: acc.gemini_weekly_percent,
                gemini_weekly_pct_text: cfg.format_percent_num(acc.gemini_weekly_percent as f64).into(),
                gemini_weekly_reset: AppConfig::localize_reset_str(
                    &acc.gemini_weekly_reset,
                    is_ru,
                    is_zh,
                )
                .into(),
                status: acc.status.clone().into(),
                is_active: acc.is_active,
                error_message: acc.error_message.clone().unwrap_or_default().into(),
                is_updating: false,
                update_status_text: "".into(),
                added_at_text: format_elapsed_time(
                    acc.added_at.unwrap_or(0),
                    Language::from_str_code(&cfg.language),
                )
                .into(),
                proxy_url: acc.proxy_url.clone().unwrap_or_default().into(),
            });
        }

        for m in get_display_models(&cfg) {
            models_model.push(m);
        }

        let (nearest_cl_time, nearest_cl_acc) = cfg.nearest_reset_details(true, false);
        let (nearest_gm_time, nearest_gm_acc) = cfg.nearest_reset_details(false, false);
        let (pool_act, pool_exh, pool_dis) = cfg.pool_status_counts();
        main_window.set_global_claude_percent(cfg.aggregate_claude_percent());
        main_window.set_global_claude_label(cfg.format_claude_quota().into());
        main_window.set_global_claude_reset(nearest_cl_time.into());
        main_window.set_dash_nearest_claude_account(nearest_cl_acc.into());
        main_window.set_global_claude_weekly_percent(cfg.aggregate_claude_weekly_percent());
        main_window.set_global_claude_weekly_label(cfg.format_claude_weekly_quota().into());
        main_window.set_global_claude_weekly_reset(cfg.nearest_claude_weekly_reset().into());
        main_window.set_global_gemini_percent(cfg.aggregate_gemini_percent());
        main_window.set_global_gemini_label(cfg.format_gemini_quota().into());
        main_window.set_global_gemini_reset(nearest_gm_time.into());
        main_window.set_dash_nearest_gemini_account(nearest_gm_acc.into());
        main_window.set_global_gemini_weekly_percent(cfg.aggregate_gemini_weekly_percent());
        main_window.set_global_gemini_weekly_label(cfg.format_gemini_weekly_quota().into());
        main_window.set_global_gemini_weekly_reset(cfg.nearest_gemini_weekly_reset().into());
        main_window.set_dash_pool_summary(
            format!("{} active | {} disabled", pool_act + pool_exh, pool_dis).into(),
        );
        main_window
            .set_healthy_accounts_count(cfg.accounts.iter().filter(|a| a.is_active).count() as i32);
        main_window.set_app_memory(get_process_memory_string().into());
    }

    // Toggle model callback
    let c_mod = Arc::clone(&config_arc);
    let v_mod = Arc::clone(&cfg_version);
    let h_mod = window_handle.clone();
    main_window.on_toggle_model(move |id_slint| {
        let id_str = id_slint.to_string();
        {
            let mut cfg = c_mod.write();
            if let Some(item) = cfg.models.iter_mut().find(|m| m.id == id_str) {
                item.is_enabled = !item.is_enabled;
            }
            let _ = cfg.save();
            amr::connectors::sync_all_enabled(&cfg);
            if let Some(h) = h_mod.upgrade() {
                refresh_connectors_ui(&h, &cfg);
            }
        }
        v_mod.fetch_add(1, Ordering::SeqCst);
    });

    // Toggle reasoning clones grouping callback
    let c_grp = Arc::clone(&config_arc);
    let v_grp = Arc::clone(&cfg_version);
    let h_grp = window_handle.clone();
    let m_grp = models_model.clone();
    main_window.on_toggle_reasoning_clones_grouping(move || {
        let next_val = {
            let mut cfg = c_grp.write();
            cfg.group_reasoning_clones = !cfg.group_reasoning_clones;
            cfg.rebuild_models_from_accounts();
            let _ = cfg.save();
            cfg.group_reasoning_clones
        };
        if let Some(h) = h_grp.upgrade() {
            h.set_group_reasoning_clones(next_val);
            let cfg = c_grp.read();
            m_grp.set_vec(get_display_models(&cfg));
        }
        v_grp.fetch_add(1, Ordering::SeqCst);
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

    let s_log_toggle = Arc::clone(&stats_arc);
    let c_log_toggle = Arc::clone(&config_arc);
    let h_log_toggle = window_handle.clone();
    main_window.on_toggle_logging(move || {
        let cur = s_log_toggle.logging_enabled.load(Ordering::Relaxed);
        let next = !cur;
        s_log_toggle.logging_enabled.store(next, Ordering::Relaxed);
        {
            let mut cfg = c_log_toggle.write();
            cfg.log_enabled = next;
            let _ = cfg.save();
        }
        if let Some(h) = h_log_toggle.upgrade() {
            h.set_logging_enabled(next);
        }
    });

    let s_max_logs = Arc::clone(&stats_arc);
    let c_max_logs = Arc::clone(&config_arc);
    let h_max_logs = window_handle.clone();
    main_window.on_set_max_logs(move |count| {
        let cnt = count as usize;
        s_max_logs.max_log_capacity.store(cnt, Ordering::Relaxed);
        {
            let mut cfg = c_max_logs.write();
            cfg.max_log_entries = cnt;
            let _ = cfg.save();
        }
        if let Some(h) = h_max_logs.upgrade() {
            h.set_max_log_capacity(count);
        }
    });

    // Add account manually callback
    let c_add = Arc::clone(&config_arc);
    let v_add = Arc::clone(&cfg_version);
    let h_add = window_handle.clone();
    let s_add = Arc::clone(&shared_app_state);
    main_window.on_add_account(move || {
        if let Some(h) = h_add.upgrade() {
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

            h.set_new_acc_token("".into());
            h.set_new_acc_proxy("".into());

            let c_clone = Arc::clone(&c_add);
            let v_clone = Arc::clone(&v_add);
            let state_add = Arc::clone(&s_add);

            tokio::spawn(async move {
                let new_id = format!("acc-{}", uuid::Uuid::new_v4().simple());
                let (ua, tls_prof) = {
                    let cfg = c_clone.read();
                    (configured_ua_for_config(&cfg), cfg.spoof_tls_profile.clone())
                };
                let profile_idx = amr::proxy::server::resolve_tls_profile_idx(&tls_prof, &new_id);
                let http_client = amr::proxy::server::build_gfe_wreq_client(
                    profile_idx,
                    proxy_opt.as_deref(),
                )
                .unwrap_or_default();
                let mut access_token = token.clone();
                let mut refresh_token_opt = None;

                if token.starts_with("1//") {
                    refresh_token_opt = Some(token.clone());
                    if let Ok(tok_res) =
                        antigravity::refresh_token_with_ua(&http_client, &token, Some(&ua)).await
                    {
                        access_token = tok_res.access_token;
                        if tok_res.refresh_token.is_some() {
                            refresh_token_opt = tok_res.refresh_token;
                        }
                    }
                }

                let email = match antigravity::fetch_user_info_with_ua(
                    &http_client,
                    &access_token,
                    Some(&ua),
                )
                .await
                {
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

                let (project_id, tier) = antigravity::fetch_project_and_tier_with_ua(
                    &http_client,
                    &access_token,
                    Some(&ua),
                )
                .await;

                let (acc_models, _fetched_models, quota_used, quota_limit, quota_reset, detailed_quota) =
                    match antigravity::fetch_account_models_and_quota_with_ua(
                        &http_client,
                        &access_token,
                        project_id.as_deref(),
                        Some(&ua),
                    )
                    .await
                    {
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
                    &tier,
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
                    claude_weekly_percent: detailed_quota.claude_weekly_percent,
                    claude_weekly_reset: detailed_quota.claude_weekly_reset,
                    gemini_percent: detailed_quota.gemini_percent,
                    gemini_reset: detailed_quota.gemini_reset,
                    gemini_weekly_percent: detailed_quota.gemini_weekly_percent,
                    gemini_weekly_reset: detailed_quota.gemini_weekly_reset,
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
                };

                let new_acc_id = new_acc.id.clone();
                {
                    let mut cfg = c_clone.write();
                    cfg.accounts.push(new_acc);
                    cfg.rebuild_models_from_accounts();
                    let _ = cfg.save();
                }

                v_clone.fetch_add(1, Ordering::SeqCst);
                let _ = amr::proxy::server::run_account_health_check(&state_add, &new_acc_id).await;
            });
        }
    });

    // Add account via Browser OAuth
    let port_oauth = config_arc.read().port;
    main_window.on_add_account_browser_oauth(move || {
        let auth_url = antigravity::get_oauth_authorization_url(port_oauth);
        log::info!("Opening Google OAuth in browser: {}", auth_url);
        open_in_system(&auth_url);
    });

    // Shared update states for account interactive feedback: id -> (is_updating, status_text)
    let account_update_states = Arc::new(parking_lot::RwLock::new(std::collections::HashMap::<
        String,
        (bool, String),
    >::new()));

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
                if health.0 {
                    {
                        let mut cfg = c_clone.write();
                        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == id_str) {
                            acc.is_active = true;
                            acc.status = "ACTIVE".to_string();
                            acc.error_message = None;
                        }
                        cfg.rebuild_models_from_accounts();
                    }
                    AppConfig::save_in_background(&c_clone);
                    state_clone.balancer.reset_health(&id_str);
                }

                let current_lang = Language::from_str_code(&c_clone.read().language);
                let result_str = if health.0 {
                    match current_lang {
                        Language::Ru => "Включён",
                        Language::Zh => "已启用",
                        Language::Uk => "Увімкнено",
                        Language::De => "Aktiv",
                        Language::Fr => "Activé",
                        Language::Es => "Activo",
                        Language::Pt => "Ativo",
                        Language::En => "Enabled",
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
            Language::En => "Updating...",
        };
        states_ref.write().insert(id_str.clone(), (true, updating_lbl.to_string()));
        v_ref.fetch_add(1, Ordering::SeqCst);

        tokio::spawn(async move {
            let (sync_ok, health) = tokio::join!(
                sync_account_quota_and_models(&state_clone, &id_str, true, true),
                amr::proxy::server::run_account_health_check(&state_clone, &id_str)
            );
            let success = sync_ok && health.0;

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
                let available_models_count = cfg
                    .models
                    .iter()
                    .filter(|m| m.is_enabled && !m.is_unavailable())
                    .count();
                h.set_info_account_models(
                    format!("{} {}", available_models_count, t.lbl_upstream_models_suffix).into(),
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

                // A banned/disabled account cannot serve any model: report `0 / N`
                // instead of the cached per-model "healthy" flags.
                let account_servable = acc.is_active && acc.status != "ERROR";
                let active_models_count = if account_servable {
                    acc.available_models
                        .iter()
                        .filter(|m| !m.disabled && m.remaining_fraction > 0.0)
                        .count()
                } else {
                    0
                };
                let total_models_count = acc.available_models.len();
                h.set_info_account_models_summary(
                    format!("{} / {} models active & healthy", active_models_count, total_models_count).into(),
                );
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

    // Master API Key Callbacks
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
        let mut cfg = config_arc.write();
        if amr::connectors::migrate_legacy_connector_ids(&mut cfg) {
            let _ = cfg.save();
        }
        amr::connectors::sync_all_enabled(&cfg);
        refresh_connectors_ui(&main_window, &cfg);
    }

    let c_conn_toggle = Arc::clone(&config_arc);
    let h_conn_toggle = window_handle.clone();
    main_window.on_toggle_connector(move |id_slint, enable| {
        let id = id_slint.to_string();
        let mut cfg = c_conn_toggle.write();
        if enable {
            if !cfg.enabled_connectors.contains(&id) {
                cfg.enabled_connectors.push(id.clone());
            }
            let _ = amr::connectors::sync_connector(&id, &cfg, true);
        } else {
            cfg.enabled_connectors.retain(|x| x != &id);
            let _ = amr::connectors::sync_connector(&id, &cfg, false);
        }
        let _ = cfg.save();
        if let Some(h) = h_conn_toggle.upgrade() {
            refresh_connectors_ui(&h, &cfg);
        }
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
            &uuid::Uuid::new_v4().simple().to_string()[..16]
        );
        let lang = {
            let mut cfg = c_regen.write();
            cfg.master_api_key = new_key.clone();
            let _ = cfg.save();
            amr::connectors::sync_all_enabled(&cfg);
            cfg.language.clone()
        };
        if let Some(h) = h_regen.upgrade() {
            let t = amr::i18n::get_translations(amr::i18n::Language::from_str_code(&lang));
            h.set_master_api_key(new_key.into());
            h.set_master_key_status_text(t.lbl_updated.into());
            let cfg = c_regen.read();
            refresh_connectors_ui(&h, &cfg);
        }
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

        let lang_code = c_gh_lang.read().language.clone();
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
                                let lang_code = c_startup.read().language.clone();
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

    // Delete account callback
    let c_del = Arc::clone(&config_arc);
    let v_del = Arc::clone(&cfg_version);
    main_window.on_delete_account(move |id_slint| {
        let id_str = id_slint.to_string();
        {
            let mut cfg = c_del.write();
            cfg.accounts.retain(|a| a.id != id_str);
            cfg.rebuild_models_from_accounts();
        }
        AppConfig::save_in_background(&c_del);
        v_del.fetch_add(1, Ordering::SeqCst);
    });

    // Open Model Diagnostics Dialog callback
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
                    breakdown_lines.push(format!("{}: {}", acc_label, t.lbl_stage_quarantine));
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

            let fetch_ok = !fetch_res.contains("Failed to fetch") && !fetch_res.contains("Security error");
            let search_ok = !search_res.contains("Search failed") && !search_res.is_empty();

            let summary = if search_ok && fetch_ok {
                format!("Success (Search & Fetch active • {} ms)", elapsed)
            } else if search_ok {
                format!("Search OK, Fetch failed ({} ms)", elapsed)
            } else if fetch_ok {
                format!("Fetch OK, Search failed ({} ms)", elapsed)
            } else {
                format!("Failed ({} ms)", elapsed)
            };

            let _ = slint::invoke_from_event_loop(move || {
                if let Some(h) = h_inner.upgrade() {
                    h.set_mcp_is_testing(false);
                    h.set_mcp_test_status("Test MCP Tools".into());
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

    let c_port = Arc::clone(&config_arc);
    let h_port = window_handle.clone();
    main_window.on_toggle_portable_mode(move || {
        let next_val = {
            let mut cfg = c_port.write();
            cfg.portable_mode = !cfg.portable_mode;
            let _ = cfg.save();
            cfg.portable_mode
        };
        if let Some(h) = h_port.upgrade() {
            h.set_setting_portable_mode(next_val);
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

    let c_clx = Arc::clone(&config_arc);
    let h_clx = window_handle.clone();
    main_window.on_toggle_clear_logs_exit(move || {
        let next_val = {
            let mut cfg = c_clx.write();
            cfg.clear_logs_on_exit = !cfg.clear_logs_on_exit;
            let _ = cfg.save();
            cfg.clear_logs_on_exit
        };
        if let Some(h) = h_clx.upgrade() {
            h.set_setting_clear_logs_exit(next_val);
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
            refresh_connectors_ui(&h, &cfg_snapshot);
        }
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&cfg_snapshot);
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
            refresh_connectors_ui(&h, &cfg_snapshot);
        }
        tokio::task::spawn_blocking(move || {
            amr::connectors::sync_all_enabled(&cfg_snapshot);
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
            h.set_stat_success_rate("100%".into());
            h.set_stat_success_pct(100);
            h.set_stat_error_count("0".into());
            h.set_stat_error_pct(0);
            h.set_stat_max_latency("0 ms".into());
            h.set_stat_prompt_pct(0);
            h.set_stat_comp_pct(0);
            h.set_stat_think_pct(0);
            h.set_stat_claude_pct(0);
            h.set_stat_gemini_pct(0);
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
            let mut cfg = c_ptim.write();
            cfg.request_timeout_secs = t;
            let _ = cfg.save();
        }
    });

    let c_phb = Arc::clone(&config_arc);
    main_window.on_set_proxy_heartbeat_str(move |s| {
        if let Ok(hb) = s.to_string().trim().parse::<u64>() {
            let mut cfg = c_phb.write();
            cfg.heartbeat_interval_secs = hb;
            let _ = cfg.save();
        }
    });

    let c_qpt = Arc::clone(&config_arc);
    let h_qpt = window_handle.clone();
    main_window.on_set_quota_protection_threshold(move |val| {
        {
            let mut cfg = c_qpt.write();
            cfg.quota_protection_threshold = val as u8;
            let _ = cfg.save();
        }
        if let Some(h) = h_qpt.upgrade() {
            h.set_quota_protection_threshold(val);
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
        let clamped = (val.max(0) as u32).min(16);
        {
            let mut cfg = c_smc.write();
            cfg.max_concurrent_per_account = clamped;
            let _ = cfg.save();
        }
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
            amr::proxy::server::headers::set_spoof_anthropic_beta_enabled(cfg.spoof_anthropic_beta);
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
        let clamped = (val.max(1024) as u32).min(128000);
        {
            let mut cfg = c_scmt.write();
            cfg.spoof_claude_max_tokens = clamped;
            amr::proxy::antigravity::set_spoof_claude_max_tokens(clamped);
            let _ = cfg.save();
        }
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

    // Periodic UI stats and state updater timer
    let timer = slint::Timer::default();
    let s_timer = Arc::clone(&stats_arc);
    let c_timer = Arc::clone(&config_arc);
    let b_timer = Arc::clone(&balancer_arc);
    let v_timer = Arc::clone(&cfg_version);
    let states_timer = Arc::clone(&account_update_states);
    let p_running_timer = Arc::clone(&proxy_running);
    let mut last_seen_version: u64 = 0;
    let mut last_stats_key: Option<(i32, u64, u64, u64)> = None;
    let w_timer = window_handle.clone();

    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            if let Some(w) = w_timer.upgrade() {
                w.set_proxy_running(p_running_timer.load(Ordering::SeqCst));
                let range_idx = w.get_stat_time_range_index();
                let (all_reqs, all_toks, _) = s_timer.get_metrics();
                let all_think = s_timer.thinking_tokens.load(Ordering::Relaxed);
                let stats_key = (range_idx, all_reqs, all_toks, all_think);
                if last_stats_key != Some(stats_key) {
                    last_stats_key = Some(stats_key);
                    let (_, _, _, balancer_hit_rate, _) = b_timer.get_metrics();
                    let rs = s_timer.get_stats_for_range(range_idx, balancer_hit_rate);
                    w.set_total_requests(amr::proxy::stats::format_with_commas(all_reqs).into());
                    w.set_total_tokens(amr::proxy::stats::format_with_commas(rs.total_tokens).into());
                    w.set_avg_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.avg_latency_ms)).into());
                    w.set_app_memory(get_process_memory_string().into());

                // Detailed stats for selected time range
                let prompt_tok = rs.prompt_tokens;
                let comp_tok = rs.completion_tokens;
                let think_tok = rs.thinking_tokens;
                let reqs = rs.total_requests;
                let succ = rs.successful_requests;
                let errs = rs.error_requests;

                w.set_stat_prompt_tokens(amr::proxy::stats::format_with_commas(prompt_tok).into());
                w.set_stat_completion_tokens(amr::proxy::stats::format_with_commas(comp_tok).into());
                w.set_stat_thinking_tokens(amr::proxy::stats::format_with_commas(think_tok).into());

                let total_tok = prompt_tok + comp_tok + think_tok;
                let (p_pct, c_pct, t_pct) = if total_tok > 0 {
                    let p = ((prompt_tok as f64 / total_tok as f64) * 100.0).round() as i32;
                    let c = ((comp_tok as f64 / total_tok as f64) * 100.0).round() as i32;
                    let t = if think_tok > 0 {
                        (100 - p - c).max(1)
                    } else {
                        0
                    };
                    (
                        if prompt_tok > 0 { p.max(1) } else { 0 },
                        if comp_tok > 0 { c.max(1) } else { 0 },
                        t,
                    )
                } else {
                    (0, 0, 0)
                };
                w.set_stat_prompt_pct(p_pct);
                w.set_stat_comp_pct(c_pct);
                w.set_stat_think_pct(t_pct);

                let (succ_pct, err_pct, succ_rate) = if reqs > 0 {
                    let s = (succ as f64 / reqs as f64) * 100.0;
                    let e = (errs as f64 / reqs as f64) * 100.0;
                    (s.round() as i32, e.round() as i32, format!("{:.1}%", s))
                } else {
                    (0, 0, "0%".to_string())
                };
                w.set_stat_success_rate(succ_rate.into());
                w.set_stat_success_pct(succ_pct);
                w.set_stat_error_count(amr::proxy::stats::format_with_commas(errs).into());
                w.set_stat_error_pct(err_pct);
                w.set_stat_max_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.max_latency_ms)).into());

                w.set_stat_claude_pct(rs.claude_pct);
                w.set_stat_gemini_pct(rs.gemini_pct);

                w.set_stat_cache_hit_rate(format!("{:.1}%", rs.cache_hit_rate).into());
                w.set_stat_p50_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.p50_latency_ms)).into());
                w.set_stat_p95_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.p95_latency_ms)).into());
                w.set_stat_p99_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.p99_latency_ms)).into());

                // MCP & Dynamic Catalog Metrics
                w.set_stat_mcp_total(s_timer.mcp_total_calls.load(Ordering::Relaxed).to_string().into());
                w.set_stat_mcp_search(s_timer.mcp_search_calls.load(Ordering::Relaxed).to_string().into());
                w.set_stat_mcp_fetch(s_timer.mcp_fetch_calls.load(Ordering::Relaxed).to_string().into());
                w.set_stat_catalog_refreshes(s_timer.catalog_refreshes.load(Ordering::Relaxed).to_string().into());
                }

                // Sync accounts & models if changed
                let current_version = v_timer.load(Ordering::Relaxed);
                let accounts_len = c_timer.read().accounts.len();
                if current_version != last_seen_version
                    || accounts_len != accounts_model.row_count()
                {
                    last_seen_version = current_version;
                    let cfg = c_timer.read();

                    let is_ru = cfg.language.eq_ignore_ascii_case("ru");
                    let is_zh = cfg.language.eq_ignore_ascii_case("zh");

                    let new_acc_data: Vec<AccountData> = cfg
                        .accounts
                        .iter()
                        .map(|acc| AccountData {
                            id: acc.id.clone().into(),
                            name: acc.name.clone().into(),
                            provider: acc.provider.clone().into(),
                            base_url: acc.base_url.clone().into(),
                            api_key_masked: if acc.api_key.is_empty() {
                                "No key".into()
                            } else {
                                "••••••••".into()
                            },
                            fingerprint: acc.fingerprint.clone().into(),
                            tier: acc.tier.clone().into(),
                            quota_used: acc.quota_used as i32,
                            quota_limit: acc.quota_limit as i32,
                            quota_percent: acc.claude_percent,
                            quota_reset: AppConfig::localize_reset_str(
                                &acc.claude_reset,
                                is_ru,
                                is_zh,
                            )
                            .into(),
                            claude_percent: acc.claude_percent,
                            claude_pct_text: cfg.format_percent_num(acc.claude_percent as f64).into(),
                            claude_reset: AppConfig::localize_reset_str(
                                &acc.claude_reset,
                                is_ru,
                                is_zh,
                            )
                            .into(),
                            claude_weekly_percent: acc.claude_weekly_percent,
                            claude_weekly_pct_text: cfg.format_percent_num(acc.claude_weekly_percent as f64).into(),
                            claude_weekly_reset: AppConfig::localize_reset_str(
                                &acc.claude_weekly_reset,
                                is_ru,
                                is_zh,
                            )
                            .into(),
                            gemini_percent: acc.gemini_percent,
                            gemini_pct_text: cfg.format_percent_num(acc.gemini_percent as f64).into(),
                            gemini_reset: AppConfig::localize_reset_str(
                                &acc.gemini_reset,
                                is_ru,
                                is_zh,
                            )
                            .into(),
                            gemini_weekly_percent: acc.gemini_weekly_percent,
                            gemini_weekly_pct_text: cfg.format_percent_num(acc.gemini_weekly_percent as f64).into(),
                            gemini_weekly_reset: AppConfig::localize_reset_str(
                                &acc.gemini_weekly_reset,
                                is_ru,
                                is_zh,
                            )
                            .into(),
                            status: acc.status.clone().into(),
                            is_active: acc.is_active,
                            error_message: acc.error_message.clone().unwrap_or_default().into(),
                            is_updating: false,
                            update_status_text: "".into(),
                            added_at_text: format_elapsed_time(
                                acc.added_at.unwrap_or(0),
                                Language::from_str_code(&cfg.language),
                            )
                            .into(),
                            proxy_url: acc.proxy_url.clone().unwrap_or_default().into(),
                        })
                        .collect();

                    if accounts_len != accounts_model.row_count() {
                        let cur_states = states_timer.read();
                        let mut final_accs = new_acc_data;
                        for row in &mut final_accs {
                            if let Some((is_updating, status_text)) =
                                cur_states.get(row.id.as_str())
                            {
                                row.is_updating = *is_updating;
                                row.update_status_text = status_text.clone().into();
                            }
                        }
                        accounts_model.set_vec(final_accs);
                    } else {
                        let cur_states = states_timer.read();
                        for (idx, item) in new_acc_data.into_iter().enumerate() {
                            let mut row = item;
                            if let Some((is_updating, status_text)) =
                                cur_states.get(row.id.as_str())
                            {
                                row.is_updating = *is_updating;
                                row.update_status_text = status_text.clone().into();
                            }
                            accounts_model.set_row_data(idx, row);
                        }
                    }

                    models_model.set_vec(get_display_models(&cfg));
                    refresh_connectors_ui(&w, &cfg);
                    let cfg_for_sync = cfg.clone();

                    let (nearest_cl_time, nearest_cl_acc) = cfg.nearest_reset_details(true, false);
                    let (nearest_gm_time, nearest_gm_acc) = cfg.nearest_reset_details(false, false);
                    let (pool_act, pool_exh, pool_dis) = cfg.pool_status_counts();
                    w.set_global_claude_percent(cfg.aggregate_claude_percent());
                    w.set_global_claude_label(cfg.format_claude_quota().into());
                    w.set_global_claude_reset(nearest_cl_time.into());
                    w.set_dash_nearest_claude_account(nearest_cl_acc.into());
                    w.set_global_claude_weekly_percent(cfg.aggregate_claude_weekly_percent());
                    w.set_global_claude_weekly_label(cfg.format_claude_weekly_quota().into());
                    w.set_global_claude_weekly_reset(cfg.nearest_claude_weekly_reset().into());
                    w.set_global_gemini_percent(cfg.aggregate_gemini_percent());
                    w.set_global_gemini_label(cfg.format_gemini_quota().into());
                    w.set_global_gemini_reset(nearest_gm_time.into());
                    w.set_dash_nearest_gemini_account(nearest_gm_acc.into());
                    w.set_global_gemini_weekly_percent(cfg.aggregate_gemini_weekly_percent());
                    w.set_global_gemini_weekly_label(cfg.format_gemini_weekly_quota().into());
                    w.set_global_gemini_weekly_reset(cfg.nearest_gemini_weekly_reset().into());
                    w.set_dash_pool_summary(
                        format!("{} active | {} disabled", pool_act + pool_exh, pool_dis).into(),
                    );
                    w.set_healthy_accounts_count(
                        cfg.accounts.iter().filter(|a| a.is_active).count() as i32,
                    );
                    drop(cfg);
                    let w_conn_sync = w_timer.clone();
                    tokio::task::spawn_blocking(move || {
                        amr::connectors::sync_all_enabled(&cfg_for_sync);
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w_ui) = w_conn_sync.upgrade() {
                                refresh_connectors_ui(&w_ui, &cfg_for_sync);
                            }
                        });
                    });
                }

                // Real-time Adaptive Backoff Ladder & Auto-Heal status sync (only for active accounts)
                for idx in 0..accounts_model.row_count() {
                    if let Some(mut row) = accounts_model.row_data(idx) {
                        let cfg_status_opt: Option<(bool, String)> = {
                            let cfg = c_timer.read();
                            cfg.accounts
                                .iter()
                                .find(|a| a.id == row.id.as_str())
                                .map(|a| (a.is_active, a.status.clone()))
                        };
                        let Some((is_active, cfg_status)) = cfg_status_opt else {
                            continue;
                        };
                        let expected_status: slint::SharedString =
                            if !is_active || cfg_status == "ERROR" || cfg_status == "DISABLED" {
                                cfg_status.into()
                            } else {
                                let (h_stage, _f_count, rem_opt) =
                                    b_timer.get_health_status(row.id.as_str());
                                match h_stage {
                                    amr::proxy::balancer::HealthStage::Healthy => cfg_status.into(),
                                    amr::proxy::balancer::HealthStage::SoftPause => {
                                        format!("PAUSE ({}s)", rem_opt.unwrap_or(3)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Backoff => {
                                        format!("BACKOFF ({}s)", rem_opt.unwrap_or(15)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Cooldown => {
                                        format!("COOLDOWN ({}s)", rem_opt.unwrap_or(60)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Quarantine => {
                                        format!("QUARANTINE ({}s)", rem_opt.unwrap_or(300)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Probing => {
                                        "PROBING (1 TRY)".into()
                                    }
                                }
                            };
                        if row.status != expected_status {
                            row.status = expected_status;
                            accounts_model.set_row_data(idx, row);
                        }
                    }
                }

                // Real-time quarantine countdown in account info modal
                if w.get_show_account_info() {
                    let acc_id = w.get_info_account_id();
                    let health = b_timer.get_detailed_health(acc_id.as_str());
                    if let Some(rem) = health.remaining_secs {
                        w.set_info_account_health_remaining(format!("{}s", rem).into());
                        w.set_info_account_is_cooling(true);
                    } else if w.get_info_account_is_cooling() {
                        let cfg = c_timer.read();
                        let lang = Language::from_str_code(&cfg.language);
                        let t = get_translations(lang);
                        w.set_info_account_is_cooling(false);
                        w.set_info_account_health_remaining(t.lbl_modal_quarantine_active.into());
                        if health.stage == amr::proxy::balancer::HealthStage::Healthy {
                            w.set_info_account_health_stage(t.lbl_stage_healthy.into());
                            w.set_info_account_health_level(0);
                        }
                    }
                }

                let logs = s_timer.get_recent_logs();
                let newest_id = logs.first().map(|l| l.id.as_str()).unwrap_or("");
                let current_first_id = if logs_model.row_count() > 0 {
                    logs_model.row_data(0).map(|r| r.id.to_string()).unwrap_or_default()
                } else {
                    String::new()
                };
                if logs.len() != logs_model.row_count() || newest_id != current_first_id {
                    logs_model.set_vec(
                        logs.into_iter()
                            .map(|l| LogEntryData {
                                id: l.id.into(),
                                time: l.time.into(),
                                method: l.method.into(),
                                path: l.path.into(),
                                model: l.model.into(),
                                status: l.status as i32,
                                tokens: l.tokens as i32,
                                latency_ms: l.latency_ms as i32,
                            })
                            .collect::<Vec<_>>(),
                    );
                }
            }
        },
    );

    // Window manager close request (Super+Q, Alt+F4, Dock Quit) -> always quit cleanly
    let tray_close = Rc::clone(&tray_holder);
    main_window.window().on_close_requested(move || {
        *tray_close.borrow_mut() = None;
        let _ = slint::quit_event_loop();
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(350));
            std::process::exit(0);
        });
        slint::CloseRequestResponse::HideWindow
    });

    AMR_TIMER.with(|t| *t.borrow_mut() = Some(timer));
    Some(main_window)
            }));
        });
    }

    if !args.start_minimized {
        if let Some(w) = ensure_main_window().and_then(|wk| wk.upgrade()) {
            w.show()?;
        }
    } else {
        is_window_visible.store(false, Ordering::SeqCst);
    }

    slint::run_event_loop_until_quit()?;

    AMR_TIMER.with(|t| *t.borrow_mut() = None);
    AMR_WIN.with(|w| *w.borrow_mut() = None);
    AMR_WIN_FACTORY.with(|f| *f.borrow_mut() = None);

    *tray_holder.borrow_mut() = None;
    drop(single_instance_guard);
    let _ = stop_sender.send(true);
    if config_arc.read().clear_logs_on_exit {
        stats_arc.clear_logs();
    }
    Ok(())
}
