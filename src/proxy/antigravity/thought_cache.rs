use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::OnceLock;

struct ThoughtSignatureCache {
    by_call_id: HashMap<String, String>,
    call_id_to_name: HashMap<String, String>,
    order: std::collections::VecDeque<String>,
}

fn get_signature_cache() -> &'static RwLock<ThoughtSignatureCache> {
    static CACHE: OnceLock<RwLock<ThoughtSignatureCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        RwLock::new(ThoughtSignatureCache {
            by_call_id: HashMap::new(),
            call_id_to_name: HashMap::new(),
            order: std::collections::VecDeque::new(),
        })
    })
}

pub fn record_thought_signature(call_id: &str, tool_name: &str, sig: &str) {
    if call_id.is_empty() || sig.is_empty() {
        return;
    }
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

