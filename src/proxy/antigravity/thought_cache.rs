use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

#[derive(Serialize, Deserialize, Default, Clone)]
struct ThoughtSignatureCache {
    by_call_id: HashMap<String, String>,
    call_id_to_name: HashMap<String, String>,
    order: VecDeque<String>,
}

fn cache_file_path() -> PathBuf {
    let cfg_path = crate::config::AppConfig::config_path();
    cfg_path
        .parent()
        .unwrap_or(&cfg_path)
        .join("thought_cache.json")
}

fn get_signature_cache() -> &'static RwLock<ThoughtSignatureCache> {
    static CACHE: OnceLock<RwLock<ThoughtSignatureCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let path = cache_file_path();
        let loaded = if path.exists() {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<ThoughtSignatureCache>(&s).ok())
        } else {
            None
        };
        RwLock::new(loaded.unwrap_or_default())
    })
}

fn write_cache_snapshot(snapshot: &ThoughtSignatureCache) {
    let path = cache_file_path();
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return;
    };
    if let Err(e) = std::fs::create_dir_all(parent) {
        log::warn!("Failed to create thought cache dir {:?}: {}", parent, e);
        return;
    }
    let json = match serde_json::to_string(snapshot) {
        Ok(j) => j,
        Err(e) => {
            log::warn!("Failed to serialize thought cache: {}", e);
            return;
        }
    };
    let mut tmp = match tempfile::NamedTempFile::new_in(parent) {
        Ok(t) => t,
        Err(e) => {
            log::warn!("Failed to create temp thought cache file: {}", e);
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
        log::warn!("Failed to write temp thought cache: {}", e);
        return;
    }
    if let Err(e) = tmp.flush() {
        log::warn!("Failed to flush temp thought cache: {}", e);
        return;
    }
    if let Err(e) = tmp.as_file().sync_all() {
        log::warn!("Failed to sync temp thought cache: {}", e);
        return;
    }
    if let Err(e) = tmp.persist(&path) {
        log::warn!("Failed to persist thought cache to {:?}: {}", path, e.error);
    }
}

static PENDING_SNAPSHOT: OnceLock<Mutex<Option<(u64, ThoughtSignatureCache)>>> = OnceLock::new();
static PERSIST_WORKER_RUNNING: AtomicBool = AtomicBool::new(false);

fn pending_snapshot() -> &'static Mutex<Option<(u64, ThoughtSignatureCache)>> {
    PENDING_SNAPSHOT.get_or_init(|| Mutex::new(None))
}

/// Coalescing background writer: persists the newest snapshot on a single
/// worker so out-of-order blocking tasks can never roll the cache back.
fn persist_cache_snapshot(snapshot: ThoughtSignatureCache, revision: u64) {
    {
        let mut pending = pending_snapshot().lock();
        if pending
            .as_ref()
            .is_none_or(|(pending_rev, _)| revision > *pending_rev)
        {
            *pending = Some((revision, snapshot));
        }
    }
    if PERSIST_WORKER_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }

    let run_worker = move || loop {
        let next = pending_snapshot().lock().take();
        if let Some((_, snap)) = next {
            write_cache_snapshot(&snap);
            continue;
        }
        PERSIST_WORKER_RUNNING.store(false, Ordering::Release);
        // Close the race where a producer enqueued right before the flag reset.
        if pending_snapshot().lock().is_some()
            && !PERSIST_WORKER_RUNNING.swap(true, Ordering::AcqRel)
        {
            continue;
        }
        break;
    };

    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(run_worker);
    } else if !cfg!(test) {
        run_worker();
    } else {
        PERSIST_WORKER_RUNNING.store(false, Ordering::Release);
        let _ = pending_snapshot().lock().take();
    }
}

static INSERT_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn record_thought_signature(call_id: &str, tool_name: &str, sig: &str) {
    if call_id.is_empty() || sig.is_empty() {
        return;
    }
    let (snapshot, revision) = {
        let mut cache = get_signature_cache().write();
        if !cache.by_call_id.contains_key(call_id) {
            while cache.order.len() >= 1000 {
                if let Some(oldest) = cache.order.pop_front() {
                    cache.by_call_id.remove(&oldest);
                    cache.call_id_to_name.remove(&oldest);
                } else {
                    break;
                }
            }
            cache.order.push_back(call_id.to_string());
        }
        cache.by_call_id.insert(call_id.to_string(), sig.to_string());
        if !tool_name.is_empty() {
            cache.call_id_to_name.insert(call_id.to_string(), tool_name.to_string());
        }
        let revision = INSERT_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
        (cache.clone(), revision)
    };
    persist_cache_snapshot(snapshot, revision);
}

pub fn get_thought_signature(call_id: &str) -> Option<String> {
    if call_id.is_empty() {
        return None;
    }
    let cache = get_signature_cache().read();
    cache.by_call_id.get(call_id).cloned()
}

pub fn get_thought_signature_and_name(call_id: &str) -> Option<(String, String)> {
    if call_id.is_empty() {
        return None;
    }
    let cache = get_signature_cache().read();
    let sig = cache.by_call_id.get(call_id)?;
    let name = cache
        .call_id_to_name
        .get(call_id)
        .cloned()
        .unwrap_or_else(|| "tool".to_string());
    Some((sig.clone(), name))
}

pub fn get_tool_name_for_call_id(call_id: &str) -> Option<String> {
    if call_id.is_empty() {
        return None;
    }
    let cache = get_signature_cache().read();
    cache.call_id_to_name.get(call_id).cloned()
}

