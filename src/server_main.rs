use amr::config::AppConfig;
use amr::proxy::balancer::LoadBalancer;
use amr::proxy::server::{build_gfe_wreq_client, create_proxy_router, sync_account_quota_and_models, AppState};
use amr::proxy::stats::ProxyStats;
use clap::Parser;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

#[derive(Parser, Debug)]
#[command(
    name = "amr-server",
    version = env!("CARGO_PKG_VERSION"),
    about = "AMR (Antigravity Manager Rust) — Headless Docker/Server AI Proxy & Web UI"
)]
struct ServerArgs {
    /// Override listening port (or set AMR_PORT)
    #[arg(short, long)]
    port: Option<u16>,

    /// Override listening host (or set AMR_HOST)
    #[arg(long)]
    host: Option<String>,

    /// Custom config file path (or set AMR_CONFIG)
    #[arg(short, long)]
    config: Option<String>,

    /// Public Base URL for endpoints & OAuth display (or set AMR_BASE_URL)
    #[arg(long)]
    base_url: Option<String>,

    /// Admin Web UI password (or set AMR_ADMIN_PASSWORD)
    #[arg(long)]
    admin_password: Option<String>,

    /// Disable Web Admin UI and run as pure headless API proxy (or set AMR_WEB_ADMIN=false)
    #[arg(long)]
    no_web_admin: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let args = ServerArgs::parse();
    if let Some(ref cfg_path) = args.config {
        AppConfig::set_custom_config_path(PathBuf::from(cfg_path));
    }

    let mut config = AppConfig::load()?;
    let env_web_admin = std::env::var("AMR_WEB_ADMIN").ok().map(|v| {
        !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    });
    if args.no_web_admin {
        config.web_admin_enabled = false;
    } else if let Some(enabled) = env_web_admin {
        if config.web_admin_enabled != enabled {
            config.web_admin_enabled = enabled;
            let _ = config.save();
        }
    }
    // Otherwise keep the persisted config.web_admin_enabled value.
    if let Some(host) = args.host {
        config.host = host;
    }
    if let Some(port) = args.port {
        config.port = port;
    }
    if let Some(base_url) = args.base_url {
        let norm = base_url.trim().trim_end_matches('/').to_string();
        if !norm.is_empty() {
            config.base_url = norm;
        }
    }
    if let Some(pass) = args.admin_password {
        let trimmed = pass.trim();
        if !trimmed.is_empty() {
            config.admin_password_hash = AppConfig::hash_admin_password(trimmed);
        }
    }

    let bind_addr = format!("{}:{}", config.host, config.port);
    let public_url = if !config.base_url.trim().is_empty() {
        config.base_url.clone()
    } else {
        format!("http://{}", bind_addr)
    };

    let config_arc = Arc::new(RwLock::new(config));
    let stats_arc = Arc::new(ProxyStats::new());
    let balancer_arc = Arc::new(LoadBalancer::new());
    let cfg_version = Arc::new(AtomicU64::new(1));
    let shared_http_client = build_gfe_wreq_client(usize::MAX, None).unwrap_or_default();

    let state = AppState {
        config: Arc::clone(&config_arc),
        stats: Arc::clone(&stats_arc),
        balancer: Arc::clone(&balancer_arc),
        http_client: shared_http_client,
        cfg_version: Arc::clone(&cfg_version),
        proxy_clients: Arc::new(RwLock::new(HashMap::new())),
    };

    let (stop_tx, stop_rx) = watch::channel(false);

    // Startup quota & model catalog sync
    {
        let startup_state = state.clone();
        tokio::spawn(async move {
            let active_ids: Vec<String> = {
                let cfg = startup_state.config.read();
                cfg.accounts
                    .iter()
                    .filter(|a| {
                        (a.is_active || a.auto_disabled_by_quota_reserve)
                            && !(a.status == "ERROR" && a.refresh_token.is_none())
                    })
                    .map(|a| a.id.clone())
                    .collect()
            };
            for id in active_ids {
                let st = startup_state.clone();
                tokio::spawn(async move {
                    sync_account_quota_and_models(&st, &id, true, false).await;
                });
            }
        });
    }

    // Periodic background quota refresh loop
    {
        let bg_state = state.clone();
        let mut bg_stop = stop_rx.clone();
        tokio::spawn(async move {
            loop {
                let mins = bg_state.config.read().active_account_refresh_mins.max(1) as u64;
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(mins * 60)) => {}
                    _ = bg_stop.changed() => {
                        if *bg_stop.borrow() { break; }
                    }
                }
                let ids: Vec<String> = {
                    let cfg = bg_state.config.read();
                    cfg.accounts
                        .iter()
                        .filter(|a| {
                            (a.is_active || a.auto_disabled_by_quota_reserve)
                                && !(a.status == "ERROR" && a.refresh_token.is_none())
                        })
                        .map(|a| a.id.clone())
                        .collect()
                };
                for (idx, id) in ids.into_iter().enumerate() {
                    if idx > 0 {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                    }
                    sync_account_quota_and_models(&bg_state, &id, false, false).await;
                }
            }
        });
    }

    // Periodic stats flush loop (persists any throttled updates within 2s)
    {
        let stats_flush = Arc::clone(&stats_arc);
        let mut flush_stop = stop_rx.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    _ = flush_stop.changed() => {
                        if *flush_stop.borrow() { break; }
                    }
                }
                if *flush_stop.borrow() {
                    break;
                }
                stats_flush.flush_if_dirty();
            }
        });
    }

    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    let web_ui_status = if config_arc.read().web_admin_enabled {
        format!("{}/", public_url.trim_end_matches('/'))
    } else {
        "disabled".to_string()
    };
    log::info!(
        "AMR Headless Server v{} listening on http://{} (Web UI: {})",
        env!("CARGO_PKG_VERSION"),
        bind_addr,
        web_ui_status
    );

    let router = create_proxy_router(state);

    let shutdown_tx = stop_tx.clone();
    let graceful = async move {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        let terminate = async {
            if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                sig.recv().await;
            }
        };
        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => {},
            _ = terminate => {},
        }
        log::info!("Shutting down AMR Headless Server...");
        let _ = shutdown_tx.send(true);
    };

    axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(graceful)
        .await?;

    stats_arc.flush_sync();
    Ok(())
}
