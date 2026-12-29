//! Official Antigravity model metadata.
//!
//! The values below are the exact `model`, `thinkingLevel` and `maxOutputTokens`
//! fields returned by Cloud Code PA `fetchAvailableModels`, checked against
//! a live catalog with the 2.43.1 profile. They are used to emit `labels.model_enum`
//! and `generationConfig` the real client produces.
//!
//! The static table is a fallback for the window before the first live catalog
//! fetch completes (and for offline/unit-test use). [`set_official_model_catalog`]
//! replaces it with the live per-account catalog as soon as it is available.

use parking_lot::RwLock;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficialModelMeta {
    /// Official enum emitted verbatim as `labels.model_enum`.
    pub model_enum: String,
    /// Catalog `thinkingLevel`: 1 = LOW, 2 = MEDIUM, 3 = HIGH, 100 = XHIGH.
    pub thinking_level: Option<i32>,
    /// Catalog `maxOutputTokens` for the model.
    pub max_output_tokens: Option<u32>,
}

impl OfficialModelMeta {
    fn new(model_enum: &str, thinking_level: Option<i32>, max_output_tokens: Option<u32>) -> Self {
        Self {
            model_enum: model_enum.to_string(),
            thinking_level,
            max_output_tokens,
        }
    }
}

/// Fallback metadata only. Account discovery controls availability.
const BUILTIN_CATALOG: &[(&str, &str, Option<i32>, Option<u32>)] = &[
    (
        "claude-opus-5-5",
        "MODEL_PLACEHOLDER_M538",
        Some(2),
        Some(128_000),
    ),
    (
        "claude-sonnet-5-5",
        "MODEL_PLACEHOLDER_M539",
        Some(2),
        Some(128_000),
    ),
    (
        "gemini-2.5-flash",
        "MODEL_GOOGLE_GEMINI_2_5_FLASH",
        Some(1),
        Some(65_535),
    ),
    (
        "gemini-2.5-flash-lite",
        "MODEL_GOOGLE_GEMINI_2_5_FLASH_LITE",
        Some(1),
        Some(65_535),
    ),
    (
        "gemini-2.5-flash-thinking",
        "MODEL_GOOGLE_GEMINI_2_5_FLASH_THINKING",
        Some(1),
        Some(65_535),
    ),
    (
        "gemini-3-flash",
        "MODEL_PLACEHOLDER_M18",
        Some(3),
        Some(65_536),
    ),
    (
        "gemini-3.1-flash-image",
        "MODEL_PLACEHOLDER_M21",
        None,
        Some(65_536),
    ),
    (
        "gemini-3.1-flash-lite",
        "MODEL_PLACEHOLDER_M50",
        Some(1),
        Some(65_535),
    ),
    (
        "gemini-3.5-flash-lite",
        "MODEL_PLACEHOLDER_M198",
        Some(1),
        Some(65_535),
    ),
    (
        "gemini-3.8-flash-tiered",
        "MODEL_PLACEHOLDER_M322",
        Some(3),
        Some(65_536),
    ),
    (
        "gemini-4-carbon",
        "MODEL_PLACEHOLDER_M670",
        Some(2),
        Some(262_144),
    ),
    (
        "gemini-4-hydrogen-high",
        "MODEL_PLACEHOLDER_M525",
        Some(3),
        Some(262_144),
    ),
    (
        "gemini-4-hydrogen-low",
        "MODEL_PLACEHOLDER_M527",
        Some(1),
        Some(262_144),
    ),
    (
        "gemini-4-hydrogen-medium",
        "MODEL_PLACEHOLDER_M526",
        Some(2),
        Some(262_144),
    ),
    (
        "gemini-4-hydrogen-sonar",
        "MODEL_PLACEHOLDER_M578",
        Some(1),
        Some(65_536),
    ),
    (
        "gemini-4-hydrogen-tiered-high",
        "MODEL_PLACEHOLDER_M530",
        Some(3),
        Some(262_144),
    ),
    (
        "gemini-4-hydrogen-tiered-xhigh",
        "MODEL_PLACEHOLDER_M531",
        Some(100),
        Some(262_144),
    ),
    (
        "gemini-4-hydrogen-xhigh",
        "MODEL_PLACEHOLDER_M528",
        Some(100),
        Some(262_144),
    ),
    (
        "gemini-4-neon",
        "MODEL_PLACEHOLDER_M536",
        Some(2),
        Some(262_144),
    ),
    (
        "gemini-helium-low",
        "MODEL_PLACEHOLDER_M558",
        Some(1),
        Some(262_144),
    ),
    (
        "gemini-helium-medium",
        "MODEL_PLACEHOLDER_M557",
        Some(2),
        Some(262_144),
    ),
    (
        "gemini-helium-high",
        "MODEL_PLACEHOLDER_M556",
        Some(3),
        Some(262_144),
    ),
    (
        "gemini-helium-xhigh",
        "MODEL_PLACEHOLDER_M559",
        Some(100),
        Some(262_144),
    ),
    (
        "gemini-helium-tiered-high",
        "MODEL_PLACEHOLDER_M561",
        Some(3),
        Some(262_144),
    ),
    (
        "gemini-helium-tiered-xhigh",
        "MODEL_PLACEHOLDER_M562",
        Some(100),
        Some(262_144),
    ),
    (
        "gemini-nano-banana-3",
        "MODEL_PLACEHOLDER_M470",
        None,
        Some(65_536),
    ),
    (
        "tab_flash_lite_preview",
        "MODEL_PLACEHOLDER_M19",
        None,
        Some(4_096),
    ),
    (
        "tab_jump_flash_lite_preview",
        "MODEL_PLACEHOLDER_M28",
        None,
        Some(4_096),
    ),
];

fn normalize_key(model: &str) -> String {
    let lower = model.trim().to_ascii_lowercase();
    lower
        .strip_suffix("-disabled")
        .map(str::to_string)
        .unwrap_or(lower)
}

fn live_catalog() -> &'static RwLock<HashMap<String, OfficialModelMeta>> {
    static CATALOG: OnceLock<RwLock<HashMap<String, OfficialModelMeta>>> = OnceLock::new();
    CATALOG.get_or_init(|| RwLock::new(HashMap::new()))
}

fn builtin_meta(model: &str) -> Option<OfficialModelMeta> {
    let key = normalize_key(model);
    BUILTIN_CATALOG
        .iter()
        .find(|(id, _, _, _)| *id == key)
        .map(|(_, enum_id, level, max_out)| OfficialModelMeta::new(enum_id, *level, *max_out))
}

/// Compatibility aliases for model names AMR accepts locally but which are not
/// present in the fallback catalog (legacy Claude 4.6, effort-suffixed
/// 3.8-flash aliases, internal Argon names).
fn alias_meta(key: &str) -> Option<OfficialModelMeta> {
    if key.contains("claude-sonnet-4-6") {
        // Legacy enum kept for accounts that still expose Claude 4.6.
        Some(OfficialModelMeta::new(
            "MODEL_PLACEHOLDER_M35",
            None,
            Some(64_000),
        ))
    } else if key.contains("claude-opus-4-6") {
        Some(OfficialModelMeta::new(
            "MODEL_PLACEHOLDER_M26",
            None,
            Some(64_000),
        ))
    } else if key.starts_with("gemini-3.8-flash") {
        builtin_meta("gemini-3.8-flash-tiered")
    } else if key.starts_with("gemini-3.1-pro") || key.starts_with("gemini-3-pro") {
        builtin_meta("gemini-4-hydrogen-tiered-high")
    } else if key.starts_with("gemini-4-argon") {
        if key.ends_with("-low") {
            builtin_meta("gemini-4-hydrogen-low")
        } else if key.ends_with("-high") {
            builtin_meta("gemini-4-hydrogen-high")
        } else {
            builtin_meta("gemini-4-hydrogen-medium")
        }
    } else if key.starts_with("gemini-pro-orchestrator") {
        if key.contains("neon") {
            builtin_meta("gemini-4-neon")
        } else if key.contains("argon") || key.contains("g1-pro") {
            builtin_meta("gemini-4-hydrogen-high")
        } else {
            builtin_meta("gemini-4-carbon")
        }
    } else if key.contains("claude-sonnet") {
        builtin_meta("claude-sonnet-5-5")
    } else if key.contains("claude-opus") {
        builtin_meta("claude-opus-5-5")
    } else {
        None
    }
}

/// Merges the entries just fetched from `fetchAvailableModels` into the live
/// catalog. Called whenever an account's model list is refreshed; merging
/// keeps models exposed by other accounts available in the shared catalog.
pub fn set_official_model_catalog(entries: Vec<(String, OfficialModelMeta)>) {
    let mut guard = live_catalog().write();
    for (id, meta) in entries {
        guard.insert(normalize_key(&id), meta);
    }
}

/// Looks up official metadata for a model id. The live catalog wins; the builtin
/// bundled snapshot is used until the first fetch completes.
pub fn official_model_meta(model: &str) -> Option<OfficialModelMeta> {
    let key = normalize_key(model);
    if let Some(meta) = live_catalog().read().get(&key) {
        return Some(meta.clone());
    }
    builtin_meta(&key).or_else(|| alias_meta(&key))
}

/// Converts a catalog `thinkingLevel` into the `thinkingConfig` object emitted by
/// the official client. Level 100 is sent as a JSON number, every other level as
/// the matching enum string.
pub fn thinking_config_for_level(level: i32) -> Value {
    if level >= 100 {
        serde_json::json!({ "includeThoughts": true, "thinkingLevel": 100 })
    } else {
        let name = match level {
            1 => "LOW",
            2 => "MEDIUM",
            _ => "HIGH",
        };
        serde_json::json!({ "includeThoughts": true, "thinkingLevel": name })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_matches_captured_238_values() {
        let hydro = official_model_meta("gemini-4-hydrogen-tiered-high").unwrap();
        assert_eq!(hydro.model_enum, "MODEL_PLACEHOLDER_M530");
        assert_eq!(hydro.thinking_level, Some(3));
        assert_eq!(hydro.max_output_tokens, Some(262_144));

        let xhigh = official_model_meta("gemini-4-hydrogen-tiered-xhigh").unwrap();
        assert_eq!(xhigh.model_enum, "MODEL_PLACEHOLDER_M531");
        assert_eq!(xhigh.thinking_level, Some(100));

        let lite = official_model_meta("gemini-3.5-flash-lite").unwrap();
        assert_eq!(lite.model_enum, "MODEL_PLACEHOLDER_M198");
        assert_eq!(lite.max_output_tokens, Some(65_535));

        let flash = official_model_meta("gemini-3.8-flash-tiered").unwrap();
        assert_eq!(flash.model_enum, "MODEL_PLACEHOLDER_M322");
    }

    #[test]
    fn thinking_config_uses_number_for_xhigh() {
        assert_eq!(
            thinking_config_for_level(100),
            serde_json::json!({ "includeThoughts": true, "thinkingLevel": 100 })
        );
        assert_eq!(
            thinking_config_for_level(3),
            serde_json::json!({ "includeThoughts": true, "thinkingLevel": "HIGH" })
        );
    }
}
