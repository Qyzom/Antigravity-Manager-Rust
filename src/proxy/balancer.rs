use crate::config::{AppConfig, CacheAffinityMode, RoutingStrategy, UpstreamAccount};
use crate::proxy::mappers::openai::OpenAIChatRequest;
use parking_lot::RwLock;
use serde_json::Value;
use std::collections::HashMap;
use std::hash::Hasher;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFamily {
    ClaudeOrGpt,
    Gemini,
}

impl ModelFamily {
    pub fn from_model(model: &str) -> Self {
        let m = model.to_lowercase();
        if m.contains("claude") || m.contains("gpt") || m.contains("o1") || m.contains("o3") {
            ModelFamily::ClaudeOrGpt
        } else {
            ModelFamily::Gemini
        }
    }
}

#[derive(Debug, Clone)]
pub enum RoutingError {
    NoAccounts,
    ModelNotAvailable { model: String },
    ClaudeQuotaExhausted { reset: String },
    GeminiQuotaExhausted { reset: String },
    AllCoolingDown { retry_after_secs: u64 },
}

impl std::fmt::Display for RoutingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAccounts => write!(f, "No active upstream accounts configured in AMR"),
            Self::ModelNotAvailable { model } => write!(
                f,
                "Model '{}' is not available on any active upstream account",
                model
            ),
            Self::ClaudeQuotaExhausted { reset } => write!(
                f,
                "Claude/GPT quota exhausted across all connected accounts (resets {})",
                reset
            ),
            Self::GeminiQuotaExhausted { reset } => write!(
                f,
                "Gemini quota exhausted across all connected accounts (resets {})",
                reset
            ),
            Self::AllCoolingDown { retry_after_secs } => {
                if *retry_after_secs > 0 {
                    write!(
                        f,
                        "All upstream accounts are currently cooling down after rate limits (retry in {}s)",
                        retry_after_secs
                    )
                } else {
                    write!(
                        f,
                        "All upstream accounts are currently cooling down after rate limits"
                    )
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthStage {
    Healthy,    // Level 0: 0 failures, fully active
    SoftPause,  // Level 1: 1 failure, ~3s pause (±15% jitter)
    Backoff,    // Level 2: 2 failures, ~15s pause (±15% jitter)
    Cooldown,   // Level 3: 3 failures, ~60s pause (±15% jitter)
    Quarantine, // Level 4+: 4+ failures, ~300s quarantine (±15% jitter)
    Probing,    // Timer expired, in trial probe mode (auto-heal on next success)
}

#[derive(Debug, Clone)]
pub struct AccountHealthRecord {
    pub failure_count: u32,
    pub cooldown_until: Option<Instant>,
    pub stage: HealthStage,
    pub total_failures: u64,
    pub total_successes: u64,
    pub last_failure_time: Option<Instant>,
    pub last_status_code: Option<u16>,
    pub last_failure_reason: Option<String>,
}

impl Default for AccountHealthRecord {
    fn default() -> Self {
        Self {
            failure_count: 0,
            cooldown_until: None,
            stage: HealthStage::Healthy,
            total_failures: 0,
            total_successes: 0,
            last_failure_time: None,
            last_status_code: None,
            last_failure_reason: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DetailedHealthStatus {
    pub stage: HealthStage,
    pub stage_level: u32,
    pub failure_count: u32,
    pub remaining_secs: Option<u64>,
    pub last_status_code: Option<u16>,
    pub last_failure_reason: Option<String>,
    pub total_failures: u64,
    pub total_successes: u64,
    pub is_cooling: bool,
}

#[derive(Debug)]
pub struct AccountSlotGuard {
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

type AccountSemaphoreMap = HashMap<String, (u32, Arc<tokio::sync::Semaphore>)>;

pub struct LoadBalancer {
    /// Active session pin mappings: session_id -> (account_id, last_access_time)
    session_bindings: Arc<RwLock<HashMap<String, (String, Instant)>>>,
    /// Cooldown tracker: account_id -> cooldown_expiry
    account_cooldowns: Arc<RwLock<HashMap<String, Instant>>>,
    /// Explicit quota exhaustion lockouts: "account_id" or "account_id:model" -> (unlock_instant, reason)
    /// Never bypassed by Probing or capped at 300s; cleared when expected reset elapses or on manual refresh.
    quota_lockouts: Arc<RwLock<HashMap<String, (Instant, String)>>>,
    /// Account health and adaptive exponential backoff tracker: account_id -> AccountHealthRecord
    account_health: Arc<RwLock<HashMap<String, AccountHealthRecord>>>,
    /// Single-probe guard for Probing accounts to prevent thundering herd on cooldown expiry
    probing_in_flight: Arc<RwLock<HashMap<String, Instant>>>,
    /// Per-account concurrency semaphores: account_id -> (configured_limit, semaphore)
    account_semaphores: Arc<RwLock<AccountSemaphoreMap>>,
    /// Per-account last scheduled dispatch instant for anti-burst request pacing
    last_dispatch_time: Arc<RwLock<HashMap<String, Instant>>>,
    /// Round-robin counter
    rr_counter: AtomicU64,
    /// Metrics
    total_routed: AtomicU64,
    cache_hits: AtomicU64,
    failover_rotations: AtomicU64,
}

impl Default for LoadBalancer {
    fn default() -> Self {
        Self::new()
    }
}

impl LoadBalancer {
    pub fn new() -> Self {
        Self {
            session_bindings: Arc::new(RwLock::new(HashMap::new())),
            account_cooldowns: Arc::new(RwLock::new(HashMap::new())),
            quota_lockouts: Arc::new(RwLock::new(HashMap::new())),
            account_health: Arc::new(RwLock::new(HashMap::new())),
            probing_in_flight: Arc::new(RwLock::new(HashMap::new())),
            account_semaphores: Arc::new(RwLock::new(HashMap::new())),
            last_dispatch_time: Arc::new(RwLock::new(HashMap::new())),
            rr_counter: AtomicU64::new(0),
            total_routed: AtomicU64::new(0),
            cache_hits: AtomicU64::new(0),
            failover_rotations: AtomicU64::new(0),
        }
    }

    /// Acquires a per-account concurrency slot and applies anti-burst pacing (±20% jitter).
    /// Prevents multi-agent bursts from hitting Google simultaneously on the same account.
    pub async fn acquire_account_slot(
        &self,
        account_id: &str,
        max_concurrent: u32,
        pacing_ms: u64,
    ) -> AccountSlotGuard {
        let permit = if max_concurrent > 0 {
            let sem = {
                let mut map = self.account_semaphores.write();
                match map.get(account_id) {
                    Some((limit, existing)) if *limit == max_concurrent => existing.clone(),
                    _ => {
                        let s = Arc::new(tokio::sync::Semaphore::new(max_concurrent as usize));
                        map.insert(account_id.to_string(), (max_concurrent, s.clone()));
                        s
                    }
                }
            };
            sem.acquire_owned().await.ok()
        } else {
            None
        };

        if pacing_ms > 0 {
            let wait_until = {
                let now = Instant::now();
                let jitter = 0.8 + fastrand::f64() * 0.4; // ±20% jitter
                let interval = std::time::Duration::from_millis(
                    ((pacing_ms as f64) * jitter).round().max(1.0) as u64,
                );
                let mut times = self.last_dispatch_time.write();
                let next_slot = match times.get(account_id) {
                    Some(&prev) if prev + interval > now => prev + interval,
                    _ => now,
                };
                times.insert(account_id.to_string(), next_slot);
                next_slot
            };
            let now = Instant::now();
            if wait_until > now {
                tokio::time::sleep(wait_until - now).await;
            }
        }

        AccountSlotGuard { _permit: permit }
    }

    /// Extract or compute a deterministic session fingerprint across multi-turn interactions
    pub fn extract_session_fingerprint(
        req: &OpenAIChatRequest,
        header_session_id: Option<&str>,
    ) -> String {
        // 1. Explicit header session ID
        if let Some(sid) = header_session_id {
            let trimmed = sid.trim();
            if !trimmed.is_empty() {
                return format!("hdr-{}", trimmed);
            }
        }

        // 2. Extra fields inside JSON request body
        if let Some(sid) = req.extra.get("session_id").and_then(|v| v.as_str()) {
            if !sid.trim().is_empty() {
                return format!("body-{}", sid.trim());
            }
        }
        if let Some(cid) = req.extra.get("conversation_id").and_then(|v| v.as_str()) {
            if !cid.trim().is_empty() {
                return format!("conv-{}", cid.trim());
            }
        }
        if let Some(user) = req.extra.get("user").and_then(|v| v.as_str()) {
            if !user.trim().is_empty() {
                return format!("usr-{}", user.trim());
            }
        }

        // 3. Multi-turn Conversation Hash:
        // Hash (System Prompt + First User Message). This guarantees that
        // Turn 1, Turn 2, ... Turn N of the same conversation produce the exact same session fingerprint!
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut found_user_msg = false;

        for msg in &req.messages {
            let content_str = match &msg.content {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let trimmed = content_str.trim();

            if msg.role == "system" || msg.role == "developer" {
                hasher.write(b"[sys]");
                hasher.write(trimmed.as_bytes());
            } else if msg.role == "user" && !found_user_msg && !trimmed.is_empty() {
                hasher.write(b"[user1]");
                hasher.write(trimmed.as_bytes());
                found_user_msg = true;
            }
        }

        if !found_user_msg {
            // Fallback: hash the last message
            if let Some(last) = req.messages.last() {
                let s = last.content.to_string();
                hasher.write(s.as_bytes());
            }
        }

        format!("ctx-{:016x}", hasher.finish())
    }

    /// Record a failure on an account (e.g. 429 Too Many Requests or 5xx).
    /// Advances through the adaptive exponential backoff ladder (3s -> 15s -> 60s -> quarantine)
    /// with randomized jitter (default ±15%) to prevent synthetic machine periodicities.
    pub fn record_failure(
        &self,
        account_id: &str,
        status_code: u16,
        max_quarantine_secs: u64,
        jitter_pct: u8,
    ) {
        self.record_failure_with_reason(
            account_id,
            status_code,
            max_quarantine_secs,
            jitter_pct,
            None,
        );
    }

    /// Record a failure with exact status code and descriptive reason.
    pub fn record_failure_with_reason(
        &self,
        account_id: &str,
        status_code: u16,
        max_quarantine_secs: u64,
        jitter_pct: u8,
        reason: Option<&str>,
    ) {
        self.record_failure_internal(
            account_id,
            status_code,
            max_quarantine_secs,
            jitter_pct,
            reason,
            None,
            false,
        );
    }

    /// Burst-safe rate limit recorder for live proxy requests:
    /// If the account is already cooling down (e.g. concurrent in-flight requests from the same burst),
    /// does NOT escalate `failure_count` further, and honors short upstream `retry_after_secs` hints.
    pub fn record_rate_limit_hit(
        &self,
        account_id: &str,
        status_code: u16,
        max_quarantine_secs: u64,
        jitter_pct: u8,
        reason: Option<&str>,
        retry_after_secs: Option<u64>,
    ) {
        self.record_failure_internal(
            account_id,
            status_code,
            max_quarantine_secs,
            jitter_pct,
            reason,
            retry_after_secs,
            true,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn record_failure_internal(
        &self,
        account_id: &str,
        status_code: u16,
        max_quarantine_secs: u64,
        jitter_pct: u8,
        reason: Option<&str>,
        retry_after_secs: Option<u64>,
        coalesce_burst: bool,
    ) {
        let now = Instant::now();
        let (expiry, _stage, _count) = {
            let mut health_map = self.account_health.write();
            let record = health_map.entry(account_id.to_string()).or_default();

            if coalesce_burst
                && record
                    .cooldown_until
                    .is_some_and(|until| until > now)
            {
                record.last_status_code = Some(status_code);
                if let Some(r) = reason {
                    record.last_failure_reason = Some(r.to_string());
                }
                return;
            }

            record.failure_count += 1;
            record.total_failures += 1;
            record.last_failure_time = Some(now);
            record.last_status_code = Some(status_code);
            if let Some(r) = reason {
                record.last_failure_reason = Some(r.to_string());
            } else if record.last_failure_reason.is_none() {
                record.last_failure_reason = Some(format!("HTTP {} error", status_code));
            }

            // Exponential Backoff Ladder:
            // Failure 1: ~3s (SoftPause)
            // Failure 2: ~15s (Backoff)
            // Failure 3: ~60s (Cooldown)
            // Failure 4+: max_quarantine_secs (Quarantine, clamped to min 30s)
            let (mut base_secs, mut stage) = match record.failure_count {
                1 => (3.0f64, HealthStage::SoftPause),
                2 => (15.0f64, HealthStage::Backoff),
                3 => (60.0f64, HealthStage::Cooldown),
                _ => (max_quarantine_secs.max(30) as f64, HealthStage::Quarantine),
            };

            // Explicit delays override the local ladder. Jitter must never shorten them.
            if let Some(hint) = retry_after_secs {
                let delay = hint.clamp(1, 30 * 86400);
                base_secs = delay as f64;
                stage = match delay {
                    ..=5 => HealthStage::SoftPause,
                    6..=20 => HealthStage::Backoff,
                    21..=90 => HealthStage::Cooldown,
                    _ => HealthStage::Quarantine,
                };
            }

            // Apply randomized jitter (e.g. ±15%)
            let jitter_ratio = (jitter_pct as f64).clamp(0.0, 50.0) / 100.0;
            let factor = 1.0 + (fastrand::f64() * 2.0 - 1.0) * jitter_ratio;
            let final_secs = if retry_after_secs.is_some() { base_secs } else { (base_secs * factor).max(1.0) };
            let expiry = now + std::time::Duration::from_secs_f64(final_secs);

            record.stage = stage;
            record.cooldown_until = Some(expiry);

            log::warn!(
                "[LoadBalancer] Account {} failure #{} (status: {}). Entering {:?} for {:.2}s (base: {:.0}s, jitter ±{}%) - Reason: {:?}",
                account_id, record.failure_count, status_code, stage, final_secs, base_secs, jitter_pct, record.last_failure_reason
            );

            (expiry, stage, record.failure_count)
        };

        // Mirror in legacy account_cooldowns for fast lookups
        {
            let mut cds = self.account_cooldowns.write();
            cds.insert(account_id.to_string(), expiry);
        }

        // Immediately unbind all sessions pinned to this account so next requests failover without delay
        self.clear_session_bindings(account_id);
        self.probing_in_flight.write().remove(account_id);

        self.failover_rotations.fetch_add(1, Ordering::Relaxed);
    }

    /// Update the failure reason on an account (e.g. once detailed upstream error body is parsed)
    pub fn update_failure_reason(&self, account_id: &str, status_code: u16, reason: &str) {
        let mut health_map = self.account_health.write();
        if let Some(record) = health_map.get_mut(account_id) {
            record.last_status_code = Some(status_code);
            record.last_failure_reason = Some(reason.to_string());
        }
    }

    /// Release a single-probe reservation when a trial probe finishes with a non-429/non-5xx error (e.g. network/401/403/400).
    pub fn clear_probing(&self, account_id: &str) {
        self.probing_in_flight.write().remove(account_id);
    }

    /// Clear all pinned sessions pointing to a specific account (e.g. on 401/403).
    pub fn clear_session_bindings(&self, account_id: &str) {
        let mut bindings = self.session_bindings.write();
        bindings.retain(|_, (acc_id, _)| acc_id != account_id);
    }

    /// Manually or automatically reset an account from quarantine/cooldown back to Healthy
    pub fn reset_health(&self, account_id: &str) {
        {
            let mut health_map = self.account_health.write();
            if let Some(record) = health_map.get_mut(account_id) {
                record.failure_count = 0;
                record.stage = HealthStage::Healthy;
                record.cooldown_until = None;
                record.last_failure_reason = None;
                record.last_status_code = None;
            }
        }
        let mut cds = self.account_cooldowns.write();
        cds.remove(account_id);
        self.clear_quota_lockouts_for_account(account_id);
        self.probing_in_flight.write().remove(account_id);
        log::info!(
            "[LoadBalancer] Health manually reset for account {}. Cooldown & quota lockouts cleared.",
            account_id
        );
    }

    /// Clear explicit quota lockouts for an account (e.g. on manual refresh).
    pub fn clear_quota_lockouts_for_account(&self, account_id: &str) {
        let prefix = format!("{}:", account_id);
        let mut lockouts = self.quota_lockouts.write();
        lockouts.retain(|k, _| k != account_id && !k.starts_with(&prefix));
    }

    /// Reconcile quota lockouts after an upstream quota sync:
    /// removes model-level lockouts for models that now report `remaining_fraction > 0.0`,
    /// and removes the account-level lockout if any non-disabled model has quota > 0.
    pub fn reconcile_synced_account_models(
        &self,
        account_id: &str,
        models: &[crate::config::AccountModelStatus],
    ) {
        let prefix = format!("{}:", account_id);
        let any_available = models
            .iter()
            .any(|m| !m.disabled && m.remaining_fraction > 0.0);
        let available_canons: std::collections::HashSet<String> = models
            .iter()
            .filter(|m| !m.disabled && m.remaining_fraction > 0.0)
            .map(|m| AppConfig::canonical_catalog_id(&m.id).to_ascii_lowercase())
            .collect();

        {
            let mut lockouts = self.quota_lockouts.write();
            lockouts.retain(|k, _| {
                if k == account_id {
                    return !any_available;
                }
                if let Some(model_canon) = k.strip_prefix(&prefix) {
                    return !available_canons.contains(&model_canon.to_ascii_lowercase());
                }
                true
            });
        }

        if any_available {
            self.account_cooldowns.write().remove(account_id);
            let mut health_map = self.account_health.write();
            if let Some(rec) = health_map.get_mut(account_id) {
                if rec.last_status_code == Some(429) {
                    rec.failure_count = 0;
                    rec.cooldown_until = None;
                    rec.stage = HealthStage::Healthy;
                    rec.last_failure_reason = None;
                }
            }
        }
    }

    /// Returns remaining seconds if this account (or specific model on this account) has an active
    /// explicit quota lockout that has not reached its expected reset time yet.
    pub fn get_quota_lockout_remaining_secs(
        &self,
        account_id: &str,
        model: Option<&str>,
    ) -> Option<u64> {
        let now = Instant::now();
        let lockouts = self.quota_lockouts.read();
        let mut max_rem: Option<u64> = None;

        if let Some((until, _)) = lockouts.get(account_id) {
            if *until > now {
                max_rem = Some(until.duration_since(now).as_secs().max(1));
            }
        }
        if let Some(m) = model {
            let canon = AppConfig::canonical_catalog_id(m);
            let key = format!("{}:{}", account_id, canon);
            if let Some((until, _)) = lockouts.get(&key) {
                if *until > now {
                    let rem = until.duration_since(now).as_secs().max(1);
                    max_rem = Some(max_rem.map_or(rem, |prev| prev.max(rem)));
                }
            }
        }
        max_rem
    }

    /// Record explicit quota exhaustion until `reset_secs` without capping at 300s and without
    /// entering early `Probing` before the expected reset time passes.
    pub fn record_quota_exhausted(
        &self,
        account_id: &str,
        model: Option<&str>,
        reset_secs: u64,
        reason: Option<&str>,
    ) {
        let now = Instant::now();
        let effective_secs = reset_secs.max(10);
        let expiry = now + std::time::Duration::from_secs(effective_secs);
        let reason_str = reason
            .unwrap_or("Quota exhausted until upstream reset")
            .to_string();

        let key = match model {
            Some(m) if !m.trim().is_empty() => {
                format!("{}:{}", account_id, AppConfig::canonical_catalog_id(m))
            }
            _ => account_id.to_string(),
        };

        {
            let mut lockouts = self.quota_lockouts.write();
            let keep_existing = lockouts
                .get(&key)
                .is_some_and(|(existing_until, _)| *existing_until > expiry);
            if !keep_existing {
                lockouts.insert(key.clone(), (expiry, reason_str.clone()));
            }
        }

        // Update account-wide health/cooldown only for account-wide lockouts so a single
        // exhausted model does not quarantine the entire account for other models.
        if model.is_none() {
            {
                let mut health_map = self.account_health.write();
                let record = health_map.entry(account_id.to_string()).or_default();
                record.total_failures += 1;
                record.failure_count = record.failure_count.max(3);
                record.last_failure_time = Some(now);
                record.last_status_code = Some(429);
                record.last_failure_reason = Some(reason_str.clone());
                record.stage = if effective_secs > 90 {
                    HealthStage::Quarantine
                } else {
                    HealthStage::Cooldown
                };
                if record.cooldown_until.is_none_or(|prev| prev < expiry) {
                    record.cooldown_until = Some(expiry);
                }
            }

            let mut cds = self.account_cooldowns.write();
            if cds.get(account_id).is_none_or(|prev| *prev < expiry) {
                cds.insert(account_id.to_string(), expiry);
            }
        }

        self.clear_session_bindings(account_id);
        self.probing_in_flight.write().remove(account_id);
        self.failover_rotations.fetch_add(1, Ordering::Relaxed);
        log::warn!(
            "[LoadBalancer] Quota exhausted lock set on '{}' for {}s - {}",
            key,
            effective_secs,
            reason_str
        );
    }

    /// Detect whether an upstream 429 body signals real quota bucket exhaustion (vs short RPM burst).
    pub fn is_quota_exhaustion_body(body: &str) -> bool {
        let lower = body.to_ascii_lowercase();
        lower.contains("quota_exhausted")
            || lower.contains("quotaresetdelay")
            || lower.contains("quotaresettimestamp")
            || lower.contains("insufficient_g1_credits")
            || lower.contains("insufficient_credits")
            || lower.contains("insufficient_quota")
            || lower.contains("individual quota reached")
            || lower.contains("exceeded your current quota")
            || lower.contains("quota exceeded")
    }

    /// Record successful response on an account.
    /// Auto-heals the account: resets the failure count and restores to Healthy stage.
    pub fn record_success(&self, account_id: &str) {
        let now = Instant::now();
        let has_active_quota_lock = {
            let lockouts = self.quota_lockouts.read();
            let prefix = format!("{}:", account_id);
            lockouts
                .iter()
                .any(|(k, (until, _))| (k == account_id || k.starts_with(&prefix)) && *until > now)
        };
        {
            let mut health_map = self.account_health.write();
            if let Some(record) = health_map.get_mut(account_id) {
                record.total_successes += 1;
                if !has_active_quota_lock
                    && (record.failure_count > 0 || record.stage != HealthStage::Healthy)
                {
                    log::info!(
                        "[LoadBalancer] Auto-Heal triggered for account {}: trial probe succeeded! Resetting failure counter (was {}) to 0. Restored to Healthy.",
                        account_id, record.failure_count
                    );
                    record.failure_count = 0;
                    record.stage = HealthStage::Healthy;
                    record.cooldown_until = None;
                    record.last_failure_reason = None;
                    record.last_status_code = None;
                }
            }
        }
        if !has_active_quota_lock {
            let mut cds = self.account_cooldowns.write();
            cds.remove(account_id);
        }
        self.probing_in_flight.write().remove(account_id);
    }

    /// Mark account in temporary cooldown on rate-limit (429) or transient 5xx error
    pub fn mark_cooldown(&self, account_id: &str, duration_secs: u64) {
        self.record_failure_with_reason(
            account_id,
            429,
            duration_secs,
            15,
            Some("Manual Cooldown (429)"),
        );
    }

    /// Retrieve live health status of an account: (HealthStage, failure_count, remaining_cooldown_secs)
    pub fn get_health_status(&self, account_id: &str) -> (HealthStage, u32, Option<u64>) {
        let now = Instant::now();
        let quota_rem = self.get_quota_lockout_remaining_secs(account_id, None);
        let health_map = self.account_health.read();
        if let Some(record) = health_map.get(account_id) {
            let cd_rem = record
                .cooldown_until
                .and_then(|until| (until > now).then(|| until.duration_since(now).as_secs().max(1)));
            let effective_rem = match (cd_rem, quota_rem) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if let Some(remaining) = effective_rem {
                let stage = if quota_rem.is_some() && record.stage == HealthStage::Healthy {
                    if remaining > 90 {
                        HealthStage::Quarantine
                    } else {
                        HealthStage::Cooldown
                    }
                } else {
                    record.stage
                };
                return (stage, record.failure_count.max(1), Some(remaining));
            } else if record.failure_count > 0 {
                // Timer has expired: account is in Probing stage (ready for 1 trial request)
                return (HealthStage::Probing, record.failure_count, None);
            }
        } else if let Some(remaining) = quota_rem {
            let stage = if remaining > 90 {
                HealthStage::Quarantine
            } else {
                HealthStage::Cooldown
            };
            return (stage, 1, Some(remaining));
        }
        (HealthStage::Healthy, 0, None)
    }

    /// Retrieve comprehensive health details for UI modals and diagnostics
    pub fn get_detailed_health(&self, account_id: &str) -> DetailedHealthStatus {
        let now = Instant::now();
        let quota_rem = self.get_quota_lockout_remaining_secs(account_id, None);
        let health_map = self.account_health.read();
        if let Some(record) = health_map.get(account_id) {
            let cd_rem = record.cooldown_until.and_then(|until| {
                if until > now {
                    Some(until.duration_since(now).as_secs().max(1))
                } else {
                    None
                }
            });
            let remaining = match (cd_rem, quota_rem) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let is_cooling = remaining.is_some();
            let effective_stage = if is_cooling {
                if record.stage == HealthStage::Healthy {
                    HealthStage::Cooldown
                } else {
                    record.stage
                }
            } else if record.failure_count > 0 {
                HealthStage::Probing
            } else {
                HealthStage::Healthy
            };
            let stage_level = match effective_stage {
                HealthStage::Healthy => 0,
                HealthStage::SoftPause => 1,
                HealthStage::Backoff => 2,
                HealthStage::Cooldown => 3,
                HealthStage::Quarantine => 4,
                HealthStage::Probing => 0,
            };
            DetailedHealthStatus {
                stage: effective_stage,
                stage_level,
                failure_count: record.failure_count,
                remaining_secs: remaining,
                last_status_code: record.last_status_code,
                last_failure_reason: record.last_failure_reason.clone(),
                total_failures: record.total_failures,
                total_successes: record.total_successes,
                is_cooling,
            }
        } else {
            DetailedHealthStatus {
                stage: HealthStage::Healthy,
                stage_level: 0,
                failure_count: 0,
                remaining_secs: None,
                last_status_code: None,
                last_failure_reason: None,
                total_failures: 0,
                total_successes: 0,
                is_cooling: false,
            }
        }
    }

    fn parse_duration_expr_secs(s: &str) -> Option<u64> {
        let trimmed = s.trim_start_matches([' ', '"', ':', '=']);
        // Support compound Google duration strings like "58h24m53s", "3h 12m", "42s", "500ms", or bare numbers
        let mut total_secs: f64 = 0.0;
        let mut matched_unit = false;
        let mut chars = trimmed.chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_whitespace() {
                chars.next();
                continue;
            }
            if !c.is_ascii_digit() && c != '.' {
                break;
            }
            let mut num_str = String::new();
            while let Some(&d) = chars.peek() {
                if d.is_ascii_digit() || d == '.' {
                    num_str.push(d);
                    chars.next();
                } else {
                    break;
                }
            }
            let val: f64 = num_str.parse().ok()?;
            while matches!(chars.peek(), Some(w) if w.is_ascii_whitespace()) {
                chars.next();
            }
            let mut unit = String::new();
            while let Some(&u) = chars.peek() {
                if u.is_ascii_alphabetic() {
                    unit.push(u.to_ascii_lowercase());
                    chars.next();
                } else {
                    break;
                }
            }
            match unit.as_str() {
                "d" | "day" | "days" => {
                    total_secs += val * 86400.0;
                    matched_unit = true;
                }
                "h" | "hr" | "hrs" | "hour" | "hours" => {
                    total_secs += val * 3600.0;
                    matched_unit = true;
                }
                "m" | "min" | "mins" | "minute" | "minutes" => {
                    total_secs += val * 60.0;
                    matched_unit = true;
                }
                "s" | "sec" | "secs" | "second" | "seconds" => {
                    total_secs += val;
                    matched_unit = true;
                }
                "ms" => {
                    total_secs += val / 1000.0;
                    matched_unit = true;
                }
                "" => {
                    if !matched_unit {
                        total_secs += val;
                    }
                    break;
                }
                _ => break,
            }
        }
        if total_secs > 0.0 {
            Some(total_secs.ceil() as u64)
        } else {
            None
        }
    }

    /// Extract retry/reset delay (in seconds) from upstream 429 error bodies,
    /// supporting Google `quotaResetDelay` ("58h24m53s"), `quotaResetTimeStamp` / `resetTime` (RFC3339),
    /// `retryDelay`, and natural-language reset messages.
    pub fn parse_retry_delay_secs(body: &str) -> Option<u64> {
        let lower = body.to_ascii_lowercase();

        // 1. Check RFC3339 timestamp fields first (most authoritative for quota resets)
        for ts_marker in [
            "\"quotaresettimestamp\":",
            "\"resettime\":",
            "\"reset_time\":",
        ] {
            if let Some(pos) = lower.find(ts_marker) {
                let rest = body[pos + ts_marker.len()..].trim_start_matches([' ', '"', ':']);
                let ts_str: String = rest
                    .chars()
                    .take_while(|c| !matches!(c, '"' | ',' | '}' | ']' | ' ' | '\n'))
                    .collect();
                if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&ts_str) {
                    let delta = dt.timestamp() - chrono::Utc::now().timestamp();
                    if delta > 0 {
                        return Some(delta as u64);
                    }
                }
            }
        }

        // 2. Check duration fields and text markers
        for marker in [
            "\"quotaresetdelay\":",
            "\"retrydelay\":",
            "\"retry_delay\":",
            "\"retry_after\":",
            "reset after ",
            "resets in ",
            "quota will reset in ",
            "retry after ",
            "retry in ",
            "try again in ",
        ] {
            if let Some(pos) = lower.find(marker) {
                let rest = &lower[pos + marker.len()..];
                if let Some(secs) = Self::parse_duration_expr_secs(rest) {
                    return Some(secs);
                }
            }
        }
        None
    }

    /// Select optimal upstream account with cache affinity, quota balancing, model capability, and failover
    pub fn select_account(
        &self,
        config: &AppConfig,
        target_model: &str,
        session_id: Option<&str>,
    ) -> Result<UpstreamAccount, RoutingError> {
        self.select_account_excluding(config, target_model, session_id, &[])
    }

    /// Select optimal upstream account while excluding already-attempted account IDs for failover.
    pub fn select_account_excluding(
        &self,
        config: &AppConfig,
        target_model: &str,
        session_id: Option<&str>,
        exclude_ids: &[String],
    ) -> Result<UpstreamAccount, RoutingError> {
        let now = Instant::now();
        self.total_routed.fetch_add(1, Ordering::Relaxed);

        let active_accounts: Vec<UpstreamAccount> = config
            .accounts
            .iter()
            .filter(|a| a.is_active && a.status != "ERROR" && !a.api_key.is_empty())
            .cloned()
            .collect();

        if active_accounts.is_empty() {
            return Err(RoutingError::NoAccounts);
        }

        let candidate_accounts: Vec<UpstreamAccount> = if exclude_ids.is_empty() {
            active_accounts.clone()
        } else {
            active_accounts
                .iter()
                .filter(|a| !exclude_ids.iter().any(|ex| ex == &a.id))
                .cloned()
                .collect()
        };

        if candidate_accounts.is_empty() {
            return Err(RoutingError::AllCoolingDown {
                retry_after_secs: 0,
            });
        }

        let family = ModelFamily::from_model(target_model);
        let target_canon = AppConfig::canonical_catalog_id(target_model);
        let is_virtual = matches!(target_model, "web-search" | "gemini-3.5-transcribe");

        let family_has_quota = |a: &UpstreamAccount| -> bool {
            match family {
                ModelFamily::ClaudeOrGpt => a.claude_percent > 0 && a.claude_weekly_percent > 0,
                ModelFamily::Gemini => a.gemini_percent > 0 && a.gemini_weekly_percent > 0,
            }
        };

        // 1. Check per-model quota when available_models is populated; fall back to family quota otherwise.
        // This prevents 0% on one model (e.g. gemini-pro or opus) from blocking other models (flash/sonnet) that still have quota.
        let mut any_account_has_model = false;
        let quota_eligible: Vec<UpstreamAccount> = candidate_accounts
            .iter()
            .filter(|a| {
                if is_virtual || a.available_models.is_empty() {
                    any_account_has_model = true;
                    return family_has_quota(a);
                }

                let (resolved_target, _) =
                    crate::proxy::router::resolve_model_with_effort(target_model, a, None);
                let resolved_canon = AppConfig::canonical_catalog_id(&resolved_target);

                let matching: Vec<_> = a
                    .available_models
                    .iter()
                    .filter(|m| {
                        let m_canon = AppConfig::canonical_catalog_id(&m.id);
                        m.id.eq_ignore_ascii_case(target_model)
                            || m_canon.eq_ignore_ascii_case(&target_canon)
                            || m.id.eq_ignore_ascii_case(&resolved_target)
                            || m_canon.eq_ignore_ascii_case(&resolved_canon)
                    })
                    .collect();

                if !matching.is_empty() {
                    any_account_has_model = true;
                    matching
                        .iter()
                        .any(|m| !m.disabled && m.remaining_fraction > 0.005)
                } else {
                    false
                }
            })
            .cloned()
            .collect();

        if quota_eligible.is_empty() {
            if !any_account_has_model {
                return Err(RoutingError::ModelNotAvailable {
                    model: target_model.to_string(),
                });
            }
            return match family {
                ModelFamily::ClaudeOrGpt => {
                    let reset = candidate_accounts
                        .iter()
                        .map(|a| a.claude_reset.as_str())
                        .next()
                        .unwrap_or("in 4h 00m");
                    Err(RoutingError::ClaudeQuotaExhausted {
                        reset: reset.to_string(),
                    })
                }
                ModelFamily::Gemini => {
                    let reset = candidate_accounts
                        .iter()
                        .map(|a| a.gemini_reset.as_str())
                        .next()
                        .unwrap_or("in 4h 00m");
                    Err(RoutingError::GeminiQuotaExhausted {
                        reset: reset.to_string(),
                    })
                }
            };
        }

        let model_eligible = quota_eligible;

        // 2. Evaluate Account Health, Explicit Quota Lockouts & Probing Eligibility
        let (healthy_zero_fail, probing_accounts, min_cd_secs) = {
            let health_map = self.account_health.read();
            let cds = self.account_cooldowns.read();
            let quota_locks = self.quota_lockouts.read();
            let mut zero_fail = Vec::new();
            let mut probing = Vec::new();
            let mut min_wait: Option<u64> = None;

            for acc in model_eligible {
                if !acc.is_active {
                    continue;
                }
                // Check explicit quota exhaustion lockout (account-wide or model-specific):
                // Never bypassed by Probing until expected reset time passes or manually refreshed.
                let (resolved_target, _) =
                    crate::proxy::router::resolve_model_with_effort(target_model, &acc, None);
                let resolved_canon = AppConfig::canonical_catalog_id(&resolved_target);
                let model_lock_key = format!("{}:{}", acc.id, target_canon);
                let resolved_lock_key = format!("{}:{}", acc.id, resolved_canon);
                let active_quota_wait = [
                    acc.id.as_str(),
                    model_lock_key.as_str(),
                    resolved_lock_key.as_str(),
                ]
                    .into_iter()
                    .filter_map(|k| quota_locks.get(k))
                    .filter(|(exp, _)| *exp > now)
                    .map(|(exp, _)| (*exp - now).as_secs().max(1))
                    .max();
                if let Some(rem) = active_quota_wait {
                    min_wait = Some(min_wait.map_or(rem, |w| w.min(rem)));
                    continue;
                }
                // Check if account is currently cooling down in ladder
                if let Some(exp) = cds.get(&acc.id) {
                    if *exp > now {
                        let rem = (*exp - now).as_secs().max(1);
                        min_wait = Some(min_wait.map_or(rem, |w| w.min(rem)));
                        continue; // Active backoff ladder cooldown: skip to protect account!
                    }
                }
                // If cooldown expired, check failure count and single-probe guard:
                if let Some(rec) = health_map.get(&acc.id) {
                    if rec.failure_count > 0 {
                        let in_flight = self
                            .probing_in_flight
                            .read()
                            .get(&acc.id)
                            .is_some_and(|t| now.duration_since(*t).as_secs() < 30);
                        if in_flight {
                            min_wait = Some(min_wait.map_or(1, |w| w.min(1)));
                            continue;
                        }
                        probing.push(acc);
                        continue;
                    }
                }
                zero_fail.push(acc);
            }
            (zero_fail, probing, min_wait.unwrap_or(0))
        };

        // Include expired-cooldown probing accounts alongside zero-fail accounts so they can
        // actually receive a trial request and auto-heal instead of starving forever.
        let probing_ids: std::collections::HashSet<String> =
            probing_accounts.iter().map(|a| a.id.clone()).collect();
        let mut healthy_accounts = healthy_zero_fail;
        if !probing_accounts.is_empty() {
            if healthy_accounts.is_empty() {
                log::info!("[LoadBalancer] All active accounts have prior failures; dispatching to trial probing account to test auto-heal");
            }
            healthy_accounts.extend(probing_accounts);
        }

        if healthy_accounts.is_empty() {
            return Err(RoutingError::AllCoolingDown {
                retry_after_secs: min_cd_secs,
            });
        }

        let fraction_to_pct = |f: f64| -> i32 {
            if f <= 0.005 {
                0
            } else {
                (f * 100.0).round() as i32
            }
        };

        let account_model_pct = |a: &UpstreamAccount| -> i32 {
            if !is_virtual && !a.available_models.is_empty() {
                let (resolved_target, _) =
                    crate::proxy::router::resolve_model_with_effort(target_model, a, None);
                let resolved_canon = AppConfig::canonical_catalog_id(&resolved_target);
                if let Some(best) = a
                    .available_models
                    .iter()
                    .filter(|m| {
                        let m_canon = AppConfig::canonical_catalog_id(&m.id);
                        !m.disabled
                            && (m.id.eq_ignore_ascii_case(target_model)
                                || m_canon.eq_ignore_ascii_case(&target_canon)
                                || m.id.eq_ignore_ascii_case(&resolved_target)
                                || m_canon.eq_ignore_ascii_case(&resolved_canon))
                    })
                    .map(|m| fraction_to_pct(m.remaining_fraction))
                    .max()
                {
                    return best;
                }
            }
            match family {
                ModelFamily::ClaudeOrGpt => a.claude_percent.min(a.claude_weekly_percent),
                ModelFamily::Gemini => a.gemini_percent.min(a.gemini_weekly_percent),
            }
        };

        // Apply Quota Protection Threshold:
        // Accounts with remaining quota <= threshold (default 10%) are held in reserve
        let threshold = config.quota_protection_threshold as i32;
        let above_threshold: Vec<UpstreamAccount> = healthy_accounts
            .iter()
            .filter(|a| account_model_pct(a) > threshold)
            .cloned()
            .collect();

        let pool = if !above_threshold.is_empty() {
            above_threshold
        } else {
            healthy_accounts
        };

        // 3. Unified selection across Failover, Cache Affinity, and Fallback so single-probe & pin rules apply consistently
        let ttl_secs = config.session_sticky_ttl_secs;
        let mode = config.cache_affinity_mode;
        let mut chosen_acc: Option<UpstreamAccount> = None;
        let mut skip_pin_update = false;

        if config.routing_strategy == RoutingStrategy::Failover {
            if let Some(active_id) = &config.active_account_id {
                chosen_acc = pool.iter().find(|a| &a.id == active_id).cloned();
            }
            if chosen_acc.is_none() {
                chosen_acc = pool.first().cloned();
            }
            skip_pin_update = true;
        } else if let Some(sid) = session_id {
            // Check existing session pin
            let existing_pin = {
                let bindings = self.session_bindings.read();
                bindings.get(sid).cloned()
            };

            if let Some((bound_id, last_access)) = existing_pin {
                let elapsed_secs = last_access.elapsed().as_secs();

                if elapsed_secs < ttl_secs {
                    if let Some(bound_acc) = pool.iter().find(|a| a.id == bound_id) {
                        let bound_rem = account_model_pct(bound_acc).max(0) as u64;

                        match mode {
                            CacheAffinityMode::CacheFirst => {
                                if bound_rem > 0 {
                                    self.cache_hits.fetch_add(1, Ordering::Relaxed);
                                    chosen_acc = Some(bound_acc.clone());
                                }
                            }
                            CacheAffinityMode::Balanced => {
                                if bound_rem > 0 {
                                    let max_other_rem = pool
                                        .iter()
                                        .filter(|a| a.id != bound_id)
                                        .map(|a| account_model_pct(a).max(0) as u64)
                                        .max()
                                        .unwrap_or(0);

                                    let delta = max_other_rem.saturating_sub(bound_rem);
                                    if (delta as u32) < config.quota_imbalance_threshold {
                                        self.cache_hits.fetch_add(1, Ordering::Relaxed);
                                        chosen_acc = Some(bound_acc.clone());
                                    } else {
                                        self.failover_rotations.fetch_add(1, Ordering::Relaxed);
                                    }
                                }
                            }
                            CacheAffinityMode::AggressiveSpread => {}
                        }
                    }
                }
            }
        }

        // 5. Fallback selection when no pin exists or pin was rotated
        let chosen_acc = match chosen_acc {
            Some(acc) => acc,
            None => match config.routing_strategy {
                RoutingStrategy::RoundRobin => {
                    let idx = (self.rr_counter.fetch_add(1, Ordering::Relaxed) as usize) % pool.len();
                    pool[idx].clone()
                }
                RoutingStrategy::QuotaAware | RoutingStrategy::Failover => pool
                    .iter()
                    .max_by_key(|a| account_model_pct(a))
                    .cloned()
                    .ok_or(RoutingError::NoAccounts)?,
            },
        };

        // Atomically claim single-probe slot if this account is under trial probe (prevents TOCTOU race)
        let chosen_acc = if probing_ids.contains(&chosen_acc.id) {
            let mut in_flight = self.probing_in_flight.write();
            let already_taken = in_flight
                .get(&chosen_acc.id)
                .is_some_and(|t| now.duration_since(*t).as_secs() < 30);
            if already_taken {
                if let Some(alt) = pool.into_iter().find(|a| {
                    a.id != chosen_acc.id
                        && (!probing_ids.contains(&a.id)
                            || !in_flight
                                .get(&a.id)
                                .is_some_and(|t| now.duration_since(*t).as_secs() < 30))
                }) {
                    if probing_ids.contains(&alt.id) {
                        in_flight.insert(alt.id.clone(), now);
                    }
                    alt
                } else {
                    return Err(RoutingError::AllCoolingDown {
                        retry_after_secs: 1,
                    });
                }
            } else {
                in_flight.insert(chosen_acc.id.clone(), now);
                chosen_acc
            }
        } else {
            chosen_acc
        };

        // Pin session to chosen account if session_id is present and not AggressiveSpread
        if !skip_pin_update {
            if let Some(sid) = session_id {
                if mode != CacheAffinityMode::AggressiveSpread {
                    let mut bindings = self.session_bindings.write();
                    if bindings.len() >= 10_000 && !bindings.contains_key(sid) {
                        bindings.retain(|_, (_, last_access)| {
                            now.duration_since(*last_access).as_secs() < 3600
                        });
                        if bindings.len() >= 10_000 {
                            bindings.clear();
                        }
                    }
                    bindings.insert(sid.to_string(), (chosen_acc.id.clone(), now));
                }
            }
        }

        Ok(chosen_acc)
    }

    /// Cleanup old expired sessions periodically
    pub fn cleanup_expired_sessions(&self, ttl_secs: u64) {
        let now = Instant::now();
        let mut bindings = self.session_bindings.write();
        bindings
            .retain(|_, (_, last_access)| now.duration_since(*last_access).as_secs() < ttl_secs);
    }

    /// Balancer Telemetry Metrics: (total_routed, cache_hits, failovers, hit_rate_pct, active_pins)
    pub fn get_metrics(&self) -> (u64, u64, u64, f64, usize) {
        let routed = self.total_routed.load(Ordering::Relaxed);
        let hits = self.cache_hits.load(Ordering::Relaxed);
        let failovers = self.failover_rotations.load(Ordering::Relaxed);
        let hit_rate = if routed > 0 {
            (hits as f64 / routed as f64) * 100.0
        } else {
            100.0
        };
        let active_pins = self.session_bindings.read().len();
        (routed, hits, failovers, hit_rate, active_pins)
    }
}
