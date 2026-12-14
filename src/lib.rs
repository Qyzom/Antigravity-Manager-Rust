pub mod autostart;
pub mod cli;
pub mod config;
#[cfg(feature = "connectors")]
pub mod connectors;
pub mod i18n;
pub mod proxy;
pub mod sys_metrics;
#[cfg(feature = "gui")]
pub mod tray;

use std::sync::atomic::{AtomicU64, Ordering};

static LAST_ERROR_NOTIFY_SECS: AtomicU64 = AtomicU64::new(0);

/// Sends a lightweight OS desktop notification in GUI builds and logs in all builds.
pub fn send_system_notification(title: &str, body: &str) {
    log::info!("[NOTIFY] {} — {}", title, body);
    #[cfg(feature = "gui")]
    {
        let title_owned = title.to_string();
        let body_owned = body.to_string();
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            {
                let _ = std::process::Command::new("notify-send")
                    .args(["-a", "AMR", "-u", "normal", &title_owned, &body_owned])
                    .spawn();
            }
            #[cfg(target_os = "macos")]
            {
                let escaped_body = body_owned.replace('"', "\\\"");
                let escaped_title = title_owned.replace('"', "\\\"");
                let script = format!(
                    "display notification \"{}\" with title \"{}\"",
                    escaped_body, escaped_title
                );
                let _ = std::process::Command::new("osascript")
                    .args(["-e", &script])
                    .spawn();
            }
            #[cfg(target_os = "windows")]
            {
                let _ = (&title_owned, &body_owned);
            }
        });
    }
}

/// Sends an error/unavailability notification at most once every 60 seconds.
pub fn notify_error_throttled(title: &str, body: &str) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let prev = LAST_ERROR_NOTIFY_SECS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < 60 {
        return;
    }
    if LAST_ERROR_NOTIFY_SECS
        .compare_exchange(prev, now, Ordering::SeqCst, Ordering::Relaxed)
        .is_ok()
    {
        send_system_notification(title, body);
    }
}
