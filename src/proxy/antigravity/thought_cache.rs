use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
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

fn persist_cache_snapshot(snapshot: ThoughtSignatureCache) {
    let task = move || {
        let path = cache_file_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
            if let Ok(json) = serde_json::to_string(&snapshot) {
                if let Ok(mut tmp) = tempfile::NamedTempFile::new_in(parent) {
                    if tmp.write_all(json.as_bytes()).is_ok() && tmp.flush().is_ok() {
                        let _ = tmp.persist(&path);
                    }
                }
            }
        }
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(task);
    } else if !cfg!(test) {
        task();
    }
}

static INSERT_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn record_thought_signature(call_id: &str, tool_name: &str, sig: &str) {
    if call_id.is_empty() || sig.is_empty() {
        return;
    }
    let count = INSERT_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let snapshot = {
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
        if count.is_multiple_of(10) {
            Some(cache.clone())
        } else {
            None
        }
    };
    if let Some(snap) = snapshot {
        persist_cache_snapshot(snap);
    }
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

