use amr::config::AppConfig;
use amr::proxy::balancer::LoadBalancer;
use amr::proxy::server::{create_oauth_callback_router, create_proxy_router, AppState};
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

use super::ui_helpers::sync_account_quota_and_models;

pub fn spawn_background_tasks(
    config_arc: Arc<RwLock<AppConfig>>,
    balancer_arc: Arc<LoadBalancer>,
    shared_app_state: Arc<AppState>,
    proxy_running: Arc<AtomicBool>,
    stop_receiver: watch::Receiver<bool>,
    mut proxy_enable_rx: watch::Receiver<bool>,
    mut proxy_reload_rx: watch::Receiver<u64>,
) {
    // 1. Proxy server listener loop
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

            let proxy_enabled = *proxy_enable_rx.borrow_and_update();

            let (host, port) = {
                let cfg = s_cfg.read();
                (if proxy_enabled { cfg.host.clone() } else { "127.0.0.1".to_string() }, cfg.port)
            };
            let addr = format!("{}:{}", host, port);
            log::info!("Starting AMR core server on http://{}", addr);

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
                    p_running_srv.store(proxy_enabled, Ordering::SeqCst);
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
                        _ = proxy_reload_rx.changed() => continue,
                        _ = s_stop_rx.changed() => break,
                    }
                }
            };

            let app = if proxy_enabled {
                create_proxy_router(state.clone())
            } else {
                create_oauth_callback_router(state.clone())
            };
            let server = axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>());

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

    // 2. Background dual-cadence account refresh task
    let bg_cfg = Arc::clone(&config_arc);
    let bg_balancer = Arc::clone(&balancer_arc);
    let bg_state = Arc::clone(&shared_app_state);
    let mut bg_stop_rx = stop_receiver;

    tokio::spawn(async move {
        let (init_active_mins, init_pool_mins, init_jitter) = {
            let cfg = bg_cfg.read();
            (
                cfg.active_account_refresh_mins.clamp(1, 30),
                cfg.pool_account_refresh_mins.clamp(1, 60),
                cfg.cadence_jitter_percent.clamp(0, 50),
            )
        };
        let mut next_active_check = tokio::time::Instant::now()
            + Duration::from_secs(AppConfig::calculate_jittered_secs(
                init_active_mins,
                init_jitter,
            ));
        let mut next_pool_check = tokio::time::Instant::now()
            + Duration::from_secs(
                AppConfig::calculate_jittered_secs(init_pool_mins, init_jitter) + 45,
            );

        let mut last_reset_sync: std::collections::HashMap<String, tokio::time::Instant> =
            std::collections::HashMap::new();

        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = bg_stop_rx.changed() => {
                    break;
                }
            }

            bg_balancer.cleanup_expired_sessions(3600);

            // Immediately sync any reserve-disabled or exhausted account whose reset timestamp just elapsed.
            let now_unix = chrono::Utc::now().timestamp();
            let now_inst = tokio::time::Instant::now();
            let expired_ids: Vec<String> = {
                let cfg = bg_cfg.read();
                cfg.accounts
                    .iter()
                    .filter(|a| {
                        (a.auto_disabled_by_quota_reserve || (a.is_active && !a.has_usable_quota()))
                            && !(a.status == "ERROR" && a.refresh_token.is_none())
                            && a.has_expired_reset(now_unix)
                            && last_reset_sync
                                .get(&a.id)
                                .is_none_or(|t| now_inst.duration_since(*t) >= Duration::from_secs(90))
                    })
                    .map(|a| a.id.clone())
                    .collect()
            };
            for id in expired_ids {
                last_reset_sync.insert(id.clone(), now_inst);
                sync_account_quota_and_models(&bg_state, &id, false, false).await;
            }

            let (active_id, active_mins, pool_mins, jitter_pct) = {
                let cfg = bg_cfg.read();
                (
                    cfg.active_account_id.clone(),
                    cfg.active_account_refresh_mins.clamp(1, 30),
                    cfg.pool_account_refresh_mins.clamp(1, 60),
                    cfg.cadence_jitter_percent.clamp(0, 50),
                )
            };

            let now = tokio::time::Instant::now();
            let check_active = now >= next_active_check;
            let check_pool = now >= next_pool_check;

            if check_active {
                next_active_check = tokio::time::Instant::now()
                    + Duration::from_secs(AppConfig::calculate_jittered_secs(
                        active_mins,
                        jitter_pct,
                    ));
                if next_pool_check > next_active_check
                    && (next_pool_check - next_active_check) < Duration::from_secs(30)
                {
                    next_pool_check += Duration::from_secs(45);
                }

                let active_acc_id = {
                    let cfg = bg_cfg.read();
                    cfg.accounts
                        .iter()
                        .find(|a| {
                            active_id.as_deref() == Some(&a.id)
                                && (a.is_active || a.auto_disabled_by_quota_reserve)
                        })
                        .map(|a| a.id.clone())
                };

                if let Some(id) = active_acc_id {
                    // Quota lockouts must only pause request routing, never quota sync:
                    // the sync is what detects quota recovery and re-enables the account.
                    sync_account_quota_and_models(&bg_state, &id, false, false).await;
                }
            }

            if check_pool {
                next_pool_check = tokio::time::Instant::now()
                    + Duration::from_secs(AppConfig::calculate_jittered_secs(
                        pool_mins, jitter_pct,
                    ));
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
                            (a.is_active || a.auto_disabled_by_quota_reserve)
                                // An auto-disabled account may still be the selected active
                                // account; it is refreshed by the active loop above.
                                && !(a.is_active && active_id.as_deref() == Some(&a.id))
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

    // 3. Startup dynamic catalog & quota sync across all active accounts (in parallel)
    let startup_cfg = Arc::clone(&config_arc);
    let startup_state = Arc::clone(&shared_app_state);
    tokio::spawn(async move {
        let active_account_ids: Vec<String> = {
            let cfg = startup_cfg.read();
            cfg.accounts
                .iter()
                .filter(|a| (a.is_active || a.auto_disabled_by_quota_reserve) && !a.api_key.is_empty())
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
}
