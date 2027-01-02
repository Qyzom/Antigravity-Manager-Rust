#![windows_subsystem = "windows"]

slint::include_modules!();

mod app;
mod instance;

use amr::autostart::set_autostart;
use amr::cli::CliArgs;
use amr::config::AppConfig;
use amr::i18n::{get_translations, Language};
use amr::proxy::server::AppState;
use amr::proxy::stats::ProxyStats;
use amr::sys_metrics::get_process_memory_string;
use amr::tray::{SystemTray, TrayAction};
use app::callbacks_accounts::register_account_callbacks;
use app::callbacks_proxy::register_proxy_callbacks;
use app::callbacks_settings::register_settings_callbacks;
use app::desktop::capture_and_save_screenshots;
#[cfg(target_os = "linux")]
use app::desktop::setup_linux_desktop_integration;
use app::i18n_bridge::apply_translations;
use app::server_runner::spawn_background_tasks;
use app::timers::setup_ui_timer;
use app::ui_helpers::*;
use clap::Parser;
use parking_lot::RwLock;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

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
            #[cfg(target_os = "linux")]
            if std::env::var_os("DESKTOP_STARTUP_ID").is_some() && gtk::init().is_ok() {
                gtk::gdk::notify_startup_complete();
            }
            log::info!("AMR is already running; signaled existing instance and exiting.");
            return Ok(());
        }
    };

    #[cfg(target_os = "linux")]
    std::thread::spawn(setup_linux_desktop_integration);

    if let Some(ref cfg_path) = args.config {
        AppConfig::set_custom_config_path(std::path::PathBuf::from(cfg_path));
    }

    let mut config = AppConfig::load()?;
    if let Some(port) = args.port {
        config.port = port;
    }
    if args.web_admin {
        config.web_admin_enabled = true;
    }

    let config_arc = Arc::new(RwLock::new(config));
    let stats_arc = Arc::new(ProxyStats::new());
    let balancer_arc = Arc::new(amr::proxy::balancer::LoadBalancer::new());
    let cfg_version = Arc::new(AtomicU64::new(1));
    let (stop_sender, stop_receiver) = watch::channel(false);
    let initial_proxy_enabled = config_arc.read().auto_start_proxy;
    let (proxy_enable_tx, proxy_enable_rx) = watch::channel(initial_proxy_enabled);
    let (proxy_reload_tx, proxy_reload_rx) = watch::channel(0u64);
    let proxy_running = Arc::new(AtomicBool::new(false));

    let shared_http_client =
        amr::proxy::server::build_gfe_wreq_client(usize::MAX, None).unwrap_or_default();

    let shared_app_state = Arc::new(AppState {
        config: Arc::clone(&config_arc),
        stats: Arc::clone(&stats_arc),
        balancer: Arc::clone(&balancer_arc),
        http_client: shared_http_client,
        cfg_version: Arc::clone(&cfg_version),
        proxy_clients: Arc::new(parking_lot::RwLock::new(HashMap::new())),
    });

    spawn_background_tasks(
        Arc::clone(&config_arc),
        Arc::clone(&balancer_arc),
        Arc::clone(&shared_app_state),
        Arc::clone(&proxy_running),
        stop_receiver,
        proxy_enable_rx,
        proxy_reload_rx,
    );

    #[cfg(not(windows))]
    {
        let start_minimized = args.start_minimized;
        std::env::set_var("SLINT_BACKEND", "winit");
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
        } else if args.start_minimized && std::env::var_os("DESKTOP_STARTUP_ID").is_some() {
            gtk::gdk::notify_startup_complete();
        }
    }

    type WindowFactory = Box<dyn Fn() -> Option<MainWindow>>;
    thread_local! {
        static AMR_WIN: std::cell::RefCell<Option<MainWindow>> = const { std::cell::RefCell::new(None) };
        static AMR_WIN_FACTORY: std::cell::RefCell<Option<WindowFactory>> = const { std::cell::RefCell::new(None) };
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
                            let is_showing = vis.load(Ordering::SeqCst)
                                && w.window()
                                    .with_winit_window(|win| {
                                        win.is_visible().unwrap_or(true)
                                            && !win.is_minimized().unwrap_or(false)
                                    })
                                    .unwrap_or(true);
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
        let shared_app_state = Arc::clone(&shared_app_state);
        let proxy_enable_tx = proxy_enable_tx.clone();
        let proxy_reload_tx = proxy_reload_tx.clone();
        let tray_holder = Rc::clone(&tray_holder);
        let is_window_visible = Arc::clone(&is_window_visible);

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

                let accounts_model = Rc::new(VecModel::<AccountData>::default());
                main_window.set_accounts(ModelRc::from(accounts_model.clone()));

                let models_model = Rc::new(VecModel::<ModelItemData>::default());
                main_window.set_models(ModelRc::from(models_model.clone()));

                let logs_model = Rc::new(VecModel::<LogEntryData>::default());
                main_window.set_log_entries(ModelRc::from(logs_model.clone()));

                populate_initial_window_state(
                    &main_window,
                    &config_arc.read(),
                    initial_proxy_enabled,
                    &accounts_model,
                    &models_model,
                );

                let account_update_states =
                    Arc::new(RwLock::new(HashMap::<String, (bool, String)>::new()));

                register_account_callbacks(
                    &main_window,
                    window_handle.clone(),
                    Arc::clone(&config_arc),
                    Arc::clone(&balancer_arc),
                    Arc::clone(&cfg_version),
                    Arc::clone(&shared_app_state),
                    Arc::clone(&account_update_states),
                    Rc::clone(&accounts_model),
                );
                register_proxy_callbacks(
                    &main_window,
                    window_handle.clone(),
                    Arc::clone(&config_arc),
                    Arc::clone(&stats_arc),
                    Arc::clone(&cfg_version),
                    Arc::clone(&shared_app_state),
                    Arc::clone(&proxy_running),
                    proxy_enable_tx.clone(),
                    proxy_reload_tx.clone(),
                    Rc::clone(&models_model),
                );
                register_settings_callbacks(
                    &main_window,
                    window_handle.clone(),
                    Arc::clone(&config_arc),
                    Arc::clone(&cfg_version),
                    Rc::clone(&tray_holder),
                    Rc::clone(&models_model),
                );

                let timer = setup_ui_timer(
                    window_handle,
                    Arc::clone(&stats_arc),
                    Arc::clone(&config_arc),
                    Arc::clone(&balancer_arc),
                    Arc::clone(&cfg_version),
                    account_update_states,
                    Arc::clone(&proxy_running),
                    accounts_model,
                    models_model,
                    logs_model,
                );

                let tray_close = Rc::clone(&tray_holder);
                let cfg_close = Arc::clone(&config_arc);
                let vis_close = Arc::clone(&is_window_visible);
                let w_close = main_window.as_weak();
                main_window.window().on_close_requested(move || {
                    if cfg_close.read().minimize_to_tray {
                        if let Some(w) = w_close.upgrade() {
                            hide_window_to_tray(&w);
                        }
                        vis_close.store(false, Ordering::SeqCst);
                        return slint::CloseRequestResponse::HideWindow;
                    }
                    *tray_close.borrow_mut() = None;
                    let _ = slint::quit_event_loop();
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
        let cfg_bg = Arc::clone(&config_arc);
        tokio::task::spawn_blocking(move || {
            let (migrated, snapshot) = {
                let mut cfg = cfg_bg.write();
                let mig = amr::connectors::migrate_legacy_connector_ids(&mut cfg);
                (mig, cfg.clone())
            };
            if migrated {
                AppConfig::save_in_background(&cfg_bg);
            }
            if snapshot.autostart {
                if let Err(err) = set_autostart(true) {
                    log::warn!("Failed to refresh AMR autostart: {err}");
                }
            }
            amr::connectors::sync_all_enabled(&snapshot);
        });
    }

    slint::run_event_loop_until_quit()?;

    AMR_TIMER.with(|t| *t.borrow_mut() = None);
    AMR_WIN.with(|w| *w.borrow_mut() = None);
    AMR_WIN_FACTORY.with(|f| *f.borrow_mut() = None);

    *tray_holder.borrow_mut() = None;
    drop(single_instance_guard);
    let _ = stop_sender.send(true);
    stats_arc.flush_sync();
    Ok(())
}

fn populate_initial_window_state(
    main_window: &MainWindow,
    cfg: &AppConfig,
    initial_proxy_enabled: bool,
    accounts_model: &Rc<VecModel<AccountData>>,
    models_model: &Rc<VecModel<ModelItemData>>,
) {
    let lang = Language::from_str_code(&cfg.language);
    apply_translations(main_window, lang);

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
    main_window.set_animate_ui_numbers(cfg.animate_ui_numbers);
    main_window.set_auto_quota_reserve_enabled(cfg.auto_quota_reserve_enabled);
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
    main_window.set_stealth_request_type_mode(cfg.request_type_mode.clone().into());
    main_window.set_stealth_sanitize_client_markers(cfg.spoof_sanitize_client_markers);
    main_window.set_stealth_spoof_arch(cfg.spoof_arch.clone().into());
    main_window.set_stealth_waf_fold_retry(cfg.waf_429_fold_retry);
    main_window.set_spoofing_unlocked(cfg.spoofing_unlocked);
    main_window.set_stealth_anthropic_beta(cfg.spoof_anthropic_beta);
    main_window.set_stealth_claude_max_tokens(cfg.spoof_claude_max_tokens as i32);
    main_window.set_stealth_session_id_fnv(cfg.spoof_session_id_fnv);
    main_window.set_stealth_prompt_prefix(cfg.spoof_prompt_prefix);
    main_window.set_stealth_thinking_signature(cfg.spoof_thinking_signature);
    main_window.set_stealth_strip_billing_markers(cfg.spoof_strip_billing_markers);
    main_window.set_stealth_sanitize_prompt_contents(cfg.spoof_sanitize_prompt_contents);
    main_window.set_stealth_sanitizer_replacement(cfg.spoof_sanitizer_replacement.clone().into());
    main_window.set_stealth_custom_sanitizer_markers(cfg.spoof_custom_sanitizer_markers.clone().into());
    main_window.set_stealth_hub_cl(cfg.spoof_hub_cl.clone().into());
    main_window.set_stealth_datacollection_opt_in(cfg.spoof_datacollection_opt_in);
    main_window.set_stealth_custom_user_agent(cfg.spoof_custom_user_agent.clone().into());
    main_window.set_stealth_inject_official_labels(cfg.spoof_inject_official_labels);
    main_window.set_stealth_sanitize_tool_schemas(cfg.spoof_sanitize_tool_schemas);
    main_window.set_stealth_max_images_per_request(cfg.spoof_max_images_per_request as i32);
    main_window.set_active_account_refresh_mins(cfg.active_account_refresh_mins as i32);
    main_window.set_pool_account_refresh_mins(cfg.pool_account_refresh_mins as i32);
    main_window.set_setting_minimize_tray(cfg.minimize_to_tray);
    main_window.set_setting_autostart(cfg.autostart);
    main_window.set_setting_auto_start_proxy(cfg.auto_start_proxy);
    main_window.set_setting_notify_on_errors(cfg.notify_on_errors);
    main_window.set_setting_notify_on_updates(cfg.notify_on_updates);
    main_window.set_setting_notify_on_low_quota(cfg.notify_on_low_quota);
    main_window.set_notify_quota_threshold(cfg.notify_quota_threshold as i32);
    main_window.set_notify_quota_scope(cfg.notify_quota_scope.clone().into());
    main_window.set_max_concurrent_per_account(cfg.max_concurrent_per_account as i32);
    main_window.set_request_type_mode(cfg.request_type_mode.clone().into());
    if cfg.autostart {
        if let Err(err) = set_autostart(true) {
            log::warn!("Failed to refresh AMR autostart: {err}");
        }
    }
    main_window.set_setting_portable_mode(cfg.portable_mode);
    main_window.set_routing_strategy_index(cfg.routing_strategy.to_index());
    main_window.set_cache_affinity_mode_index(cfg.cache_affinity_mode.to_index());
    main_window.set_failover_on_429(cfg.failover_on_429);
    main_window.set_max_log_capacity(cfg.max_log_entries as i32);
    main_window.set_master_api_key(cfg.master_api_key.clone().into());

    let (f_path, f_size) = AppConfig::config_folder_info_for(cfg.portable_mode);
    main_window.set_config_folder_path(f_path.to_string_lossy().to_string().into());
    let size_mb = (f_size as f64) / (1024.0 * 1024.0);
    let size_display = if size_mb < 0.1 {
        format!("{} KB", f_size.div_ceil(1024))
    } else {
        format!("{:.1} MB", size_mb)
    };
    main_window.set_config_folder_size(size_display.into());

    accounts_model.set_vec(build_account_data_list(cfg));
    models_model.set_vec(get_display_models(cfg));
    sync_dashboard_quota_summary(main_window, cfg);
    main_window.set_app_memory(get_process_memory_string().into());
}
