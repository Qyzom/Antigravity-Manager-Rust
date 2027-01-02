use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RoutingStrategy {
    #[default]
    QuotaAware,
    RoundRobin,
    Failover,
}

impl RoutingStrategy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::QuotaAware => "Quota-Aware (Smart)",
            Self::RoundRobin => "Round-Robin",
            Self::Failover => "Failover / Priority",
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            0 => Self::QuotaAware,
            1 => Self::RoundRobin,
            _ => Self::Failover,
        }
    }

    pub fn to_index(&self) -> i32 {
        match self {
            Self::QuotaAware => 0,
            Self::RoundRobin => 1,
            Self::Failover => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CacheAffinityMode {
    CacheFirst, // Maximum KV cache reuse: pins session strictly to account until rate-limited or depleted
    #[default]
    Balanced, // Hybrid: sticky session, but rotates smoothly if other accounts have > threshold more quota
    AggressiveSpread, // Quota leveling: rotates across healthy accounts on every request
}

impl CacheAffinityMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CacheFirst => "Cache-First (Maximum Speed)",
            Self::Balanced => "Balanced (Smart Hybrid)",
            Self::AggressiveSpread => "Aggressive Spread (Quota Leveling)",
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            0 => Self::CacheFirst,
            1 => Self::Balanced,
            _ => Self::AggressiveSpread,
        }
    }

    pub fn to_index(&self) -> i32 {
        match self {
            Self::CacheFirst => 0,
            Self::Balanced => 1,
            Self::AggressiveSpread => 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCatalogItem {
    pub id: String,
    pub display_name: String,
    pub provider: String,
    #[serde(default = "default_tier")]
    pub tier: String, // "Free", "Pro"
    pub is_enabled: bool,
    pub supports_thinking: bool,
    #[serde(default = "default_availability_status")]
    pub availability_status: String, // "available", "disabled", "exhausted", "notice"
    #[serde(default = "default_pct_100")]
    pub quota_percent: i32,
    #[serde(default)]
    pub notice: String,
    #[serde(default)]
    pub available_accounts_count: usize,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: u32,
    #[serde(default = "default_modality_chat")]
    pub modality: String, // "chat", "image", "search", "stt", ...
}

/// Non-chat media/utility endpoints (image generation, STT/TTS, audio/video)
/// that are treated as experimental and excluded from chat clients/connectors.
pub fn is_media_or_utility_model_id(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    lower.contains("image")
        || lower.contains("banana")
        || lower.contains("imagen")
        || lower.contains("transcrib")
        || lower.contains("whisper")
        || lower.contains("stt")
        || lower.contains("tts")
        || lower.contains("speech")
        || lower.contains("audio")
        || lower.contains("video")
        || lower.contains("veo")
        || lower.contains("lyria")
        || lower.contains("music")
}

pub fn is_media_modality(modality: &str) -> bool {
    matches!(
        modality.trim().to_ascii_lowercase().as_str(),
        "image" | "audio" | "stt" | "tts" | "speech" | "video" | "music"
    )
}

impl ModelCatalogItem {
    /// A model can serve a request only when it is not disabled upstream, at
    /// least one *active* account provides it, and that account still has quota.
    ///
    /// Models whose sole provider is banned/inactive therefore report
    /// `available_accounts_count == 0` and are treated as unavailable, while
    /// staying in the catalog (so they reappear as soon as the account returns).
    pub fn is_unavailable(&self) -> bool {
        self.availability_status == "disabled"
            || self.availability_status == "exhausted"
            || self.availability_status == "unavailable"
            || self.available_accounts_count == 0
            || self.quota_percent <= 0
    }

    pub fn is_media_or_utility(&self) -> bool {
        is_media_modality(&self.modality) || is_media_or_utility_model_id(&self.id)
    }
}

impl Default for ModelCatalogItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            display_name: String::new(),
            provider: "gemini".to_string(),
            tier: default_tier(),
            is_enabled: true,
            supports_thinking: false,
            availability_status: default_availability_status(),
            quota_percent: 100,
            notice: String::new(),
            available_accounts_count: 0,
            max_tokens: default_max_tokens(),
            max_output_tokens: default_max_output_tokens(),
            modality: default_modality_chat(),
        }
    }
}

pub(crate) fn default_tier() -> String {
    "Pro".to_string()
}

pub(crate) fn default_availability_status() -> String {
    "available".to_string()
}

pub(crate) fn default_max_tokens() -> u32 {
    1_000_000
}

pub(crate) fn default_max_output_tokens() -> u32 {
    65_536
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AccountModelStatus {
    pub id: String,
    pub display_name: String,
    pub provider: String,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default = "default_fraction_one")]
    pub remaining_fraction: f64,
    #[serde(default)]
    pub reset_time: Option<String>,
    #[serde(default)]
    pub supports_thinking: bool,
    #[serde(default)]
    pub supports_images: bool,
    #[serde(default)]
    pub is_internal: bool,
    #[serde(default)]
    pub recommended: bool,
    #[serde(default)]
    pub notice: Option<String>,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_max_output_tokens")]
    pub max_output_tokens: u32,
    #[serde(default = "default_modality_chat")]
    pub modality: String, // "chat", "image", "search"
    /// Official `MODEL_PLACEHOLDER_*` / `MODEL_GOOGLE_*` enum returned by
    /// `fetchAvailableModels`; emitted verbatim in the request `labels.model_enum`.
    #[serde(default)]
    pub model_enum: String,
    /// Official `thinkingLevel` enum value from the catalog (1=low, 2=medium,
    /// 3=high, 100=xhigh). Used to build `generationConfig.thinkingConfig`.
    #[serde(default)]
    pub thinking_level: Option<i32>,
    #[serde(default)]
    pub is_recommended_agent: bool,
    #[serde(default = "default_sort_order")]
    pub sort_order: usize,
}

pub(crate) fn default_modality_chat() -> String {
    "chat".to_string()
}

pub(crate) fn default_sort_order() -> usize {
    usize::MAX
}

pub(crate) fn default_fraction_one() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpstreamAccount {
    pub id: String,
    pub name: String,
    pub provider: String, // "antigravity", "openai", "anthropic", "gemini"
    pub base_url: String,
    pub api_key: String,
    pub fingerprint: String, // "Claude Code 2.x", "Cursor Pro", "Antigravity CLI", "Default"
    #[serde(default = "default_account_tier")]
    pub tier: String, // "Free", "Pro", "Team"
    #[serde(default)]
    pub quota_used: u64,
    #[serde(default = "default_quota_limit")]
    pub quota_limit: u64,
    #[serde(default = "default_quota_reset")]
    pub quota_reset: String, // e.g. "in 3h 12m"
    #[serde(default = "default_pct_100", alias = "claude_gpt_percent")]
    pub claude_percent: i32,
    #[serde(default = "default_quota_reset", alias = "claude_gpt_reset")]
    pub claude_reset: String,
    #[serde(default)]
    pub claude_reset_at: Option<i64>,
    #[serde(default = "default_pct_100", alias = "claude_gpt_weekly_percent")]
    pub claude_weekly_percent: i32,
    #[serde(default = "default_weekly_reset", alias = "claude_gpt_weekly_reset")]
    pub claude_weekly_reset: String,
    #[serde(default)]
    pub claude_weekly_reset_at: Option<i64>,
    #[serde(default = "default_pct_100")]
    pub gemini_percent: i32,
    #[serde(default = "default_quota_reset")]
    pub gemini_reset: String,
    #[serde(default)]
    pub gemini_reset_at: Option<i64>,
    #[serde(default = "default_pct_100")]
    pub gemini_weekly_percent: i32,
    #[serde(default = "default_weekly_reset")]
    pub gemini_weekly_reset: String,
    #[serde(default)]
    pub gemini_weekly_reset_at: Option<i64>,
    #[serde(default = "default_status")]
    pub status: String, // "ACTIVE", "DISABLED", "ERROR", "QUOTA_RESERVE"
    pub is_active: bool,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub added_at: Option<u64>,
    #[serde(default)]
    pub device_profile: Option<DeviceProfile>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub available_models: Vec<AccountModelStatus>,
    #[serde(default)]
    pub auto_disabled_by_quota_reserve: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceProfile {
    pub machine_id: String,
    pub mac_machine_id: String,
    pub dev_device_id: String,
    pub sqm_id: String,
}

impl DeviceProfile {
    pub fn generate() -> Self {
        let random_hex_32 = uuid::Uuid::new_v4().simple().to_string();
        let machine_id = format!("{}{}", random_hex_32, uuid::Uuid::new_v4().simple());
        let dev_device_id = uuid::Uuid::new_v4().to_string();
        let mac_machine_id = uuid::Uuid::new_v4().to_string();
        let sqm_id = format!("{{{}}}", uuid::Uuid::new_v4().to_string().to_uppercase());

        Self {
            machine_id,
            mac_machine_id,
            dev_device_id,
            sqm_id,
        }
    }
}

impl Default for UpstreamAccount {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            provider: "antigravity".to_string(),
            base_url: "https://api.anthropic.com".to_string(),
            api_key: String::new(),
            fingerprint: "Google Antigravity Client (1.107.0)".to_string(),
            tier: "Pro".to_string(),
            quota_used: 0,
            quota_limit: 100_000,
            quota_reset: "4h 00m".to_string(),
            claude_percent: 100,
            claude_reset: "4h 00m".to_string(),
            claude_reset_at: None,
            claude_weekly_percent: 100,
            claude_weekly_reset: "7d 00h".to_string(),
            claude_weekly_reset_at: None,
            gemini_percent: 100,
            gemini_reset: "4h 00m".to_string(),
            gemini_reset_at: None,
            gemini_weekly_percent: 100,
            gemini_weekly_reset: "7d 00h".to_string(),
            gemini_weekly_reset_at: None,
            status: "ACTIVE".to_string(),
            is_active: true,
            error_message: None,
            refresh_token: None,
            project_id: None,
            added_at: None,
            device_profile: None,
            proxy_url: None,
            available_models: Vec::new(),
            auto_disabled_by_quota_reserve: false,
        }
    }
}

impl UpstreamAccount {
    pub fn is_pool_active(&self) -> bool {
        self.is_active && self.status != "ERROR"
    }

    pub fn available_percent(&self, cached: i32) -> i32 {
        if self.status == "ERROR" || cached <= 1 {
            0
        } else {
            cached.min(100)
        }
    }

    /// Returns true if the account has at least one usable model/family above the 1% phantom floor.
    pub fn has_usable_quota(&self) -> bool {
        if self.status == "ERROR" {
            return false;
        }
        (self.claude_percent > 1 && self.claude_weekly_percent > 1)
            || (self.gemini_percent > 1 && self.gemini_weekly_percent > 1)
            || self
                .available_models
                .iter()
                .any(|m| !m.disabled && m.remaining_fraction > 0.015)
    }

    /// Returns true if any recorded reset timestamp for this account has already elapsed.
    pub fn has_expired_reset(&self, now_secs: i64) -> bool {
        [
            self.claude_reset_at,
            self.claude_weekly_reset_at,
            self.gemini_reset_at,
            self.gemini_weekly_reset_at,
        ]
        .into_iter()
        .flatten()
        .any(|ts| ts <= now_secs)
    }
}

pub(crate) fn default_weekly_reset() -> String {
    "7d 00h".to_string()
}

pub(crate) fn default_pct_100() -> i32 {
    100
}

pub(crate) fn default_account_tier() -> String {
    "Pro".to_string()
}

pub(crate) fn default_quota_limit() -> u64 {
    100_000
}

pub(crate) fn default_quota_reset() -> String {
    "4h 00m".to_string()
}

pub(crate) fn default_status() -> String {
    "ACTIVE".to_string()
}

pub(crate) fn default_config_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

pub(crate) fn default_language() -> String {
    "en".to_string()
}

pub(crate) fn default_quota_view_mode() -> String {
    "both".to_string()
}

pub(crate) fn default_max_log_entries() -> usize {
    100
}

pub const VERSION_ANTIGRAVITY_LATEST: &str = crate::proxy::antigravity::OFFICIAL_HUB_VERSION;

pub(crate) fn default_spoof_platform() -> String {
    "AUTO".to_string()
}

pub(crate) fn default_spoof_ide_version() -> String {
    VERSION_ANTIGRAVITY_LATEST.to_string()
}
