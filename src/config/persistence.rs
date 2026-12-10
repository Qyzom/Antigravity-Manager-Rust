use super::{AppConfig, DeviceProfile, CUSTOM_CONFIG_PATH, VERSION_ANTIGRAVITY_LATEST};
use std::fs;
use std::path::{Path, PathBuf};

static SAVE_LOCK: std::sync::OnceLock<parking_lot::Mutex<()>> = std::sync::OnceLock::new();

impl AppConfig {
    pub fn set_custom_config_path(path: PathBuf) {
        let _ = CUSTOM_CONFIG_PATH.set(path);
    }

    pub fn portable_config_path() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("amr.json")))
            .unwrap_or_else(|| PathBuf::from("amr.json"))
    }

    pub fn save_in_background(config: &std::sync::Arc<parking_lot::RwLock<AppConfig>>) {
        let cfg_arc = std::sync::Arc::clone(config);
        std::thread::spawn(move || {
            let snapshot = cfg_arc.read().clone();
            let _ = snapshot.save();
        });
    }

    pub async fn save_async(config: &std::sync::Arc<parking_lot::RwLock<AppConfig>>) {
        let cfg_arc = std::sync::Arc::clone(config);
        let _ = tokio::task::spawn_blocking(move || {
            let snapshot = cfg_arc.read().clone();
            let _ = snapshot.save();
        })
        .await;
    }

    pub fn resolved_platform(&self) -> &'static str {
        match self.spoof_platform.to_uppercase().as_str() {
            "LINUX" => "LINUX",
            "WINDOWS" => "WINDOWS",
            "MACOS" | "DARWIN" => "MACOS",
            // AUTO mirrors the official client: it reports the actual host OS.
            _ => match std::env::consts::OS {
                "windows" => "WINDOWS",
                "macos" => "MACOS",
                _ => "LINUX",
            },
        }
    }

    pub fn config_path() -> PathBuf {
        if let Some(custom) = CUSTOM_CONFIG_PATH.get() {
            return custom.clone();
        }
        let exe_portable = Self::portable_config_path();
        if exe_portable.exists() {
            return exe_portable;
        }
        let local_cfg = Path::new("amr.json");
        if local_cfg.exists() {
            return local_cfg.to_path_buf();
        }
        let legacy_local_cfg = Path::new("aroxy.json");
        if legacy_local_cfg.exists() {
            return legacy_local_cfg.to_path_buf();
        }

        if let Some(cfg_dir) = dirs::config_dir() {
            let app_dir = cfg_dir.join("amr");
            if !app_dir.exists() {
                let legacy_dir = cfg_dir.join("aroxy");
                if legacy_dir.exists() {
                    return legacy_dir.join("config.json");
                }
            }
            let _ = fs::create_dir_all(&app_dir);
            app_dir.join("config.json")
        } else {
            local_cfg.to_path_buf()
        }
    }

    /// Adapts older `config.json` files to the current app version schema.
    /// Returns `true` if any migration was applied and config should be re-saved.
    pub fn migrate_if_needed(&mut self) -> bool {
        let current_ver = env!("CARGO_PKG_VERSION");
        let mut changed = false;

        if let Some(legacy_mode) = self.legacy_quota_display_mode.take() {
            if legacy_mode.eq_ignore_ascii_case("fraction") {
                self.quota_show_hundredths = true;
            }
            changed = true;
        }

        if self.default_reasoning_mode == "native" {
            self.default_reasoning_mode = "off".to_string();
            changed = true;
        }

        if self.config_version.trim() != current_ver {
            if self.config_version.trim().is_empty()
                && (self.spoof_ide_version == "2.32.1"
                    || self.spoof_ide_version == "2.29.1"
                    || self.spoof_ide_version == "2.23.1")
            {
                self.spoof_ide_version = VERSION_ANTIGRAVITY_LATEST.to_string();
            }
            self.config_version = current_ver.to_string();
            changed = true;
        }

        changed
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&content) {
                    let migrated = cfg.migrate_if_needed();
                    cfg.sanitize_models();
                    crate::proxy::antigravity::set_client_marker_sanitization_enabled(
                        cfg.spoof_sanitize_client_markers,
                    );
                    crate::proxy::antigravity::set_spoof_claude_max_tokens(
                        cfg.spoof_claude_max_tokens,
                    );
                    crate::proxy::antigravity::set_spoof_session_id_fnv_enabled(
                        cfg.spoof_session_id_fnv,
                    );
                    crate::proxy::antigravity::set_spoof_thinking_signature_enabled(
                        cfg.spoof_thinking_signature,
                    );
                    crate::proxy::server::headers::set_spoof_anthropic_beta_enabled(
                        cfg.spoof_anthropic_beta,
                    );
                    crate::proxy::antigravity::set_request_type_mode(&cfg.request_type_mode);

                    // Auto-recover accounts and ensure timestamp & tier consistency
                    let now_ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);

                    for acc in &mut cfg.accounts {
                        if acc.added_at.is_none() || acc.added_at.unwrap_or(0) < 1740000000 {
                            acc.added_at = Some(now_ts);
                        }
                        let lower_tier = acc.tier.trim().to_lowercase();
                        if matches!(
                            lower_tier.as_str(),
                            "plus" | "g1-plus-tier" | "google ai plus"
                        ) {
                            acc.tier = "PLUS".to_string();
                        } else if acc.claude_percent > 0 || lower_tier == "pro" {
                            acc.tier = "PRO".to_string();
                        } else if matches!(
                            lower_tier.as_str(),
                            "pro promo" | "pro_promo" | "pro-promo" | "pro · trial"
                        ) {
                            acc.tier = "PRO PROMO".to_string();
                        }
                        if acc.device_profile.is_none() {
                            acc.device_profile = Some(DeviceProfile::generate());
                        }
                    }

                    // Ensure required core models exist
                    for def_m in Self::default().models {
                        if !cfg.models.iter().any(|m| m.id == def_m.id) {
                            cfg.models.push(def_m);
                        }
                    }

                    if cfg.models.is_empty() {
                        let defaults = Self::default();
                        cfg.models = defaults.models;
                        let _ = cfg.save();
                    }

                    // Normalize accounts status to uppercase, preserving ERROR state
                    for acc in &mut cfg.accounts {
                        if acc.status != "ERROR" {
                            acc.status = if acc.is_active {
                                "ACTIVE".to_string()
                            } else {
                                "DISABLED".to_string()
                            };
                        }
                    }

                    if migrated {
                        let _ = cfg.save();
                    }

                    return cfg;
                } else {
                    log::error!(
                        "Failed to parse config at {:?}; preserving existing file on disk",
                        path
                    );
                    return Self::default();
                }
            } else {
                log::error!(
                    "Failed to read config at {:?}; preserving existing file on disk",
                    path
                );
                return Self::default();
            }
        }
        let default_cfg = Self::default();
        let _ = default_cfg.save();
        default_cfg
    }

    pub fn config_folder_info() -> (PathBuf, u64) {
        let path = Self::config_path();
        let folder = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let mut total_size = 0u64;
        if let Ok(entries) = fs::read_dir(&folder) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        total_size += meta.len();
                    }
                }
            }
        }
        (folder, total_size)
    }

    pub fn save(&self) -> std::io::Result<()> {
        use std::io::Write;
        let _save_guard = SAVE_LOCK
            .get_or_init(|| parking_lot::Mutex::new(()))
            .lock();
        let path = if self.portable_mode {
            Self::portable_config_path()
        } else {
            Self::config_path()
        };
        let json = serde_json::to_string_pretty(self)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = temporary
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        temporary.write_all(json.as_bytes())?;
        temporary.as_file().sync_all()?;
        temporary.persist(&path).map_err(|error| error.error)?;
        Ok(())
    }
}
