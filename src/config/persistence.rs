use super::{AppConfig, DeviceProfile, CUSTOM_CONFIG_PATH, VERSION_ANTIGRAVITY_LATEST};
use std::fs;
use std::path::{Path, PathBuf};

static SAVE_LOCK: std::sync::OnceLock<parking_lot::Mutex<()>> = std::sync::OnceLock::new();
static CONFIG_SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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

    pub fn standard_config_dir() -> PathBuf {
        if let Some(cfg_dir) = dirs::config_dir() {
            let app_dir = cfg_dir.join("amr");
            if !app_dir.exists() {
                let legacy_dir = cfg_dir.join("aroxy");
                if legacy_dir.exists() {
                    return legacy_dir;
                }
            }
            let _ = fs::create_dir_all(&app_dir);
            app_dir
        } else {
            PathBuf::from(".")
        }
    }

    pub fn save_in_background(config: &std::sync::Arc<parking_lot::RwLock<AppConfig>>) {
        let (snapshot, seq) = {
            let cfg = config.read();
            let seq = CONFIG_SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
            (cfg.clone(), seq)
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(move || {
                let _ = snapshot.save_with_seq(Some(seq));
            });
        } else {
            std::thread::spawn(move || {
                let _ = snapshot.save_with_seq(Some(seq));
            });
        }
    }

    pub async fn save_async(config: &std::sync::Arc<parking_lot::RwLock<AppConfig>>) {
        let (snapshot, seq) = {
            let cfg = config.read();
            let seq = CONFIG_SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
            (cfg.clone(), seq)
        };
        let _ = tokio::task::spawn_blocking(move || {
            let _ = snapshot.save_with_seq(Some(seq));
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

    fn override_config_path() -> Option<PathBuf> {
        if let Some(custom) = CUSTOM_CONFIG_PATH.get() {
            return Some(custom.clone());
        }
        if let Ok(env_cfg) = std::env::var("AMR_CONFIG") {
            let trimmed = env_cfg.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                    let _ = fs::create_dir_all(parent);
                }
                return Some(p);
            }
        }
        None
    }

    pub fn config_path() -> PathBuf {
        if let Some(p) = Self::override_config_path() {
            return p;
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
            if matches!(
                self.spoof_ide_version.as_str(),
                "1.107.0" | "2.23.1" | "2.28.1" | "2.29.1" | "2.32.1" | "2.33.0" | "2.36.0" | "2.38.0"
            ) && self.spoof_hub_cl.trim().is_empty() {
                self.spoof_ide_version = VERSION_ANTIGRAVITY_LATEST.to_string();
            }
            self.config_version = current_ver.to_string();
            changed = true;
        }

        changed
    }

    pub fn load() -> std::io::Result<Self> {
        let path = Self::config_path();
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&content) {
                    let migrated = cfg.migrate_if_needed();
                    cfg.sanitize_models();
                    cfg.apply_runtime_spoofing();

                    // Auto-recover accounts and ensure timestamp & tier consistency
                    let now_ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let mut account_modified = false;

                    for acc in &mut cfg.accounts {
                        if acc.added_at.is_none() || acc.added_at.unwrap_or(0) < 1740000000 {
                            acc.added_at = Some(now_ts);
                            account_modified = true;
                        }
                        let lower_tier = acc.tier.trim().to_lowercase();
                        let normalized_tier = if matches!(
                            lower_tier.as_str(),
                            "plus" | "g1-plus-tier" | "google ai plus"
                        ) {
                            "PLUS".to_string()
                        } else if matches!(
                            lower_tier.as_str(),
                            "pro promo" | "pro_promo" | "pro-promo" | "pro · trial" | "pro trial"
                        ) {
                            "PRO PROMO".to_string()
                        } else if acc.claude_percent > 0 || lower_tier == "pro" {
                            "PRO".to_string()
                        } else {
                            acc.tier.clone()
                        };
                        if normalized_tier != acc.tier {
                            acc.tier = normalized_tier;
                            account_modified = true;
                        }
                        if acc.device_profile.is_none() {
                            acc.device_profile = Some(DeviceProfile::generate());
                            account_modified = true;
                        }
                    }

                    // Normalize accounts status to uppercase, preserving ERROR and
                    // QUOTA_RESERVE states.
                    for acc in &mut cfg.accounts {
                        let normalized_status = if acc.status.eq_ignore_ascii_case("ERROR") {
                            if (acc.is_active || acc.auto_disabled_by_quota_reserve)
                                && acc.error_message.as_deref().is_some_and(|msg| {
                                    msg.contains("HTTP 403") || msg.contains("HTTP 401") || msg.contains("invalid_grant")
                                })
                            {
                                acc.is_active = false;
                                acc.auto_disabled_by_quota_reserve = false;
                                account_modified = true;
                            }
                            "ERROR".to_string()
                        } else if !acc.is_active && acc.auto_disabled_by_quota_reserve {
                            "QUOTA_RESERVE".to_string()
                        } else if acc.is_active {
                            "ACTIVE".to_string()
                        } else {
                            "DISABLED".to_string()
                        };
                        if acc.status != normalized_status {
                            acc.status = normalized_status;
                            account_modified = true;
                        }
                    }

                    if cfg.accounts.iter().any(|a| a.status == "ERROR") {
                        cfg.rebuild_models_from_accounts();
                    }
                    let env_changed = cfg.apply_env_overrides();
                    if migrated || env_changed || account_modified {
                        let _ = cfg.save();
                    }

                    return Ok(cfg);
                } else {
                    log::error!(
                        "Failed to parse config at {:?}; preserving existing file on disk",
                        path
                    );
                    return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("Invalid configuration at {}", path.display())));
                }
            } else {
                log::error!(
                    "Failed to read config at {:?}; preserving existing file on disk",
                    path
                );
                return Err(std::io::Error::other(format!("Cannot read configuration at {}", path.display())));
            }
        }
        let mut default_cfg = Self::default();
        default_cfg.apply_env_overrides();
        default_cfg.apply_runtime_spoofing();
        let _ = default_cfg.save();
        Ok(default_cfg)
    }

    #[cfg(feature = "web-admin")]
    pub(crate) fn admin_session_fingerprint(&self) -> String {
        sha256_hex(format!("{}:{}{}", self.master_api_key.len(), self.master_api_key, self.admin_password_hash).as_bytes())
    }

    pub fn hash_admin_password(plain: &str) -> String {
        let salt = uuid::Uuid::new_v4().simple().to_string();
        let digest = sha256_hex(format!("{}:{}", salt, plain).as_bytes());
        format!("sha256:{}:{}", salt, digest)
    }

    pub fn verify_admin_password(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return false;
        }
        if !self.admin_password_hash.is_empty() {
            if let Some(rest) = self.admin_password_hash.strip_prefix("sha256:") {
                if let Some((salt, expected_hex)) = rest.split_once(':') {
                    let actual_hex = sha256_hex(format!("{}:{}", salt, trimmed).as_bytes());
                    return const_time_eq_bytes(actual_hex.as_bytes(), expected_hex.as_bytes());
                }
            }
        }
        false
    }

    pub fn apply_env_overrides(&mut self) -> bool {
        let mut changed = false;
        if let Ok(base) = std::env::var("AMR_BASE_URL") {
            let norm = base.trim().trim_end_matches('/').to_string();
            if !norm.is_empty() && self.base_url != norm {
                self.base_url = norm;
                changed = true;
            }
        }
        if let Ok(pass) = std::env::var("AMR_ADMIN_PASSWORD") {
            let trimmed = pass.trim();
            if !trimmed.is_empty() && !self.verify_admin_password(trimmed) {
                self.admin_password_hash = Self::hash_admin_password(trimmed);
                changed = true;
            }
        }
        if let Ok(mk) = std::env::var("AMR_MASTER_API_KEY") {
            let trimmed = mk.trim().to_string();
            if !trimmed.is_empty() && self.master_api_key != trimmed {
                self.master_api_key = trimmed;
                changed = true;
            }
        }
        if let Ok(host) = std::env::var("AMR_HOST") {
            let trimmed = host.trim().to_string();
            if !trimmed.is_empty() && self.host != trimmed {
                self.host = trimmed;
                changed = true;
            }
        }
        if let Ok(port_str) = std::env::var("AMR_PORT") {
            if let Ok(p) = port_str.trim().parse::<u16>() {
                if p > 0 && self.port != p {
                    self.port = p;
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn config_folder_info() -> (PathBuf, u64) {
        let portable = Self::portable_config_path().exists() || Path::new("amr.json").exists();
        Self::config_folder_info_for(portable)
    }

    pub fn config_folder_info_for(portable: bool) -> (PathBuf, u64) {
        let path = if portable {
            Self::portable_config_path()
        } else {
            Self::standard_config_dir().join("config.json")
        };
        let folder = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let mut total_size = 0u64;
        if portable {
            for name in ["amr.json", "stats.json", "thought_cache.json"] {
                if let Ok(meta) = fs::metadata(folder.join(name)) {
                    total_size += meta.len();
                }
            }
        } else if let Ok(entries) = fs::read_dir(&folder) {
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

    /// Migrates configuration & runtime data between standard config folder (3 files) and portable `amr.json`.
    pub fn migrate_portable_storage(&mut self, enable: bool) -> std::io::Result<()> {
        let std_dir = Self::standard_config_dir();
        let std_cfg = std_dir.join("config.json");
        let port_cfg = Self::portable_config_path();
        let port_dir = port_cfg
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        let copy_data_files = |from: &Path, to: &Path| -> std::io::Result<()> {
            if from == to {
                return Ok(());
            }
            fs::create_dir_all(to)?;
            for name in ["stats.json", "thought_cache.json"] {
                let src = from.join(name);
                if src.exists() {
                    let dst = to.join(name);
                    let bytes = fs::read(&src)?;
                    let mut tmp = tempfile::NamedTempFile::new_in(to)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = tmp
                            .as_file()
                            .set_permissions(fs::Permissions::from_mode(0o600));
                    }
                    use std::io::Write;
                    tmp.write_all(&bytes)?;
                    tmp.flush()?;
                    let _ = tmp.as_file().sync_all();
                    tmp.persist(&dst).map_err(|e| e.error)?;
                }
            }
            Ok(())
        };

        if enable {
            copy_data_files(&std_dir, &port_dir)?;
            self.portable_mode = true;
            self.save_to_path(&port_cfg)?;
            for name in ["config.json", "stats.json", "thought_cache.json"] {
                let p = std_dir.join(name);
                if p.exists() && p != port_cfg {
                    if let Err(e) = fs::remove_file(&p) {
                        log::warn!("Failed to remove legacy file {:?} during portable migration: {}", p, e);
                    }
                }
            }
        } else {
            copy_data_files(&port_dir, &std_dir)?;
            self.portable_mode = false;
            self.save_to_path(&std_cfg)?;
            for p in [
                port_cfg.clone(),
                port_dir.join("stats.json"),
                port_dir.join("thought_cache.json"),
                PathBuf::from("amr.json"),
            ] {
                if p.exists() && p != std_cfg && p != std_dir.join("stats.json") && p != std_dir.join("thought_cache.json") {
                    if let Err(e) = fs::remove_file(&p) {
                        log::warn!("Failed to remove portable file {:?} during standard migration: {}", p, e);
                    }
                }
            }
        }
        Ok(())
    }

    fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        self.save_to_path_with_seq(path, None)
    }

    fn save_to_path_with_seq(&self, path: &Path, seq: Option<u64>) -> std::io::Result<()> {
        use std::io::Write;
        let _save_guard = SAVE_LOCK
            .get_or_init(|| parking_lot::Mutex::new(()))
            .lock();
        if let Some(s) = seq {
            if s < CONFIG_SAVE_SEQ.load(std::sync::atomic::Ordering::Acquire) {
                return Ok(());
            }
        } else {
            CONFIG_SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        let json = serde_json::to_string_pretty(self)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let _ = fs::create_dir_all(parent);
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
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_with_seq(None)
    }

    fn save_with_seq(&self, seq: Option<u64>) -> std::io::Result<()> {
        let path = if Self::override_config_path().is_some() {
            Self::config_path()
        } else if self.portable_mode {
            Self::portable_config_path()
        } else {
            Self::config_path()
        };
        self.save_to_path_with_seq(&path, seq)
    }
}

fn const_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{:08x}", word));
    }
    out
}
