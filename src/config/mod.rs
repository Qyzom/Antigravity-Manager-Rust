pub mod models;
pub mod persistence;
pub mod quota;
pub mod types;

pub use types::*;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(crate) static CUSTOM_CONFIG_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub port: u16,
    pub host: String,
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub autostart: bool,
    pub portable_mode: bool,
    pub expose_reasoning_variants: bool, // Exposes (low), (medium), (high) model clones
    #[serde(default)]
    pub config_version: String,
    #[serde(default)]
    pub quota_show_hundredths: bool,
    #[serde(default, rename = "quota_display_mode", skip_serializing)]
    pub legacy_quota_display_mode: Option<String>,
    #[serde(default = "default_quota_view_mode")]
    pub quota_view_mode: String, // "both", "5hour", "weekly"
    #[serde(default)]
    pub hide_sidebar_brand: bool, // Collapses top brand in sidebar
    #[serde(default = "default_language")]
    pub language: String, // "en", "ru", "zh"
    #[serde(default = "default_max_log_entries")]
    pub max_log_entries: usize,
    #[serde(default = "default_true")]
    pub group_reasoning_clones: bool,
    #[serde(default = "default_routing_strategy")]
    pub routing_strategy: RoutingStrategy,
    #[serde(default)]
    pub cache_affinity_mode: CacheAffinityMode,
    #[serde(default = "default_session_ttl")]
    pub session_sticky_ttl_secs: u64,
    #[serde(default = "default_imbalance_threshold")]
    pub quota_imbalance_threshold: u32,
    #[serde(default = "default_true")]
    pub failover_on_429: bool,
    #[serde(default = "default_refresh_interval")]
    pub quota_refresh_interval_secs: u64,
    #[serde(default = "default_timeout")]
    pub request_timeout_secs: u64,
    #[serde(default = "default_heartbeat")]
    pub heartbeat_interval_secs: u64,
    #[serde(default = "default_fingerprint")]
    pub default_fingerprint: String,
    #[serde(default = "default_protection_threshold")]
    pub quota_protection_threshold: u8,
    #[serde(default = "default_true")]
    pub mcp_enabled: bool,
    #[serde(default = "default_mcp_search_max_results")]
    pub mcp_search_max_results: u32,
    #[serde(default = "default_true")]
    pub standardized_error_handling: bool,
    #[serde(default = "default_true")]
    pub lock_production_endpoints: bool,
    #[serde(default = "default_true")]
    pub cooldown_on_429: bool,
    #[serde(default = "default_cooldown_duration")]
    pub cooldown_duration_secs: u64,
    #[serde(default = "default_jitter_percent")]
    pub cooldown_jitter_percent: u8,
    #[serde(default = "default_spoof_platform")]
    pub spoof_platform: String,
    #[serde(default = "default_spoof_ide_version")]
    pub spoof_ide_version: String,
    #[serde(default = "default_spoof_arch")]
    pub spoof_arch: String,
    #[serde(default = "default_true")]
    pub auto_rotate_fp_on_limit: bool,
    #[serde(default = "default_true")]
    pub request_jitter: bool,
    #[serde(default = "default_active_refresh_mins")]
    pub active_account_refresh_mins: u32,
    #[serde(default = "default_pool_refresh_mins")]
    pub pool_account_refresh_mins: u32,
    #[serde(default = "default_jitter_percent")]
    pub cadence_jitter_percent: u8,
    #[serde(default = "default_true")]
    pub show_logs_tab: bool,
    #[serde(default = "default_true")]
    pub show_stats_tab: bool,
    #[serde(default = "default_true")]
    pub show_connectors_tab: bool,
    #[serde(default = "default_true")]
    pub enable_billing_emulation: bool,
    #[serde(default = "default_true")]
    pub check_updates_startup: bool,
    #[serde(default)]
    pub hide_unavailable_models: bool,
    /// When enabled, requests with no thinking (off/none) are sent as "low" thinking
    /// because the official Antigravity client has no "off" level. Optional spoofing aid.
    #[serde(default)]
    pub thinking_off_to_low: bool,
    #[serde(default = "default_true")]
    pub show_experimental_models: bool,
    #[serde(default = "default_true")]
    pub dash_show_metrics: bool,
    #[serde(default = "default_true")]
    pub dash_show_claude_quota: bool,
    #[serde(default = "default_true")]
    pub dash_show_gemini_quota: bool,
    #[serde(default = "default_true")]
    pub dash_show_nearest_reset: bool,
    /// Maximum simultaneous upstream requests allowed per Google account (0 = unlimited).
    #[serde(default = "default_max_concurrent_per_account")]
    pub max_concurrent_per_account: u32,
    /// Minimum randomized interval (ms, ±20% jitter) between requests on the same account.
    #[serde(default = "default_request_pacing_ms")]
    pub request_pacing_ms: u64,
    /// TLS/HTTP2 fingerprint emulation profile ("AUTO", "Chrome134", "Chrome135", "Chrome136").
    #[serde(default = "default_spoof_tls_profile")]
    pub spoof_tls_profile: String,
    /// Neutralizes third-party CLI agent names and billing headers in prompts/systemInstruction.
    #[serde(default = "default_true")]
    pub spoof_sanitize_client_markers: bool,
    /// Automatically folds systemInstruction into contents once on WAF-429 without Retry-After.
    #[serde(default = "default_true")]
    pub waf_429_fold_retry: bool,
    /// Explicitly unlocked by the user after reading the anti-fraud warning and 5s wait.
    #[serde(default)]
    pub spoofing_unlocked: bool,
    /// Sends `anthropic-beta: claude-code-20250219` header on Claude upstream requests.
    #[serde(default)]
    pub spoof_anthropic_beta: bool,
    /// Default maxOutputTokens injected for Claude requests when unspecified (64000 official).
    #[serde(default = "default_spoof_claude_max_tokens")]
    pub spoof_claude_max_tokens: u32,
    /// Derives FNV-1a negative-integer sessionId and deterministic UUIDv5-as-v4 conversationId.
    #[serde(default = "default_true")]
    pub spoof_session_id_fnv: bool,
    /// Prepend the coding assistant identity to chat system instructions.
    #[serde(default = "default_true")]
    pub spoof_prompt_prefix: bool,
    /// Injects skip_thought_signature_validator for Gemini / strips thoughtSignature for Claude.
    #[serde(default = "default_true")]
    pub spoof_thinking_signature: bool,
    /// Strips billing/telemetry markers (x-anthropic-billing-header, cc_version, cch, etc.) outside code fences.
    #[serde(default = "default_true")]
    pub spoof_strip_billing_markers: bool,
    /// Also applies prompt sanitizer rules to conversation `contents` text parts.
    #[serde(default = "default_true")]
    pub spoof_sanitize_prompt_contents: bool,
    /// Replacement token used when neutralizing 3rd-party CLI harness names in systemInstruction.
    #[serde(default = "default_spoof_sanitizer_replacement")]
    pub spoof_sanitizer_replacement: String,
    /// Comma or newline-separated custom literal strings to strip/neutralize outside code fences.
    #[serde(default)]
    pub spoof_custom_sanitizer_markers: String,
    /// Optional explicit Piper Changelist (`cl=...`) override for Hub User-Agent.
    #[serde(default)]
    pub spoof_hub_cl: String,
    /// Sets `datacollection_opt_in=true|false` in Hub User-Agent (unless overridden by env).
    #[serde(default)]
    pub spoof_datacollection_opt_in: bool,
    /// Optional full custom egress User-Agent override (must retain `antigravity` identity).
    #[serde(default)]
    pub spoof_custom_user_agent: String,
    /// Injects official `request.labels` (`model_enum`, `trajectory_id`, `used_claude*`, etc.).
    #[serde(default = "default_true")]
    pub spoof_inject_official_labels: bool,
    /// Strips unsupported JSON Schema keywords from `tools[].functionDeclarations`.
    #[serde(default = "default_true")]
    pub spoof_sanitize_tool_schemas: bool,
    /// Maximum inlineData images kept per request in sliding-window eviction (0 = unlimited).
    #[serde(default = "default_spoof_max_images")]
    pub spoof_max_images_per_request: u32,
    #[serde(default = "default_master_api_key")]
    pub master_api_key: String,
    pub accounts: Vec<UpstreamAccount>,
    pub active_account_id: Option<String>,
    pub models: Vec<ModelCatalogItem>,
    #[serde(default)]
    pub default_agent_model: Option<String>,
    #[serde(default)]
    pub web_search_models: Vec<String>,
    #[serde(default)]
    pub enabled_connectors: Vec<String>,
    #[serde(default = "default_reasoning_mode_val")]
    pub default_reasoning_mode: String,
    /// Optional wildcard allowlist for model IDs (empty = allow all).
    #[serde(default)]
    pub model_allowlist: Vec<String>,
    /// Start the local proxy server automatically on application launch (default: false).
    #[serde(default)]
    pub auto_start_proxy: bool,
    /// Upstream `requestType` mode for non-search/non-image requests: `"agent"` | `"standard"` | `"none"`.
    #[serde(default = "default_request_type_mode")]
    pub request_type_mode: String,
    /// Enable optional lightweight headless Web Admin UI at `/` and `/admin`.
    #[serde(default)]
    pub web_admin_enabled: bool,
    /// Public Base URL (e.g. from `AMR_BASE_URL`) for server/Docker mode endpoints and OAuth callback display.
    #[serde(default)]
    pub base_url: String,
    /// Salted SHA-256 hash of the Web Admin UI password (set via `AMR_ADMIN_PASSWORD` or UI).
    #[serde(default)]
    pub admin_password_hash: String,
    /// Log `/admin/api/*` and `/api/v1/*` requests into Traffic Logs.
    #[serde(default)]
    pub log_web_admin_requests: bool,
    /// Send desktop/system notifications on upstream unavailability or critical errors.
    #[serde(default = "default_true")]
    pub notify_on_errors: bool,
    /// Send desktop/system notifications when a new version is found.
    #[serde(default = "default_true")]
    pub notify_on_updates: bool,
    /// Send desktop/system notifications when quota drops below threshold (default: false).
    #[serde(default)]
    pub notify_on_low_quota: bool,
    /// Quota percentage threshold (0..100) for low quota warning notifications.
    #[serde(default = "default_notify_quota_threshold")]
    pub notify_quota_threshold: u8,
    /// Scope for low quota warning: `"active"` (working account) or `"overall"` (pool 5h & weekly).
    #[serde(default = "default_notify_quota_scope")]
    pub notify_quota_scope: String,
    /// Enable stepped counter animations for changing stats, quotas, and cooldowns (default: true).
    #[serde(default = "default_true")]
    pub animate_ui_numbers: bool,
    /// Automatically disable an account with `QUOTA_RESERVE` when neither model
    /// family (Claude or Gemini) has both its 5-hour and weekly quota above
    /// `quota_protection_threshold` (finishing any active request), and re-enable
    /// it when either family recovers above the threshold (default: true).
    #[serde(default = "default_true")]
    pub auto_quota_reserve_enabled: bool,
}

fn default_routing_strategy() -> RoutingStrategy {
    RoutingStrategy::Failover
}

fn default_notify_quota_threshold() -> u8 {
    20
}

fn default_notify_quota_scope() -> String {
    "active".to_string()
}

fn default_reasoning_mode_val() -> String {
    "off".to_string()
}

fn default_master_api_key() -> String {
    format!(
        "sk-amr-{}",
        uuid::Uuid::new_v4().simple()
    )
}

fn default_session_ttl() -> u64 {
    900
}

fn default_imbalance_threshold() -> u32 {
    25
}

fn default_true() -> bool {
    true
}

fn default_cooldown_duration() -> u64 {
    300
}

fn default_refresh_interval() -> u64 {
    300
}

fn default_timeout() -> u64 {
    120
}

fn default_heartbeat() -> u64 {
    12
}

fn default_fingerprint() -> String {
    "Google Antigravity Client (1.107.0)".to_string()
}

fn default_protection_threshold() -> u8 {
    10
}

fn default_mcp_search_max_results() -> u32 {
    5
}

fn default_active_refresh_mins() -> u32 {
    2
}

fn default_pool_refresh_mins() -> u32 {
    15
}

fn default_jitter_percent() -> u8 {
    15
}

fn default_spoof_arch() -> String {
    "AUTO".to_string()
}

fn default_max_concurrent_per_account() -> u32 {
    2
}

fn default_request_pacing_ms() -> u64 {
    250
}

fn default_spoof_tls_profile() -> String {
    "AUTO".to_string()
}

fn default_spoof_claude_max_tokens() -> u32 {
    64000
}

fn default_spoof_sanitizer_replacement() -> String {
    "the IDE".to_string()
}

fn default_spoof_max_images() -> u32 {
    8
}

fn default_request_type_mode() -> String {
    "agent".to_string()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            port: 8045,
            host: "127.0.0.1".to_string(),
            minimize_to_tray: true,
            autostart: false,
            portable_mode: false,
            expose_reasoning_variants: true,
            config_version: default_config_version(),
            quota_show_hundredths: false,
            legacy_quota_display_mode: None,
            quota_view_mode: "both".to_string(),
            hide_sidebar_brand: false,
            language: "en".to_string(),
            max_log_entries: 100,
            group_reasoning_clones: true,
            routing_strategy: RoutingStrategy::Failover,
            cache_affinity_mode: CacheAffinityMode::Balanced,
            session_sticky_ttl_secs: 900,
            quota_imbalance_threshold: 25,
            failover_on_429: true,
            quota_refresh_interval_secs: 300,
            request_timeout_secs: 120,
            heartbeat_interval_secs: 12,
            default_fingerprint: default_fingerprint(),
            quota_protection_threshold: 10,
            mcp_enabled: true,
            mcp_search_max_results: 5,
            standardized_error_handling: true,
            lock_production_endpoints: true,
            cooldown_on_429: true,
            cooldown_duration_secs: 300,
            cooldown_jitter_percent: 15,
            spoof_platform: "AUTO".to_string(),
            spoof_ide_version: VERSION_ANTIGRAVITY_LATEST.to_string(),
            spoof_arch: "AUTO".to_string(),
            auto_rotate_fp_on_limit: true,
            request_jitter: true,
            active_account_refresh_mins: 2,
            pool_account_refresh_mins: 15,
            cadence_jitter_percent: 15,
            show_logs_tab: true,
            show_stats_tab: true,
            show_connectors_tab: true,
            enable_billing_emulation: true,
            check_updates_startup: true,
            hide_unavailable_models: false,
            thinking_off_to_low: false,
            show_experimental_models: true,
            dash_show_metrics: true,
            dash_show_claude_quota: true,
            dash_show_gemini_quota: true,
            dash_show_nearest_reset: true,
            max_concurrent_per_account: default_max_concurrent_per_account(),
            request_pacing_ms: default_request_pacing_ms(),
            spoof_tls_profile: default_spoof_tls_profile(),
            spoof_sanitize_client_markers: true,
            waf_429_fold_retry: true,
            spoofing_unlocked: false,
            spoof_anthropic_beta: false,
            spoof_claude_max_tokens: default_spoof_claude_max_tokens(),
            spoof_session_id_fnv: true,
            spoof_prompt_prefix: true,
            spoof_thinking_signature: true,
            spoof_strip_billing_markers: true,
            spoof_sanitize_prompt_contents: true,
            spoof_sanitizer_replacement: default_spoof_sanitizer_replacement(),
            spoof_custom_sanitizer_markers: String::new(),
            spoof_hub_cl: String::new(),
            spoof_datacollection_opt_in: false,
            spoof_custom_user_agent: String::new(),
            spoof_inject_official_labels: true,
            spoof_sanitize_tool_schemas: true,
            spoof_max_images_per_request: default_spoof_max_images(),
            master_api_key: default_master_api_key(),
            accounts: Vec::new(),
            active_account_id: None,
            models: Vec::new(),
            default_agent_model: None,
            web_search_models: Vec::new(),
            enabled_connectors: Vec::new(),
            default_reasoning_mode: default_reasoning_mode_val(),
            model_allowlist: Vec::new(),
            auto_start_proxy: false,
            request_type_mode: default_request_type_mode(),
            web_admin_enabled: false,
            base_url: String::new(),
            admin_password_hash: String::new(),
            log_web_admin_requests: false,
            notify_on_errors: true,
            notify_on_updates: true,
            notify_on_low_quota: false,
            notify_quota_threshold: default_notify_quota_threshold(),
            notify_quota_scope: default_notify_quota_scope(),
            animate_ui_numbers: true,
            auto_quota_reserve_enabled: true,
        }
    }
}

impl AppConfig {
    /// Restore the same set of fields in Desktop and Web Admin, leaving accounts,
    /// access controls and unrelated proxy preferences unchanged.
    pub fn reset_spoofing_defaults(&mut self) {
        let def = AppConfig::default();
        self.lock_production_endpoints = def.lock_production_endpoints;
        self.spoof_anthropic_beta = def.spoof_anthropic_beta;
        self.spoof_session_id_fnv = def.spoof_session_id_fnv;
        self.spoof_prompt_prefix = def.spoof_prompt_prefix;
        self.spoof_thinking_signature = def.spoof_thinking_signature;
        self.spoof_claude_max_tokens = def.spoof_claude_max_tokens;
        self.spoof_platform = def.spoof_platform;
        self.spoof_ide_version = def.spoof_ide_version;
        self.spoof_arch = def.spoof_arch;
        self.spoof_tls_profile = def.spoof_tls_profile;
        self.request_type_mode = def.request_type_mode;
        self.waf_429_fold_retry = def.waf_429_fold_retry;
        self.spoof_sanitize_client_markers = def.spoof_sanitize_client_markers;
        self.cooldown_on_429 = def.cooldown_on_429;
        self.cooldown_duration_secs = def.cooldown_duration_secs;
        self.cooldown_jitter_percent = def.cooldown_jitter_percent;
        self.auto_rotate_fp_on_limit = def.auto_rotate_fp_on_limit;
        self.max_concurrent_per_account = def.max_concurrent_per_account;
        self.request_pacing_ms = def.request_pacing_ms;
        self.thinking_off_to_low = def.thinking_off_to_low;
        self.spoof_strip_billing_markers = def.spoof_strip_billing_markers;
        self.spoof_sanitize_prompt_contents = def.spoof_sanitize_prompt_contents;
        self.spoof_sanitizer_replacement = def.spoof_sanitizer_replacement;
        self.spoof_custom_sanitizer_markers = def.spoof_custom_sanitizer_markers;
        self.spoof_hub_cl = def.spoof_hub_cl;
        self.spoof_datacollection_opt_in = def.spoof_datacollection_opt_in;
        self.spoof_custom_user_agent = def.spoof_custom_user_agent;
        self.spoof_inject_official_labels = def.spoof_inject_official_labels;
        self.spoof_sanitize_tool_schemas = def.spoof_sanitize_tool_schemas;
        self.spoof_max_images_per_request = def.spoof_max_images_per_request;
    }

    /// Synchronizes all runtime spoofing & prompt-sanitizer atomics/locks from `self`.
    pub fn apply_runtime_spoofing(&self) {
        crate::proxy::antigravity::set_client_marker_sanitization_enabled(
            self.spoof_sanitize_client_markers,
        );
        crate::proxy::antigravity::set_strip_billing_markers_enabled(
            self.spoof_strip_billing_markers,
        );
        crate::proxy::antigravity::set_sanitize_prompt_contents_enabled(
            self.spoof_sanitize_prompt_contents,
        );
        crate::proxy::antigravity::set_sanitizer_replacement(&self.spoof_sanitizer_replacement);
        crate::proxy::antigravity::set_custom_sanitizer_markers(
            &self.spoof_custom_sanitizer_markers,
        );
        crate::proxy::antigravity::set_spoof_claude_max_tokens(self.spoof_claude_max_tokens);
        crate::proxy::antigravity::set_spoof_session_id_fnv_enabled(self.spoof_session_id_fnv);
        crate::proxy::antigravity::set_spoof_thinking_signature_enabled(
            self.spoof_thinking_signature,
        );
        crate::proxy::antigravity::set_spoof_inject_official_labels_enabled(
            self.spoof_inject_official_labels,
        );
        crate::proxy::antigravity::set_spoof_sanitize_tool_schemas_enabled(
            self.spoof_sanitize_tool_schemas,
        );
        crate::proxy::antigravity::set_spoof_max_images_per_request(
            self.spoof_max_images_per_request,
        );
        crate::proxy::antigravity::set_spoof_hub_cl(&self.spoof_hub_cl);
        crate::proxy::antigravity::set_spoof_datacollection_opt_in(
            self.spoof_datacollection_opt_in,
        );
        crate::proxy::antigravity::set_spoof_custom_user_agent(&self.spoof_custom_user_agent);
        crate::proxy::server::headers::set_spoof_anthropic_beta_enabled(
            self.spoof_anthropic_beta,
        );
        crate::proxy::antigravity::set_request_type_mode(&self.request_type_mode);
        crate::proxy::server::diagnostics::set_runtime_error_formatting(
            self.standardized_error_handling,
            &self.language,
        );
    }
}
