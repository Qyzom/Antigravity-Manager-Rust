use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

/// Well-known localhost port used as the single-instance lock. Binding succeeds
/// only for the first AMR process; any later process fails to bind and becomes
/// a secondary instance. This avoids file-path/env-var mismatches (e.g. systemd
/// autostart vs. interactive launch) that plagued the previous file-based lock.
const INSTANCE_PORT: u16 = 47832;

pub struct SingleInstanceGuard {
    listener: Option<TcpListener>,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        // Dropping the listener releases the port.
    }
}

pub enum InstanceAcquireResult {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

fn signal_existing(show_window: bool) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], INSTANCE_PORT));
    if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
            AllowSetForegroundWindow(ASFW_ANY);
        }
        let cmd = if show_window { b"SHOW\n" } else { b"PING\n" };
        let _ = stream.write_all(cmd);
        let mut buf = [0u8; 16];
        if let Ok(n) = stream.read(&mut buf) {
            return &buf[..n] == b"AMR_OK\n";
        }
        return false;
    }
    false
}

/// Acquire single-instance ownership. If another instance is already running,
/// optionally ask it to show/focus its window and return `AlreadyRunning`.
pub fn acquire_single_instance(show_if_running: bool) -> InstanceAcquireResult {
    // Retry a few times in case a previous instance is still releasing the port.
    for attempt in 0..5 {
        match TcpListener::bind(("127.0.0.1", INSTANCE_PORT)) {
            Ok(listener) => {
                return InstanceAcquireResult::Primary(SingleInstanceGuard {
                    listener: Some(listener),
                });
            }
            Err(_) => {
                // Port in use -> another instance is running (or TIME_WAIT).
                // Try to signal it; if it responds, we're secondary.
                if signal_existing(show_if_running) {
                    return InstanceAcquireResult::AlreadyRunning;
                }
                // If signaling failed, maybe the port is in TIME_WAIT from a dead
                // process. Wait briefly and retry binding.
                std::thread::sleep(Duration::from_millis(200));
                if attempt == 4 {
                    // Last resort: try signaling once more.
                    if signal_existing(show_if_running) {
                        return InstanceAcquireResult::AlreadyRunning;
                    }
                }
            }
        }
    }

    // Could not bind and could not confirm an existing instance. To avoid running
    // a duplicate, treat as already-running and attempt to signal.
    let _ = signal_existing(show_if_running);
    InstanceAcquireResult::AlreadyRunning
}

impl SingleInstanceGuard {
    /// Spawn a background listener thread that invokes `on_show` whenever
    /// a secondary launch requests the existing instance to come to the foreground.
    pub fn start_activation_listener<F>(&mut self, on_show: F)
    where
        F: Fn() + Send + 'static,
    {
        let Some(listener) = self.listener.take() else {
            return;
        };
        std::thread::Builder::new()
            .name("amr-instance-ipc".to_string())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                    let mut buf = [0u8; 32];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let msg = std::str::from_utf8(&buf[..n]).unwrap_or("").trim();
                    let _ = stream.write_all(b"AMR_OK\n");
                    if msg == "SHOW" {
                        on_show();
                    }
                }
            })
            .ok();
    }
}
