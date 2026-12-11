use muda::{Menu, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Toggle,
    Exit,
}

#[allow(dead_code)]
pub struct SystemTray {
    _tray_icon: TrayIcon,
    show_item: MenuItem,
    exit_item: MenuItem,
}

impl SystemTray {
    pub fn new<F>(
        show_text: &str,
        exit_text: &str,
        tooltip: &str,
        on_action: F,
    ) -> Result<Self, Box<dyn std::error::Error>>
    where
        F: Fn(TrayAction) + Send + Sync + 'static,
    {
        let show_title = show_text.to_string();
        let exit_title = exit_text.to_string();
        let tip_title = tooltip.to_string();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let tray_menu = Menu::new();
            let show_item = MenuItem::new(&show_title, true, None);
            let show_item_id = show_item.id().clone();
            let exit_item = MenuItem::new(&exit_title, true, None);
            let exit_item_id = exit_item.id().clone();

            tray_menu.append(&show_item).map_err(|e| e.to_string())?;
            tray_menu.append(&exit_item).map_err(|e| e.to_string())?;

            let icon = create_default_icon().map_err(|e| e.to_string())?;

            #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
            let mut builder = TrayIconBuilder::new()
                .with_menu(Box::new(tray_menu))
                .with_tooltip(&tip_title)
                .with_icon(icon)
                .with_temp_dir_path(tray_temp_dir());
            #[cfg(target_os = "macos")]
            {
                builder = builder.with_menu_on_left_click(false);
            }
            let tray_icon = builder.build().map_err(|e| e.to_string())?;

            let action_cb = std::sync::Arc::new(on_action);

            let cb_menu = std::sync::Arc::clone(&action_cb);
            muda::MenuEvent::set_event_handler(Some(move |event: muda::MenuEvent| {
                if event.id == show_item_id {
                    cb_menu(TrayAction::Show);
                } else if event.id == exit_item_id {
                    cb_menu(TrayAction::Exit);
                }
            }));

            let cb_tray = std::sync::Arc::clone(&action_cb);
            let tray_epoch = std::time::Instant::now();
            let last_dblclick_ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let last_toggle_ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            tray_icon::TrayIconEvent::set_event_handler(Some(
                move |event: tray_icon::TrayIconEvent| {
                    let now_ms = tray_epoch.elapsed().as_millis() as u64;
                    match event {
                        tray_icon::TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } => {
                            // On Windows, a double-click emits Click(Up) -> DoubleClick -> Click(Up).
                            // Suppress the second Click(Up) so it never immediately re-hides the window.
                            let dbl_ms = last_dblclick_ms.load(std::sync::atomic::Ordering::Relaxed);
                            if dbl_ms > 0 && now_ms.saturating_sub(dbl_ms) < 350 {
                                return;
                            }
                            let prev_toggle = last_toggle_ms.swap(now_ms, std::sync::atomic::Ordering::Relaxed);
                            if prev_toggle > 0 && now_ms.saturating_sub(prev_toggle) < 350 {
                                cb_tray(TrayAction::Show);
                            } else {
                                cb_tray(TrayAction::Toggle);
                            }
                        }
                        tray_icon::TrayIconEvent::DoubleClick {
                            button: MouseButton::Left,
                            ..
                        } => {
                            last_dblclick_ms.store(now_ms, std::sync::atomic::Ordering::Relaxed);
                            cb_tray(TrayAction::Show);
                        }
                        _ => {}
                    }
                },
            ));

            Ok::<SystemTray, String>(Self {
                _tray_icon: tray_icon,
                show_item,
                exit_item,
            })
        }));

        match res {
            Ok(Ok(st)) => Ok(st),
            Ok(Err(e)) => Err(e.into()),
            Err(_) => Err("System tray service not available".into()),
        }
    }

    pub fn update_labels(&self, show_text: &str, exit_text: &str, tooltip: &str) {
        self.show_item.set_text(show_text);
        self.exit_item.set_text(exit_text);
        let _ = self._tray_icon.set_tooltip(Some(tooltip));
    }
}

/// Private icon directory for our AppIndicator.
///
/// `tray-icon` writes the RGBA icon into `$XDG_RUNTIME_DIR/tray-icon/tray-icon-{id}-{n}.png`,
/// where `{id}` is a per-process counter that always starts at the same value. Any other
/// application using the same crate (e.g. RustCooling) therefore picks the *exact same*
/// file path, so the last writer wins and both tray icons end up showing one image.
/// Pointing our indicator at an app-private directory makes the file name unique and
/// stops other crates-based trays from hijacking our icon (and vice versa).
fn tray_temp_dir() -> std::path::PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("amr-tray")
}

fn create_default_icon() -> Result<Icon, Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        if let Ok(icon) = Icon::from_resource(1, Some((32, 32))) {
            return Ok(icon);
        }
    }

    let rgba_bytes = include_bytes!("../../assets/icons/tray_32x32.rgba");
    let icon = Icon::from_rgba(rgba_bytes.to_vec(), 32, 32)?;
    Ok(icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icon_dir_is_private_per_app() {
        let dir = tray_temp_dir();
        // Must not share the global `tray-icon` directory used by every other
        // crate consumer, otherwise the icon file name collides.
        assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some("amr-tray"));
    }
}
