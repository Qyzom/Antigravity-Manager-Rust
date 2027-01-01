use chrono::Local;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

fn log_file_mutex() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn stats_file_mutex() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn run_blocking_io(task: impl FnOnce() + Send + 'static) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(task);
    } else {
        task();
    }
}

const MAX_IN_MEMORY_LOG_BODY_BYTES: usize = 32 * 1024;
const MAX_IN_MEMORY_LOG_HEADERS_BYTES: usize = 8 * 1024;

fn truncate_for_memory(s: String, max_bytes: usize, label: &str) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n... [truncated {} ({} bytes total) in RAM; full payload saved to logs.jsonl]",
        &s[..end],
        label,
        s.len()
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogItem {
    pub id: String,
    pub time: String,
    #[serde(default)]
    pub timestamp_ms: i64,
    pub method: String,
    pub path: String,
    pub model: String,
    pub status: u16,
    pub tokens: u64,
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    #[serde(default)]
    pub thinking_tokens: u64,
    pub latency_ms: u64,
    #[serde(default)]
    pub account: String,
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default)]
    pub request_headers: String,
    #[serde(default)]
    pub request_body: String,
    #[serde(default)]
    pub response_body: String,
    #[serde(default)]
    pub error_msg: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogSummary {
    pub id: String,
    pub time: String,
    pub timestamp_ms: i64,
    pub method: String,
    pub path: String,
    pub model: String,
    pub status: u16,
    pub tokens: u64,
    pub latency_ms: u64,
    pub account: String,
    pub reasoning_effort: String,
    pub error_msg: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatSample {
    pub ts: i64,
    pub ok: bool,
    pub p: u64,
    pub c: u64,
    pub t: u64,
    pub ch: u64,
    pub tot: u64,
    pub lat: u64,
    pub fam: u8, // 1 = claude, 2 = gemini, 0 = other
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistentStats {
    pub total_requests: u64,
    pub successful_requests: u64,
    pub error_requests: u64,
    pub total_tokens: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    pub thinking_tokens: u64,
    #[serde(default)]
    pub claude_requests: u64,
    #[serde(default)]
    pub gemini_requests: u64,
    pub total_latency_ms: u64,
    pub max_latency_ms: u64,
    #[serde(default)]
    pub history: Vec<StatSample>,
}

pub fn format_with_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[derive(Clone, Debug)]
enum StatsStorage {
    ConfigDerived,
    Directory(PathBuf),
    MemoryOnly,
}

pub struct ProxyStats {
    pub total_requests: AtomicU64,
    pub successful_requests: AtomicU64,
    pub error_requests: AtomicU64,
    pub total_tokens: AtomicU64,
    pub prompt_tokens: AtomicU64,
    pub completion_tokens: AtomicU64,
    pub cached_tokens: AtomicU64,
    pub thinking_tokens: AtomicU64,
    pub claude_requests: AtomicU64,
    pub gemini_requests: AtomicU64,
    pub total_latency_ms: AtomicU64,
    pub max_latency_ms: AtomicU64,
    pub mcp_total_calls: AtomicU64,
    pub mcp_search_calls: AtomicU64,
    pub mcp_fetch_calls: AtomicU64,
    pub mcp_error_calls: AtomicU64,
    pub catalog_refreshes: AtomicU64,
    pub logging_enabled: AtomicBool,
    pub max_log_capacity: AtomicUsize,
    pub logs_version: AtomicU64,
    pub stats_version: AtomicU64,
    pub recent_logs: RwLock<VecDeque<LogItem>>,
    pub history: RwLock<VecDeque<StatSample>>,
    range_cache: RwLock<[Option<CachedRangeEntry>; 4]>,
    storage: StatsStorage,
    dirty: AtomicBool,
    last_save_ms: AtomicI64,
    latest_save_seq: Arc<AtomicU64>,
}

type CachedRangeEntry = (u64, u64, usize, i64, i64, i64, TimeRangeStats);

impl Default for ProxyStats {
    fn default() -> Self {
        Self::new()
    }
}

impl ProxyStats {
    pub fn new() -> Self {
        Self::create(StatsStorage::ConfigDerived)
    }

    pub fn with_dir(dir: PathBuf) -> Self {
        Self::create(StatsStorage::Directory(dir))
    }

    pub fn in_memory() -> Self {
        Self::create(StatsStorage::MemoryOnly)
    }

    fn create(storage: StatsStorage) -> Self {
        let stats = Self {
            total_requests: AtomicU64::new(0),
            successful_requests: AtomicU64::new(0),
            error_requests: AtomicU64::new(0),
            total_tokens: AtomicU64::new(0),
            prompt_tokens: AtomicU64::new(0),
            completion_tokens: AtomicU64::new(0),
            cached_tokens: AtomicU64::new(0),
            thinking_tokens: AtomicU64::new(0),
            claude_requests: AtomicU64::new(0),
            gemini_requests: AtomicU64::new(0),
            total_latency_ms: AtomicU64::new(0),
            max_latency_ms: AtomicU64::new(0),
            mcp_total_calls: AtomicU64::new(0),
            mcp_search_calls: AtomicU64::new(0),
            mcp_fetch_calls: AtomicU64::new(0),
            mcp_error_calls: AtomicU64::new(0),
            catalog_refreshes: AtomicU64::new(0),
            logging_enabled: AtomicBool::new(true),
            max_log_capacity: AtomicUsize::new(100),
            logs_version: AtomicU64::new(1),
            stats_version: AtomicU64::new(1),
            recent_logs: RwLock::new(VecDeque::with_capacity(500)),
            history: RwLock::new(VecDeque::with_capacity(5000)),
            range_cache: RwLock::new([None, None, None, None]),
            storage,
            dirty: AtomicBool::new(false),
            last_save_ms: AtomicI64::new(0),
            latest_save_seq: Arc::new(AtomicU64::new(0)),
        };

        // Try load previous stats from stats.json
        if let Some(loaded) = stats.load_persistent_stats() {
            stats
                .total_requests
                .store(loaded.total_requests, Ordering::Relaxed);
            stats
                .successful_requests
                .store(loaded.successful_requests, Ordering::Relaxed);
            stats
                .error_requests
                .store(loaded.error_requests, Ordering::Relaxed);
            stats
                .total_tokens
                .store(loaded.total_tokens, Ordering::Relaxed);
            stats
                .prompt_tokens
                .store(loaded.prompt_tokens, Ordering::Relaxed);
            stats
                .completion_tokens
                .store(loaded.completion_tokens, Ordering::Relaxed);
            stats
                .cached_tokens
                .store(loaded.cached_tokens, Ordering::Relaxed);
            stats
                .thinking_tokens
                .store(loaded.thinking_tokens, Ordering::Relaxed);
            stats
                .claude_requests
                .store(loaded.claude_requests, Ordering::Relaxed);
            stats
                .gemini_requests
                .store(loaded.gemini_requests, Ordering::Relaxed);
            stats
                .total_latency_ms
                .store(loaded.total_latency_ms, Ordering::Relaxed);
            stats
                .max_latency_ms
                .store(loaded.max_latency_ms, Ordering::Relaxed);
            if !loaded.history.is_empty() {
                let mut hist: VecDeque<StatSample> = loaded.history.into_iter().collect();
                while hist.len() > 5000 {
                    hist.pop_back();
                }
                *stats.history.write() = hist;
            }
        }

        stats
    }

    pub fn stats_file_path() -> PathBuf {
        let cfg_path = crate::config::AppConfig::config_path();
        cfg_path.parent().unwrap_or(&cfg_path).join("stats.json")
    }

    pub fn logs_file_path() -> PathBuf {
        let cfg_path = crate::config::AppConfig::config_path();
        cfg_path.parent().unwrap_or(&cfg_path).join("logs.jsonl")
    }

    fn resolve_stats_path(&self) -> Option<PathBuf> {
        match &self.storage {
            StatsStorage::ConfigDerived => Some(Self::stats_file_path()),
            StatsStorage::Directory(dir) => Some(dir.join("stats.json")),
            StatsStorage::MemoryOnly => None,
        }
    }

    fn resolve_logs_path(&self) -> Option<PathBuf> {
        match &self.storage {
            StatsStorage::ConfigDerived => Some(Self::logs_file_path()),
            StatsStorage::Directory(dir) => Some(dir.join("logs.jsonl")),
            StatsStorage::MemoryOnly => None,
        }
    }

    fn load_persistent_stats(&self) -> Option<PersistentStats> {
        let path = self.resolve_stats_path()?;
        if path.exists() {
            match std::fs::read_to_string(&path) {
                Ok(content) => match serde_json::from_str::<PersistentStats>(&content) {
                    Ok(parsed) => return Some(parsed),
                    Err(e) => {
                        log::warn!("Failed to parse stats at {:?}: {}", path, e);
                    }
                },
                Err(e) => {
                    log::warn!("Failed to read stats at {:?}: {}", path, e);
                }
            }
        }
        None
    }

    fn build_persistent_snapshot(&self) -> PersistentStats {
        PersistentStats {
            total_requests: self.total_requests.load(Ordering::Relaxed),
            successful_requests: self.successful_requests.load(Ordering::Relaxed),
            error_requests: self.error_requests.load(Ordering::Relaxed),
            total_tokens: self.total_tokens.load(Ordering::Relaxed),
            prompt_tokens: self.prompt_tokens.load(Ordering::Relaxed),
            completion_tokens: self.completion_tokens.load(Ordering::Relaxed),
            cached_tokens: self.cached_tokens.load(Ordering::Relaxed),
            thinking_tokens: self.thinking_tokens.load(Ordering::Relaxed),
            claude_requests: self.claude_requests.load(Ordering::Relaxed),
            gemini_requests: self.gemini_requests.load(Ordering::Relaxed),
            total_latency_ms: self.total_latency_ms.load(Ordering::Relaxed),
            max_latency_ms: self.max_latency_ms.load(Ordering::Relaxed),
            history: self.history.read().iter().cloned().collect(),
        }
    }

    fn write_snapshot_atomic(path: &std::path::Path, json: &str) {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        if let Err(e) = std::fs::create_dir_all(parent) {
            log::warn!("Failed to create stats directory {:?}: {}", parent, e);
            return;
        }
        let mut tmp = match tempfile::NamedTempFile::new_in(parent) {
            Ok(t) => t,
            Err(e) => {
                log::warn!("Failed to create temp stats file in {:?}: {}", parent, e);
                return;
            }
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = tmp
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        if let Err(e) = tmp.write_all(json.as_bytes()) {
            log::warn!("Failed to write temp stats file: {}", e);
            return;
        }
        if let Err(e) = tmp.flush() {
            log::warn!("Failed to flush temp stats file: {}", e);
            return;
        }
        if let Err(e) = tmp.as_file().sync_all() {
            log::warn!("Failed to sync temp stats file: {}", e);
            return;
        }
        if let Err(e) = tmp.persist(path) {
            log::warn!("Failed to persist stats to {:?}: {}", path, e.error);
        }
    }

    pub fn save_persistent_stats(&self) {
        if matches!(self.storage, StatsStorage::MemoryOnly) {
            return;
        }
        self.dirty.store(true, Ordering::Release);
        let now_ms = chrono::Utc::now().timestamp_millis();
        let prev = self.last_save_ms.load(Ordering::Relaxed);
        if (prev == 0 || now_ms.saturating_sub(prev) >= 1000)
            && self.dirty.swap(false, Ordering::AcqRel)
        {
            self.last_save_ms.store(now_ms, Ordering::Relaxed);
            self.enqueue_save_persistent_stats();
        }
    }

    pub fn flush_if_dirty(&self) {
        if matches!(self.storage, StatsStorage::MemoryOnly) {
            return;
        }
        if self.dirty.swap(false, Ordering::AcqRel) {
            self.last_save_ms
                .store(chrono::Utc::now().timestamp_millis(), Ordering::Relaxed);
            self.enqueue_save_persistent_stats();
        }
    }

    pub fn flush_sync(&self) {
        let Some(path) = self.resolve_stats_path() else {
            return;
        };
        let was_dirty = self.dirty.swap(false, Ordering::AcqRel);
        if !was_dirty && path.exists() {
            return;
        }
        self.last_save_ms
            .store(chrono::Utc::now().timestamp_millis(), Ordering::Relaxed);
        self.latest_save_seq.fetch_add(1, Ordering::AcqRel);
        let s = self.build_persistent_snapshot();
        if let Ok(json) = serde_json::to_string(&s) {
            let _guard = stats_file_mutex().lock();
            Self::write_snapshot_atomic(&path, &json);
        }
    }

    pub fn force_save_persistent_stats(&self) {
        if matches!(self.storage, StatsStorage::MemoryOnly) {
            return;
        }
        self.dirty.store(false, Ordering::Release);
        self.last_save_ms
            .store(chrono::Utc::now().timestamp_millis(), Ordering::Relaxed);
        self.enqueue_save_persistent_stats();
    }

    fn enqueue_save_persistent_stats(&self) {
        let Some(path) = self.resolve_stats_path() else {
            return;
        };
        let seq = self.latest_save_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let latest_seq = Arc::clone(&self.latest_save_seq);
        let s = self.build_persistent_snapshot();
        run_blocking_io(move || {
            let Ok(json) = serde_json::to_string(&s) else {
                return;
            };
            let _guard = stats_file_mutex().lock();
            if seq < latest_seq.load(Ordering::Acquire) {
                return;
            }
            Self::write_snapshot_atomic(&path, &json);
        });
    }

    pub fn reset_stats(&self) {
        self.total_requests.store(0, Ordering::Relaxed);
        self.successful_requests.store(0, Ordering::Relaxed);
        self.error_requests.store(0, Ordering::Relaxed);
        self.total_tokens.store(0, Ordering::Relaxed);
        self.prompt_tokens.store(0, Ordering::Relaxed);
        self.completion_tokens.store(0, Ordering::Relaxed);
        self.cached_tokens.store(0, Ordering::Relaxed);
        self.thinking_tokens.store(0, Ordering::Relaxed);
        self.claude_requests.store(0, Ordering::Relaxed);
        self.gemini_requests.store(0, Ordering::Relaxed);
        self.total_latency_ms.store(0, Ordering::Relaxed);
        self.max_latency_ms.store(0, Ordering::Relaxed);
        self.history.write().clear();
        self.stats_version.fetch_add(1, Ordering::Relaxed);
        *self.range_cache.write() = [None, None, None, None];
        self.force_save_persistent_stats();
    }

    pub fn record_thinking_tokens(&self, thinking_tokens: u64) {
        if thinking_tokens > 0 {
            self.thinking_tokens
                .fetch_add(thinking_tokens, Ordering::Relaxed);
            if let Some(latest) = self.history.write().front_mut() {
                if latest.t == 0 {
                    latest.t = thinking_tokens;
                }
            }
            self.stats_version.fetch_add(1, Ordering::Relaxed);
            self.save_persistent_stats();
        }
    }

    pub fn record_request(
        &self,
        method: &str,
        path: &str,
        model: &str,
        status: u16,
        tokens: u64,
        latency_ms: u64,
    ) {
        self.record_detailed_request(
            method,
            path,
            model,
            status,
            tokens,
            latency_ms,
            "Auto-Selected",
            "",
            "",
            "",
            "",
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_detailed_request(
        &self,
        method: &str,
        path: &str,
        model: &str,
        status: u16,
        tokens: u64,
        latency_ms: u64,
        account: &str,
        reasoning_effort: &str,
        request_headers: &str,
        request_body: &str,
        response_body: &str,
        error_msg: Option<&str>,
    ) {
        let prompt_est = (tokens as f64 * 0.45) as u64;
        let completion_est = (tokens as f64 * 0.40) as u64;
        self.record_detailed_request_exact(
            method,
            path,
            model,
            status,
            tokens,
            prompt_est,
            completion_est,
            latency_ms,
            account,
            reasoning_effort,
            request_headers,
            request_body,
            response_body,
            error_msg,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_detailed_request_exact(
        &self,
        method: &str,
        path: &str,
        model: &str,
        status: u16,
        tokens: u64,
        prompt_tokens: u64,
        completion_tokens: u64,
        latency_ms: u64,
        account: &str,
        reasoning_effort: &str,
        request_headers: &str,
        request_body: &str,
        response_body: &str,
        error_msg: Option<&str>,
    ) {
        self.record_detailed_request_full(
            method,
            path,
            model,
            status,
            tokens,
            prompt_tokens,
            completion_tokens,
            0,
            latency_ms,
            account,
            reasoning_effort,
            request_headers,
            request_body,
            response_body,
            error_msg,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_detailed_request_full(
        &self,
        method: &str,
        path: &str,
        model: &str,
        status: u16,
        tokens: u64,
        prompt_tokens: u64,
        completion_tokens: u64,
        cached_tokens: u64,
        latency_ms: u64,
        account: &str,
        reasoning_effort: &str,
        request_headers: &str,
        request_body: &str,
        response_body: &str,
        error_msg: Option<&str>,
    ) {
        self.total_requests.fetch_add(1, Ordering::Relaxed);
        if (200..300).contains(&status) {
            self.successful_requests.fetch_add(1, Ordering::Relaxed);
        } else {
            self.error_requests.fetch_add(1, Ordering::Relaxed);
        }

        self.total_tokens.fetch_add(tokens, Ordering::Relaxed);
        let thinking_est = tokens.saturating_sub(prompt_tokens + completion_tokens);
        self.prompt_tokens
            .fetch_add(prompt_tokens, Ordering::Relaxed);
        self.completion_tokens
            .fetch_add(completion_tokens, Ordering::Relaxed);
        self.cached_tokens
            .fetch_add(cached_tokens, Ordering::Relaxed);
        self.thinking_tokens
            .fetch_add(thinking_est, Ordering::Relaxed);
        let lower_model = model.to_lowercase();
        let fam = if lower_model.contains("claude") {
            self.claude_requests.fetch_add(1, Ordering::Relaxed);
            1u8
        } else if lower_model.contains("gemini") {
            self.gemini_requests.fetch_add(1, Ordering::Relaxed);
            2u8
        } else {
            0u8
        };

        self.total_latency_ms
            .fetch_add(latency_ms, Ordering::Relaxed);
        self.max_latency_ms.fetch_max(latency_ms, Ordering::Relaxed);

        let now_ts = chrono::Utc::now().timestamp_millis();
        {
            let mut hist = self.history.write();
            while hist.len() >= 5000 {
                hist.pop_back();
            }
            hist.push_front(StatSample {
                ts: now_ts,
                ok: (200..300).contains(&status),
                p: prompt_tokens,
                c: completion_tokens,
                t: thinking_est,
                ch: cached_tokens,
                tot: tokens,
                lat: latency_ms,
                fam,
            });
        }
        self.stats_version.fetch_add(1, Ordering::Relaxed);

        // Atomically persist stats to stats.json so recent requests are never lost on exit
        self.save_persistent_stats();

        if self.logging_enabled.load(Ordering::Relaxed) {
            let max_cap = self.max_log_capacity.load(Ordering::Relaxed).max(10);
            let item = LogItem {
                id: uuid::Uuid::new_v4().to_string(),
                time: Local::now().format("%H:%M:%S").to_string(),
                timestamp_ms: chrono::Utc::now().timestamp_millis(),
                method: method.to_string(),
                path: path.to_string(),
                model: model.to_string(),
                status,
                tokens,
                prompt_tokens,
                completion_tokens,
                cached_tokens,
                thinking_tokens: thinking_est,
                latency_ms,
                account: account.to_string(),
                reasoning_effort: reasoning_effort.to_string(),
                request_headers: request_headers.to_string(),
                request_body: request_body.to_string(),
                response_body: response_body.to_string(),
                error_msg: error_msg.map(|s| s.to_string()),
            };

            // Write to disk logs.jsonl with 50 MB rotation cap to prevent disk exhaustion
            if let Some(log_path) = self.resolve_logs_path() {
                let disk_item = item.clone();
                run_blocking_io(move || {
                    let Ok(line) = serde_json::to_string(&disk_item) else {
                        return;
                    };
                    let _guard = log_file_mutex().lock();
                    if let Some(parent) = log_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Ok(meta) = std::fs::metadata(&log_path) {
                        if meta.len() > 50 * 1024 * 1024 {
                            let backup = log_path.with_extension("jsonl.old");
                            let _ = std::fs::rename(&log_path, backup);
                        }
                    }
                    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log_path) {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
                        }
                        let _ = writeln!(file, "{}", line);
                    }
                });
            }

            // Cap in-memory ring-buffer payloads so large coding contexts/images
            // do not accumulate hundreds of MB of heap across 100+ recent logs.
            let mut item = item;
            item.request_headers = truncate_for_memory(
                item.request_headers,
                MAX_IN_MEMORY_LOG_HEADERS_BYTES,
                "headers",
            );
            item.request_body = truncate_for_memory(
                item.request_body,
                MAX_IN_MEMORY_LOG_BODY_BYTES,
                "request",
            );
            item.response_body = truncate_for_memory(
                item.response_body,
                MAX_IN_MEMORY_LOG_BODY_BYTES,
                "response",
            );

            // Write to in-memory ring buffer
            {
                let mut logs = self.recent_logs.write();
                while logs.len() >= max_cap {
                    logs.pop_back();
                }
                logs.push_front(item);
            }
            self.logs_version.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn get_metrics(&self) -> (u64, u64, u64) {
        let reqs = self.total_requests.load(Ordering::Relaxed);
        let tokens = self.total_tokens.load(Ordering::Relaxed);
        let total_lat = self.total_latency_ms.load(Ordering::Relaxed);
        let avg_lat = total_lat.checked_div(reqs).unwrap_or(0);
        (reqs, tokens, avg_lat)
    }

    pub fn get_detailed_stats(&self) -> (u64, u64, u64, u64, u64, u64, u64, u64) {
        let reqs = self.total_requests.load(Ordering::Relaxed);
        let success = self.successful_requests.load(Ordering::Relaxed);
        let errors = self.error_requests.load(Ordering::Relaxed);
        let prompt = self.prompt_tokens.load(Ordering::Relaxed);
        let completion = self.completion_tokens.load(Ordering::Relaxed);
        let thinking = self.thinking_tokens.load(Ordering::Relaxed);
        let total_lat = self.total_latency_ms.load(Ordering::Relaxed);
        let avg_lat = total_lat.checked_div(reqs).unwrap_or(0);
        let max_lat = self.max_latency_ms.load(Ordering::Relaxed);
        (
            reqs, success, errors, prompt, completion, thinking, avg_lat, max_lat,
        )
    }

    pub fn get_recent_logs(&self) -> Vec<LogItem> {
        let logs = self.recent_logs.read();
        logs.iter().cloned().collect()
    }

    pub fn get_recent_log_summaries(&self, limit: usize) -> Vec<LogSummary> {
        let logs = self.recent_logs.read();
        logs.iter()
            .take(limit)
            .map(|l| LogSummary {
                id: l.id.clone(),
                time: l.time.clone(),
                timestamp_ms: l.timestamp_ms,
                method: l.method.clone(),
                path: l.path.clone(),
                model: l.model.clone(),
                status: l.status,
                tokens: l.tokens,
                latency_ms: l.latency_ms,
                account: l.account.clone(),
                reasoning_effort: l.reasoning_effort.clone(),
                error_msg: l.error_msg.clone(),
            })
            .collect()
    }

    pub fn get_log_by_id(&self, id: &str) -> Option<LogItem> {
        let logs = self.recent_logs.read();
        logs.iter().find(|l| l.id == id).cloned()
    }

    /// Returns real latency percentiles (p50, p95, p99) in milliseconds computed from recent requests
    pub fn get_latency_percentiles(&self) -> (u64, u64, u64) {
        let mut latencies: Vec<u64> = {
            let hist = self.history.read();
            if !hist.is_empty() {
                hist.iter().map(|s| s.lat).collect()
            } else {
                let logs = self.recent_logs.read();
                logs.iter().map(|l| l.latency_ms).collect()
            }
        };
        if latencies.is_empty() {
            return (0, 0, 0);
        }
        latencies.sort_unstable();
        let len = latencies.len();
        let p50 = latencies[len * 50 / 100];
        let p95 = latencies[((len * 95) / 100).min(len - 1)];
        let p99 = latencies[((len * 99) / 100).min(len - 1)];
        (p50, p95, p99)
    }

    /// Computes real token cache hit rate percentage (and fallback to balancer hit rate if no token caching yet)
    pub fn get_token_cache_hit_rate(&self, balancer_hit_rate: f64) -> f64 {
        let cached = self.cached_tokens.load(Ordering::Relaxed);
        let prompt = self.prompt_tokens.load(Ordering::Relaxed);
        let total_prompt = prompt + cached;
        if total_prompt > 0 && cached > 0 {
            (cached as f64 / total_prompt as f64) * 100.0
        } else if balancer_hit_rate > 0.0 {
            balancer_hit_rate
        } else {
            0.0
        }
    }

    pub fn clear_logs(&self) {
        {
            let mut logs = self.recent_logs.write();
            logs.clear();
        }
        self.logs_version.fetch_add(1, Ordering::Relaxed);
        if let Some(log_path) = self.resolve_logs_path() {
            run_blocking_io(move || {
                let _guard = log_file_mutex().lock();
                let _ = std::fs::remove_file(log_path);
            });
        }
    }

    /// Computes statistics filtered by time range:
    /// 0 = Today (last 24h), 1 = 7 Days, 2 = 30 Days, 3 = All Time.
    pub fn get_stats_for_range(&self, range_index: i32, balancer_hit_rate: f64) -> TimeRangeStats {
        let slot = range_index.clamp(0, 3) as usize;
        let cur_ver = self.stats_version.load(Ordering::Relaxed);
        let hit_bits = balancer_hit_rate.to_bits();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (hist_len, front_ts, back_ts) = {
            let hist = self.history.read();
            (
                hist.len(),
                hist.front().map(|s| s.ts).unwrap_or(0),
                hist.back().map(|s| s.ts).unwrap_or(0),
            )
        };
        {
            let cache = self.range_cache.read();
            if let Some((ver, bits, len, fts, bts, cached_at, ref res)) = cache[slot] {
                let ttl_ok = slot == 3 || now_ms.saturating_sub(cached_at) < 2000;
                if ver == cur_ver
                    && bits == hit_bits
                    && len == hist_len
                    && fts == front_ts
                    && bts == back_ts
                    && ttl_ok
                {
                    return res.clone();
                }
            }
        }

        let computed = self.compute_stats_for_range(slot as i32, balancer_hit_rate, now_ms);
        {
            let mut cache = self.range_cache.write();
            cache[slot] = Some((
                cur_ver,
                hit_bits,
                hist_len,
                front_ts,
                back_ts,
                now_ms,
                computed.clone(),
            ));
        }
        computed
    }

    fn compute_stats_for_range(
        &self,
        range_index: i32,
        balancer_hit_rate: f64,
        now_ms: i64,
    ) -> TimeRangeStats {
        if range_index >= 3 {
            let (reqs, success, errors, prompt, comp, think, avg_lat, max_lat) =
                self.get_detailed_stats();
            let (p50, p95, p99) = self.get_latency_percentiles();
            let (claude_pct, gemini_pct) = {
                let mut cl = self.claude_requests.load(Ordering::Relaxed);
                let mut gm = self.gemini_requests.load(Ordering::Relaxed);
                if cl + gm == 0 {
                    let logs = self.recent_logs.read();
                    for l in logs.iter() {
                        let m = l.model.to_lowercase();
                        if m.contains("claude") {
                            cl += 1;
                        } else if m.contains("gemini") {
                            gm += 1;
                        }
                    }
                }
                if cl + gm > 0 {
                    let cp = ((cl as f64 / (cl + gm) as f64) * 100.0).round() as i32;
                    (cp, 100 - cp)
                } else {
                    (0, 0)
                }
            };
            let cache_hit_rate = if reqs > 0 {
                self.get_token_cache_hit_rate(balancer_hit_rate)
            } else {
                0.0
            };
            return TimeRangeStats {
                total_requests: reqs,
                successful_requests: success,
                error_requests: errors,
                prompt_tokens: prompt,
                completion_tokens: comp,
                thinking_tokens: think,
                total_tokens: self.total_tokens.load(Ordering::Relaxed),
                avg_latency_ms: avg_lat,
                max_latency_ms: max_lat,
                p50_latency_ms: p50,
                p95_latency_ms: p95,
                p99_latency_ms: p99,
                cache_hit_rate,
                claude_pct,
                gemini_pct,
            };
        }

        let window_ms: i64 = match range_index {
            0 => 24 * 3600 * 1000,
            1 => 7 * 24 * 3600 * 1000,
            _ => 30 * 24 * 3600 * 1000,
        };
        let cutoff_ms = now_ms - window_ms;

        let mut reqs = 0u64;
        let mut success = 0u64;
        let mut errors = 0u64;
        let mut prompt = 0u64;
        let mut comp = 0u64;
        let mut think = 0u64;
        let mut cached = 0u64;
        let mut total_tok = 0u64;
        let mut total_lat = 0u64;
        let mut max_lat = 0u64;
        let mut latencies: Vec<u64> = Vec::new();
        let mut cl = 0u64;
        let mut gm = 0u64;

        let hist = self.history.read();
        if !hist.is_empty() {
            for s in hist.iter() {
                if s.ts <= 0 || s.ts < cutoff_ms {
                    continue;
                }
                reqs += 1;
                if s.ok {
                    success += 1;
                } else {
                    errors += 1;
                }
                prompt += s.p;
                comp += s.c;
                think += s.t;
                cached += s.ch;
                total_tok += s.tot;
                total_lat += s.lat;
                if s.lat > max_lat {
                    max_lat = s.lat;
                }
                latencies.push(s.lat);
                if s.fam == 1 {
                    cl += 1;
                } else if s.fam == 2 {
                    gm += 1;
                }
            }
        } else {
            let logs = self.recent_logs.read();
            for l in logs.iter() {
                if l.timestamp_ms <= 0 || l.timestamp_ms < cutoff_ms {
                    continue;
                }
                reqs += 1;
                if (200..300).contains(&l.status) {
                    success += 1;
                } else {
                    errors += 1;
                }
                prompt += l.prompt_tokens;
                comp += l.completion_tokens;
                think += l.thinking_tokens;
                cached += l.cached_tokens;
                total_tok += l.tokens;
                total_lat += l.latency_ms;
                if l.latency_ms > max_lat {
                    max_lat = l.latency_ms;
                }
                latencies.push(l.latency_ms);
                let m = l.model.to_lowercase();
                if m.contains("claude") {
                    cl += 1;
                } else if m.contains("gemini") {
                    gm += 1;
                }
            }
        }

        let avg_lat = total_lat.checked_div(reqs).unwrap_or(0);
        let (p50, p95, p99) = if latencies.is_empty() {
            (0, 0, 0)
        } else {
            latencies.sort_unstable();
            let len = latencies.len();
            (
                latencies[len * 50 / 100],
                latencies[((len * 95) / 100).min(len - 1)],
                latencies[((len * 99) / 100).min(len - 1)],
            )
        };
        let (claude_pct, gemini_pct) = if cl + gm > 0 {
            let cp = ((cl as f64 / (cl + gm) as f64) * 100.0).round() as i32;
            (cp, 100 - cp)
        } else {
            (0, 0)
        };
        let total_prompt = prompt + cached;
        let cache_hit_rate = if total_prompt > 0 && cached > 0 {
            (cached as f64 / total_prompt as f64) * 100.0
        } else if reqs > 0 && balancer_hit_rate > 0.0 {
            balancer_hit_rate
        } else {
            0.0
        };

        TimeRangeStats {
            total_requests: reqs,
            successful_requests: success,
            error_requests: errors,
            prompt_tokens: prompt,
            completion_tokens: comp,
            thinking_tokens: think,
            total_tokens: total_tok,
            avg_latency_ms: avg_lat,
            max_latency_ms: max_lat,
            p50_latency_ms: p50,
            p95_latency_ms: p95,
            p99_latency_ms: p99,
            cache_hit_rate,
            claude_pct,
            gemini_pct,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TimeRangeStats {
    pub total_requests: u64,
    pub successful_requests: u64,
    pub error_requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub thinking_tokens: u64,
    pub total_tokens: u64,
    pub avg_latency_ms: u64,
    pub max_latency_ms: u64,
    pub p50_latency_ms: u64,
    pub p95_latency_ms: u64,
    pub p99_latency_ms: u64,
    pub cache_hit_rate: f64,
    pub claude_pct: i32,
    pub gemini_pct: i32,
}
