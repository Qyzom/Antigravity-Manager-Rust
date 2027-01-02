use super::{
    is_media_modality, is_media_or_utility_model_id, AppConfig, ModelCatalogItem,
    UpstreamAccount,
};

impl AppConfig {
    pub fn sanitize_models(&mut self) {
        // Rebuild whenever any account (active, disabled or banned) has a cached
        // model list, so availability counters stay truthful instead of freezing
        // at the last healthy snapshot.
        let has_account_models = self
            .accounts
            .iter()
            .any(|a| !a.available_models.is_empty());

        if has_account_models {
            self.rebuild_models_from_accounts();
            return;
        }

        // Remove only purely internal IDE models and stale media/STT entries
        // when experimental models are disabled.
        self.models.retain(|m| {
            !m.id.starts_with("chat_")
                && !m.id.starts_with("tab_")
                && (self.show_experimental_models || !m.is_media_or_utility())
        });

        let mut seen_ids = std::collections::HashSet::new();
        self.models.retain(|m| seen_ids.insert(m.id.clone()));
    }

    /// Whether a catalog entry should be exposed by /v1/models, /v1beta/models,
    /// admin UI, desktop model lists, and connectors under the current settings.
    pub fn is_model_visible_in_catalog(&self, m: &ModelCatalogItem) -> bool {
        if !self.show_experimental_models && m.is_media_or_utility() {
            return false;
        }
        !(self.effective_hide_unavailable() && m.is_unavailable())
    }

    /// Strip known reasoning/effort suffixes algorithmically without hardcoding model names.
    pub fn strip_effort_suffix(raw_id: &str) -> (&str, Option<&'static str>) {
        let clean = raw_id.strip_suffix("-disabled").unwrap_or(raw_id);
        for (suffix, eff) in [
            ("-thinking", "thinking"),
            ("-tiered", "tiered"),
            ("-sonar", "sonar"),
            ("-minimal", "minimal"),
            ("-low", "low"),
            ("-medium", "medium"),
            ("-xhigh", "xhigh"),
            ("-high", "high"),
            ("-max", "max"),
            ("-none", "none"),
            ("-off", "off"),
        ] {
            if let Some(base) = clean.strip_suffix(suffix) {
                if !base.is_empty() {
                    return (base, Some(eff));
                }
            }
        }
        (clean, None)
    }

    pub fn effort_sort_rank(eff: Option<&str>) -> u8 {
        match eff {
            None => 0,
            Some("none") | Some("off") => 1,
            Some("minimal") => 2,
            Some("low") => 3,
            Some("medium") => 4,
            Some("high") => 5,
            Some("xhigh") => 6,
            Some("max") => 7,
            Some("thinking") | Some("tiered") | Some("sonar") => 8,
            Some(_) => 9,
        }
    }

    pub fn compare_model_ids_by_effort(a: &str, b: &str) -> std::cmp::Ordering {
        let (base_a, eff_a) = Self::strip_effort_suffix(a);
        let (base_b, eff_b) = Self::strip_effort_suffix(b);
        base_a
            .cmp(base_b)
            .then_with(|| Self::effort_sort_rank(eff_a).cmp(&Self::effort_sort_rank(eff_b)))
            .then_with(|| a.cmp(b))
    }

    /// Check if a model is currently enabled and allowed to answer incoming requests.
    pub fn effective_hide_unavailable(&self) -> bool {
        self.hide_unavailable_models
    }

    fn wildcard_matches(pattern: &str, value: &str) -> bool {
        let p = pattern.trim().to_ascii_lowercase();
        let v = value.trim().to_ascii_lowercase();
        if p == "*" {
            return true;
        }
        if let Some(prefix) = p.strip_suffix('*') {
            return v.starts_with(prefix);
        }
        if let Some(suffix) = p.strip_prefix('*') {
            return v.ends_with(suffix);
        }
        v == p
    }

    pub fn is_model_enabled(&self, id: &str) -> bool {
        let (base, _) = Self::strip_effort_suffix(id);
        if !self.show_experimental_models
            && (is_media_or_utility_model_id(id) || is_media_or_utility_model_id(base))
        {
            return false;
        }
        let clean_base = base.strip_suffix("-disabled").unwrap_or(base);
        if !self.model_allowlist.is_empty()
            && !self.model_allowlist.iter().any(|pat| {
                Self::wildcard_matches(pat, id)
                    || Self::wildcard_matches(pat, base)
                    || Self::wildcard_matches(pat, clean_base)
            })
        {
            return false;
        }
        if let Some(m) = self
            .models
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(id))
            .or_else(|| {
                self.models.iter().find(|m| {
                    m.id.eq_ignore_ascii_case(base) || m.id.eq_ignore_ascii_case(clean_base)
                })
            })
        {
            if !self.show_experimental_models && m.is_media_or_utility() {
                return false;
            }
            if !m.is_enabled {
                return false;
            }
            if self.effective_hide_unavailable() && m.is_unavailable() {
                return false;
            }
            return true;
        }
        true
    }

    /// Normalize an upstream model ID into a clean base ID when grouping is enabled.
    pub fn canonical_catalog_id(raw_id: &str) -> String {
        Self::strip_effort_suffix(raw_id).0.to_string()
    }

    /// Rebuild `self.models` dynamically from real per-account `available_models`
    /// while preserving user `is_enabled` toggles and respecting `group_reasoning_clones`.
    pub fn rebuild_models_from_accounts(&mut self) {
        let prev_enabled: std::collections::HashMap<String, bool> = self
            .models
            .iter()
            .map(|m| (m.id.clone(), m.is_enabled))
            .collect();

        let model_accounts: Vec<&UpstreamAccount> = self
            .accounts
            .iter()
            .filter(|a| !a.available_models.is_empty())
            .collect();

        // Without any cached per-account model catalog there is nothing to
        // rebuild from. Preserve hand-configured/legacy models instead of
        // wiping them (e.g. when quota reserve flips account state before the
        // first sync completes).
        if model_accounts.is_empty() {
            return;
        }

        let has_curated = model_accounts.iter().any(|a| {
            a.available_models
                .iter()
                .any(|m| m.is_recommended_agent)
        });

        let mut base_variants: std::collections::HashMap<String, std::collections::HashSet<String>> =
            std::collections::HashMap::new();
        for acc in &model_accounts {
            for am in &acc.available_models {
                if am.is_internal || am.id.starts_with("chat_") || am.id.starts_with("tab_") {
                    continue;
                }
                let is_media = is_media_modality(&am.modality)
                    || is_media_or_utility_model_id(&am.id);
                if !self.show_experimental_models
                    && (is_media || (has_curated && !am.is_recommended_agent))
                {
                    continue;
                }
                let (base, _) = Self::strip_effort_suffix(&am.id);
                base_variants
                    .entry(base.to_string())
                    .or_default()
                    .insert(am.id.clone());
            }
        }

        struct AggModel {
            id: String,
            display_name: String,
            provider: String,
            tier: String,
            supports_thinking: bool,
            any_enabled: bool,
            any_quota: bool,
            has_active_provider: bool,
            best_pct: i32,
            accounts_ok: std::collections::HashSet<String>,
            notices: Vec<String>,
            max_tokens: u32,
            max_output_tokens: u32,
            sort_order: usize,
            modality: String,
        }

        let mut agg: std::collections::BTreeMap<String, AggModel> = std::collections::BTreeMap::new();

        for acc in &model_accounts {
            for am in &acc.available_models {
                if am.is_internal || am.id.starts_with("chat_") || am.id.starts_with("tab_") {
                    continue;
                }
                let is_media = is_media_modality(&am.modality)
                    || is_media_or_utility_model_id(&am.id);
                if !self.show_experimental_models
                    && (is_media || (has_curated && !am.is_recommended_agent))
                {
                    continue;
                }

                let clean_am_id = am.id.strip_suffix("-disabled").unwrap_or(&am.id);
                let (base, eff) = Self::strip_effort_suffix(clean_am_id);
                let should_group = self.group_reasoning_clones
                    && (eff == Some("thinking")
                        || eff == Some("tiered")
                        || eff == Some("sonar")
                        || base_variants.get(base).is_some_and(|s| s.len() > 1));

                let cid = if should_group {
                    base.to_string()
                } else {
                    clean_am_id.to_string()
                };

                let clean_display = if should_group {
                    let mut d = if am.display_name.is_empty() {
                        cid.clone()
                    } else {
                        am.display_name.clone()
                    };
                    for tag in [
                        " (XHigh)",
                        " (Max)",
                        " (High)",
                        " (Medium)",
                        " (Low)",
                        " (Minimal)",
                        " (Thinking)",
                        " (Disabled)",
                        " (disabled)",
                        "-disabled",
                    ] {
                        if let Some(stripped) = d.strip_suffix(tag) {
                            d = stripped.to_string();
                            break;
                        }
                    }
                    d
                } else if am.display_name.is_empty() {
                    cid.clone()
                } else {
                    let mut d = am.display_name.clone();
                    for tag in [" (Disabled)", " (disabled)", "-disabled"] {
                        if let Some(stripped) = d.strip_suffix(tag) {
                            d = stripped.to_string();
                            break;
                        }
                    }
                    d
                };

                let pct = if am.remaining_fraction <= 0.015 {
                    0
                } else {
                    (am.remaining_fraction * 100.0).round().clamp(0.0, 100.0) as i32
                };
                let ok_here = acc.is_pool_active() && !am.disabled && pct > 0;

                let entry = agg.entry(cid.clone()).or_insert_with(|| AggModel {
                    id: cid.clone(),
                    display_name: clean_display,
                    provider: am.provider.clone(),
                    tier: acc.tier.clone(),
                    supports_thinking: am.supports_thinking,
                    any_enabled: false,
                    any_quota: false,
                    has_active_provider: false,
                    best_pct: 0,
                    accounts_ok: std::collections::HashSet::new(),
                    notices: Vec::new(),
                    max_tokens: am.max_tokens,
                    max_output_tokens: am.max_output_tokens,
                    sort_order: am.sort_order,
                    modality: am.modality.clone(),
                });

                entry.sort_order = entry.sort_order.min(am.sort_order);
                entry.supports_thinking |= am.supports_thinking;
                entry.max_tokens = entry.max_tokens.max(am.max_tokens);
                entry.max_output_tokens = entry.max_output_tokens.max(am.max_output_tokens);
                if !am.disabled {
                    entry.any_enabled = true;
                    if acc.is_pool_active() {
                        entry.best_pct = entry.best_pct.max(pct);
                    }
                }
                if acc.is_pool_active() {
                    entry.has_active_provider = true;
                }
                if ok_here {
                    entry.any_quota = true;
                    entry.accounts_ok.insert(acc.id.clone());
                }
                if let Some(n) = &am.notice {
                    if !n.is_empty() && !entry.notices.contains(n) {
                        entry.notices.push(n.clone());
                    }
                }
            }
        }

        let mut rebuilt: Vec<(usize, ModelCatalogItem)> = agg
            .into_values()
            .map(|a| {
                let notice = a.notices.join(" | ");
                let availability_status = if !a.any_enabled {
                    "disabled".to_string()
                } else if !a.has_active_provider {
                    "unavailable".to_string()
                } else if !a.any_quota {
                    "exhausted".to_string()
                } else if !notice.is_empty() {
                    "notice".to_string()
                } else {
                    "available".to_string()
                };
                let is_enabled = prev_enabled.get(&a.id).copied().unwrap_or(true);
                let order = if a.modality == "image" {
                    usize::MAX - 10
                } else {
                    a.sort_order
                };
                (
                    order,
                    ModelCatalogItem {
                        id: a.id,
                        display_name: a.display_name,
                        provider: a.provider,
                        tier: a.tier,
                        is_enabled,
                        supports_thinking: a.supports_thinking,
                        availability_status,
                        quota_percent: if a.any_enabled && !a.accounts_ok.is_empty() {
                            a.best_pct
                        } else {
                            0
                        },
                        notice,
                        available_accounts_count: a.accounts_ok.len(),
                        max_tokens: a.max_tokens,
                        max_output_tokens: a.max_output_tokens,
                        modality: if a.modality.is_empty() {
                            "chat".to_string()
                        } else {
                            a.modality
                        },
                    },
                )
            })
            .collect();

        // Append AMR virtual utility endpoints backed by active accounts (Audio STT / Gemini Transcribe)
        // Treated as experimental models so disabling `show_experimental_models` hides them from the catalog.
        if self.show_experimental_models {
            let active_count = self.accounts.iter().filter(|a| a.is_pool_active()).count();
            for (idx, (vid, vname, vprov)) in [
                ("gemini-3.5-transcribe", "Gemini 3.5 Transcribe (Audio STT)", "google"),
            ]
            .into_iter()
            .enumerate()
            {
                let is_enabled = prev_enabled.get(vid).copied().unwrap_or(true);
                rebuilt.push((
                    usize::MAX - 5 + idx,
                    ModelCatalogItem {
                        id: vid.to_string(),
                        display_name: vname.to_string(),
                        provider: vprov.to_string(),
                        tier: "PRO".to_string(),
                        is_enabled,
                        supports_thinking: false,
                        availability_status: if active_count > 0 {
                            "available".to_string()
                        } else {
                            "unavailable".to_string()
                        },
                        quota_percent: if active_count > 0 { 100 } else { 0 },
                        notice: String::new(),
                        available_accounts_count: active_count,
                        max_tokens: 1_048_576,
                        max_output_tokens: 65_536,
                        modality: "stt".to_string(),
                    },
                ));
            }
        }

        rebuilt.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| Self::compare_model_ids_by_effort(&a.1.id, &b.1.id))
        });
        self.models = rebuilt.into_iter().map(|(_, m)| m).collect();
    }

    pub fn get_broadcast_models(&self) -> Vec<serde_json::Value> {
        let mut list = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();

        for m in &self.models {
            if !m.is_enabled {
                continue;
            }
            if !self.is_model_visible_in_catalog(m) {
                continue;
            }
            let (base_id, _) = if self.group_reasoning_clones {
                crate::proxy::router::parse_model_and_reasoning(&m.id, None)
            } else {
                (m.id.clone(), None)
            };
            if !seen_ids.insert(base_id.clone()) {
                continue;
            }

            let owned_by = if m.provider == "gemini" {
                "google"
            } else {
                m.provider.as_str()
            };

            let lower_id = base_id.to_lowercase();
            let is_stt = lower_id.contains("transcrib");
            let is_search = lower_id.contains("web-search") || lower_id.contains("google-search");
            let is_image = crate::proxy::antigravity::is_image_generation_model(&base_id);

            let (input_modalities, output_modalities, capabilities, supported_parameters) =
                if is_stt {
                    (
                        serde_json::json!(["audio"]),
                        serde_json::json!(["text"]),
                        serde_json::json!({
                            "chat_completions": true,
                            "audio_transcription": true,
                            "speech_to_text": true,
                            "reasoning": false,
                            "thinking": false,
                            "reasoning_effort": false,
                            "reasoningEffort": false,
                            "thinking_budget": false,
                            "max_thinking_budget": false,
                            "images": false
                        }),
                        serde_json::json!(["file", "model", "prompt", "language", "response_format"]),
                    )
                } else if is_search {
                    (
                        serde_json::json!(["text"]),
                        serde_json::json!(["text"]),
                        serde_json::json!({
                            "chat_completions": true,
                            "web_search": true,
                            "google_search": true,
                            "grounding": true,
                            "reasoning": false,
                            "thinking": false,
                            "reasoning_effort": false,
                            "reasoningEffort": false,
                            "thinking_budget": false,
                            "max_thinking_budget": false,
                            "images": false
                        }),
                        serde_json::json!(["query", "domain", "temperature", "max_tokens", "tools"]),
                    )
                } else if is_image {
                    (
                        serde_json::json!(["text", "image"]),
                        serde_json::json!(["image", "text"]),
                        serde_json::json!({
                            "chat_completions": true,
                            "image_generation": true,
                            "reasoning": false,
                            "thinking": false,
                            "reasoning_effort": false,
                            "reasoningEffort": false,
                            "thinking_budget": false,
                            "max_thinking_budget": false,
                            "images": true
                        }),
                        serde_json::json!(["prompt", "size", "aspect_ratio", "quality", "n", "response_format", "image"]),
                    )
                } else {
                    (
                        serde_json::json!(["text", "image"]),
                        serde_json::json!(["text"]),
                        serde_json::json!({
                            "chat_completions": true,
                            "web_search": true,
                            "reasoning": m.supports_thinking,
                            "thinking": m.supports_thinking,
                            "reasoning_effort": m.supports_thinking,
                            "reasoningEffort": m.supports_thinking,
                            "thinking_budget": m.supports_thinking,
                            "max_thinking_budget": m.supports_thinking,
                            "images": true
                        }),
                        serde_json::json!([
                            "reasoning_effort",
                            "reasoningEffort",
                            "temperature",
                            "max_tokens",
                            "max_completion_tokens",
                            "thinking",
                            "thinking_budget",
                            "budget_tokens",
                            "max_thinking_budget",
                            "reasoning_budget",
                            "tools"
                        ]),
                    )
                };

            let mut model_json = serde_json::json!({
                "id": base_id,
                "object": "model",
                "created": 1700000000,
                "owned_by": owned_by,
                "display_name": m.display_name,
                "tier": m.tier,
                "context_window": m.max_tokens,
                "max_tokens": m.max_output_tokens,
                "availability_status": m.availability_status,
                "quota_percent": m.quota_percent,
                "available_accounts": m.available_accounts_count,
                "input_modalities": input_modalities,
                "output_modalities": output_modalities,
                "capabilities": capabilities,
                "supported_parameters": supported_parameters
            });

            if m.supports_thinking {
                model_json["reasoning_effort"] = serde_json::json!("medium");
                model_json["supported_reasoning_efforts"] =
                    serde_json::json!(["low", "medium", "high", "none"]);
                model_json["reasoning_efforts"] =
                    serde_json::json!(["low", "medium", "high", "none"]);
                model_json["reasoningEfforts"] = serde_json::json!({
                    "low": "low",
                    "medium": "medium",
                    "high": "high",
                    "none": "none"
                });
                model_json["max_thinking_budget"] = serde_json::json!(32768);
                model_json["min_thinking_budget"] = serde_json::json!(0);
                model_json["default_thinking_budget"] = serde_json::json!(4000);
                model_json["thinking_budget"] = serde_json::json!(4000);
                model_json["thinking"] = serde_json::json!({
                    "supported": true,
                    "type": "enabled",
                    "budget_tokens": 4000,
                    "min_budget": 0,
                    "max_budget": 32768,
                    "default_budget": 4000
                });
                model_json["reasoning"] = serde_json::json!({
                    "mandatory": false,
                    "default_enabled": true,
                    "default_effort": "medium",
                    "supported_efforts": ["high", "medium", "low", "none"],
                    "supported_reasoning_efforts": ["high", "medium", "low", "none"],
                    "reasoning_efforts": ["high", "medium", "low", "none"],
                    "min_budget": 0,
                    "max_budget": 32768,
                    "default_budget": 4000
                });
            }

            list.push(model_json);

            if !self.group_reasoning_clones && self.expose_reasoning_variants && m.supports_thinking
            {
                for (suffix, label) in [
                    (" (none)", "none"),
                    (" (low)", "low"),
                    (" (medium)", "medium"),
                    (" (high)", "high"),
                    (" (no-thinking)", "no-thinking"),
                ] {
                    let clone_id = format!("{}{}", base_id, suffix);
                    if seen_ids.insert(clone_id.clone()) {
                        list.push(serde_json::json!({
                            "id": clone_id,
                            "object": "model",
                            "created": 1700000000,
                            "owned_by": m.provider,
                            "display_name": format!("{} [{}]", m.display_name, label),
                            "tier": m.tier
                        }));
                    }
                }
            }
        }
        list
    }
}
