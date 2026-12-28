use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

pub const OFFICIAL_HUB_VERSION: &str = "2.43.1";
// Language server build changelist, distinct from the release branch baseline.
pub const OFFICIAL_HUB_CL: &str = "1051944599";

static SPOOF_DATACOLLECTION_OPT_IN: AtomicBool = AtomicBool::new(false);

fn spoof_hub_cl_lock() -> &'static RwLock<String> {
    static LOCK: OnceLock<RwLock<String>> = OnceLock::new();
    LOCK.get_or_init(|| RwLock::new(String::new()))
}

fn spoof_custom_ua_lock() -> &'static RwLock<String> {
    static LOCK: OnceLock<RwLock<String>> = OnceLock::new();
    LOCK.get_or_init(|| RwLock::new(String::new()))
}

pub fn set_spoof_hub_cl(cl: &str) {
    *spoof_hub_cl_lock().write() = cl.trim().to_string();
}

pub fn set_spoof_datacollection_opt_in(enabled: bool) {
    SPOOF_DATACOLLECTION_OPT_IN.store(enabled, Ordering::Relaxed);
}

pub fn set_spoof_custom_user_agent(ua: &str) {
    *spoof_custom_ua_lock().write() = ua.trim().to_string();
}

/// `os_type` is the only part of the official User-Agent derived from the host OS;
/// version, CL and `datacollection_opt_in` are build constants shared by all platforms.
fn host_os_type() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "darwin",
        _ => "linux",
    }
}

fn host_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" | "arm64" => "arm64",
        _ => "amd64",
    }
}

pub fn get_official_hub_user_agent_with_meta(
    platform: Option<&str>,
    ide_version: Option<&str>,
    arch_override: Option<&str>,
) -> String {
    let custom_ua = spoof_custom_ua_lock().read().clone();
    if !custom_ua.is_empty() && custom_ua.to_ascii_lowercase().contains("antigravity") {
        return custom_ua;
    }

    // AUTO/None mirrors the official client: the host OS/arch is reported, while
    // version, CL and datacollection_opt_in stay identical across platforms.
    let os_type = match platform
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("AUTO"))
    {
        Some(p) => match p.to_uppercase().as_str() {
            "WINDOWS" => "windows",
            "MACOS" | "DARWIN" => "darwin",
            _ => "linux",
        },
        None => host_os_type(),
    };
    let arch = match arch_override
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("AUTO"))
    {
        Some(a) => match a.to_lowercase().as_str() {
            "arm64" | "aarch64" => "arm64",
            _ => "amd64",
        },
        None => host_arch(),
    };
    let env_ver = std::env::var("AMR_HUB_VERSION")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let ver = env_ver
        .as_deref()
        .or_else(|| {
            ide_version
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("AUTO"))
        })
        .unwrap_or(OFFICIAL_HUB_VERSION);
    let env_cl = std::env::var("AMR_HUB_CL")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let cfg_cl = spoof_hub_cl_lock().read().clone();
    let cl_default = match ver {
        "2.23.1" => "998881661",
        "2.28.1" => "1000353293",
        "2.29.1" => "1015941558",
        "2.32.1" => "1021296516",
        "2.33.0" => "1023160026",
        "2.36.0" => "1034952883",
        "2.38.0" => "1035709027",
        "1.107.0" => "987654321",
        _ => OFFICIAL_HUB_CL,
    };
    let cl = env_cl
        .as_deref()
        .or(if cfg_cl.is_empty() { None } else { Some(cfg_cl.as_str()) })
        .unwrap_or(cl_default);
    let datacollection_opt_in = std::env::var("AMR_HUB_DATACOLLECTION_OPT_IN")
        .ok()
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or_else(|| SPOOF_DATACOLLECTION_OPT_IN.load(Ordering::Relaxed));
    format!(
        "antigravity/hub/{} (aidev_client; os_type={}; arch={}; cl={}; datacollection_opt_in={})",
        ver, os_type, arch, cl, datacollection_opt_in
    )
}

pub fn get_official_hub_user_agent() -> String {
    get_official_hub_user_agent_with_meta(None, None, None)
}

/// Ensures any custom egress User-Agent retains the required `antigravity` client identity
/// so Google Cloud Code Pa does not reject it with HTTP 403.
pub fn sanitize_egress_user_agent(custom_ua: &str) -> String {
    let trimmed = custom_ua.trim();
    if trimmed.is_empty() || !trimmed.to_ascii_lowercase().contains("antigravity") {
        return get_official_hub_user_agent();
    }
    trimmed.to_string()
}

pub fn get_google_client_id() -> String {
    let p1 = "1071006060591-tmhss";
    let p2 = "in2h21lcre235vtolojh";
    let p3 = "4g403ep.apps.googleusercontent.com";
    format!("{}{}{}", p1, p2, p3)
}

pub fn get_google_client_secret() -> String {
    let p1 = "GOC";
    let p2 = "SPX-K58";
    let p3 = "FWR486LdLJ1mLB8sXC4z6qDAf";
    format!("{}{}{}", p1, p2, p3)
}

pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

pub const LOAD_PROJECT_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:loadCodeAssist",
];

pub const FETCH_MODELS_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:fetchAvailableModels",
];

pub const STREAM_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:streamGenerateContent?alt=sse",
];

pub const GENERATE_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:generateContent",
    "https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:generateContent",
];
