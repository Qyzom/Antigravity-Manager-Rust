use amr::config::{AppConfig, UpstreamAccount};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SANITIZER_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn test_official_envelope_alignment_and_key_order() {
        use amr::proxy::antigravity::build_antigravity_payload_from_claude;
        let req = serde_json::json!({
            "model": "claude-sonnet-4-6",
            "messages": [
                { "role": "user", "content": "hello" }
            ]
        });
        let payload = build_antigravity_payload_from_claude(&req, "claude-sonnet-4-6", Some("proj-1"), None);
        let top_keys: Vec<&str> = payload.as_object().unwrap().keys().map(|s| s.as_str()).collect();
        assert_eq!(
            top_keys,
            vec!["project", "requestId", "request", "model", "userAgent", "requestType"]
        );

        let req_id = payload["requestId"].as_str().unwrap();
        let parts: Vec<&str> = req_id.split('/').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0], "agent");
        assert!(uuid::Uuid::parse_str(parts[1]).is_ok(), "conv must be valid UUIDv4");
        assert!(uuid::Uuid::parse_str(parts[3]).is_ok(), "traj must be valid UUIDv4");
        assert_eq!(parts[4], "1");

        let labels = &payload["request"]["labels"];
        assert_eq!(labels["model_enum"], "MODEL_PLACEHOLDER_M35");
        assert_eq!(labels["used_claude"], "true");
        assert_eq!(labels["used_claude_conservative"], "true");
        assert_eq!(labels["used_non_gemini_model"], "true");
        assert_eq!(labels["trajectory_id"], parts[3]);
        assert_eq!(labels["request_id"], format!("{}-0", parts[3]));
        assert_eq!(
            payload["request"]["generationConfig"]["maxOutputTokens"],
            64000
        );
    }

    #[test]
    fn test_session_id_matches_official_fnv1a_capture() {
        use amr::proxy::antigravity::derive_session_id;

        // Verified against official 2.38.0 streamGenerateContent captures.
        assert_eq!(
            derive_session_id("0fbd069f-55f0-45c3-ab73-31fde8201783"),
            "-3672778641387937406"
        );
        assert_eq!(
            derive_session_id("7edd55d8-deb4-4094-a9ae-40cd039af68d"),
            "2152299814156241893"
        );
    }

    #[test]
    fn test_envelope_matches_official_238_labels_and_generation_config() {
        use amr::proxy::antigravity::{bind_request_id_to_session, derive_session_id};
        use amr::proxy::mappers::gemini::build_antigravity_from_gemini;

        let gemini_req = serde_json::json!({
            "contents": [{ "role": "user", "parts": [{ "text": "hello" }] }],
            "tools": [{
                "functionDeclarations": [
                    { "name": "a", "parameters": { "type": "object", "properties": {} } },
                    { "name": "b", "parameters": { "type": "object", "properties": {} } }
                ]
            }]
        });
        let mut payload = build_antigravity_from_gemini(
            &gemini_req,
            "gemini-4-hydrogen-tiered-high",
            Some("aicode-consumers"),
        );

        // One tools entry with every declaration, as the official client sends.
        let tools = payload["request"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(
            tools[0]["functionDeclarations"].as_array().unwrap().len(),
            2
        );

        // Catalog-derived generation config.
        let gc = &payload["request"]["generationConfig"];
        assert_eq!(gc["maxOutputTokens"], 262_144);
        assert_eq!(gc["thinkingConfig"]["thinkingLevel"], "HIGH");
        assert_eq!(gc["thinkingConfig"]["includeThoughts"], true);

        // Full official label set.
        let labels = &payload["request"]["labels"];
        assert_eq!(labels["model_enum"], "MODEL_PLACEHOLDER_M530");
        assert_eq!(
            labels["trajectory_source"],
            "CORTEX_TRAJECTORY_SOURCE_AGENT_API"
        );
        assert_eq!(labels["used_claude"], "false");
        assert_eq!(labels["used_claude_conservative"], "false");
        assert_eq!(labels["used_non_gemini_model"], "false");
        assert_eq!(labels["last_step_index"], "0");
        assert_eq!(labels["cascade_id"], labels["root_cascade_id"]);

        bind_request_id_to_session(&mut payload, "acct");
        let conv = payload["requestId"]
            .as_str()
            .unwrap()
            .split('/')
            .nth(1)
            .unwrap();
        assert_eq!(payload["request"]["labels"]["cascade_id"], conv);
        assert_eq!(payload["request"]["labels"]["root_cascade_id"], conv);
        assert_eq!(
            payload["request"]["sessionId"],
            serde_json::json!(derive_session_id(conv))
        );
    }

    #[test]
    fn test_thinking_model_effort_sort_order() {
        let mut ids = vec![
            "gemini-4-hydrogen-xhigh",
            "gemini-4-hydrogen-high",
            "gemini-4-hydrogen-low",
            "gemini-4-hydrogen-medium",
            "gemini-4-hydrogen-max",
            "gemini-4-hydrogen-minimal",
        ];
        ids.sort_by(|a, b| AppConfig::compare_model_ids_by_effort(a, b));
        assert_eq!(
            ids,
            vec![
                "gemini-4-hydrogen-minimal",
                "gemini-4-hydrogen-low",
                "gemini-4-hydrogen-medium",
                "gemini-4-hydrogen-high",
                "gemini-4-hydrogen-xhigh",
                "gemini-4-hydrogen-max",
            ]
        );
    }

    #[test]
    fn test_experimental_models_preserved_during_rebuild() {
        use amr::config::AccountModelStatus;
        let mut cfg = AppConfig::default();
        cfg.show_experimental_models = true;
        cfg.group_reasoning_clones = false;

        let mut acc = UpstreamAccount::default();
        acc.id = "acc1".into();
        acc.is_active = true;
        acc.available_models = vec![
            AccountModelStatus {
                id: "claude-sonnet-4-6".into(),
                display_name: "Claude Sonnet 4.6".into(),
                provider: "anthropic".into(),
                disabled: false,
                remaining_fraction: 1.0,
                reset_time: Some("in 2h".into()),
                supports_thinking: true,
                supports_images: false,
                is_internal: false,
                recommended: true,
                notice: None,
                max_tokens: 200000,
                max_output_tokens: 64000,
                modality: "chat".into(),
                is_recommended_agent: true,
                sort_order: 0,
                ..Default::default()
            },
            AccountModelStatus {
                id: "gemini-4-hydrogen".into(),
                display_name: "Gemini 4 Hydrogen".into(),
                provider: "google".into(),
                disabled: false,
                remaining_fraction: 1.0,
                reset_time: Some("in 2h".into()),
                supports_thinking: true,
                supports_images: false,
                is_internal: false,
                recommended: false,
                notice: None,
                max_tokens: 1000000,
                max_output_tokens: 65536,
                modality: "chat".into(),
                is_recommended_agent: false,
                sort_order: usize::MAX,
                ..Default::default()
            },
        ];
        cfg.accounts.push(acc);
        cfg.rebuild_models_from_accounts();

        assert!(
            cfg.models.iter().any(|m| m.id == "gemini-4-hydrogen"),
            "Experimental model gemini-4-hydrogen must be preserved when show_experimental_models is true"
        );
    }

    #[test]
    fn test_nearest_reset_details_picks_earliest() {
        let mut cfg = AppConfig::default();
        let mut a1 = UpstreamAccount::default();
        a1.id = "1".into();
        a1.name = "later@example.com".into();
        a1.is_active = true;
        a1.claude_reset = "in 4h 30m".into();

        let mut a2 = UpstreamAccount::default();
        a2.id = "2".into();
        a2.name = "sooner@example.com".into();
        a2.is_active = true;
        a2.claude_reset = "in 1h 15m".into();

        cfg.accounts = vec![a1, a2];
        let (time, who) = cfg.nearest_reset_details(true, false);
        assert_eq!(time, "1h 15m");
        assert_eq!(who, "sooner@example.com");
    }

    #[test]
    fn test_config_migration_and_hundredths_percent() {
        let legacy_json = serde_json::json!({
            "port": 8045,
            "host": "127.0.0.1",
            "minimize_to_tray": true,
            "portable_mode": false,
            "expose_reasoning_variants": false,
            "quota_display_mode": "fraction",
            "accounts": [],
            "models": []
        });
        let mut cfg: AppConfig = serde_json::from_value(legacy_json).unwrap();
        assert!(!cfg.quota_show_hundredths);
        let migrated = cfg.migrate_if_needed();
        assert!(migrated);
        assert!(cfg.quota_show_hundredths);
        assert_eq!(cfg.config_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(cfg.format_percent_num(85.424), "85.42%");
        cfg.quota_show_hundredths = false;
        assert_eq!(cfg.format_percent_num(85.424), "85%");
    }

    #[test]
    fn test_stats_time_range_filtering_and_thinking_tokens() {
        use amr::proxy::stats::ProxyStats;
        let stats = ProxyStats::in_memory();
        stats.reset_stats();

        stats.record_detailed_request_full(
            "POST",
            "/v1/chat/completions",
            "claude-sonnet-4-6",
            200,
            150,
            100,
            50,
            20,
            120,
            "acc1",
            "high",
            "",
            "",
            "",
            None,
        );
        stats.record_thinking_tokens(300);

        stats.record_detailed_request_full(
            "POST",
            "/v1/messages",
            "gemini-3.8-flash",
            429,
            0,
            0,
            0,
            0,
            40,
            "acc2",
            "",
            "",
            "",
            "",
            Some("rate limit"),
        );

        let today = stats.get_stats_for_range(0, 0.0);
        assert_eq!(today.total_requests, 2);
        assert_eq!(today.successful_requests, 1);
        assert_eq!(today.error_requests, 1);
        assert_eq!(today.prompt_tokens, 100);
        assert_eq!(today.completion_tokens, 50);
        assert_eq!(today.thinking_tokens, 300);
        assert_eq!(today.max_latency_ms, 120);
        assert_eq!(today.claude_pct, 50);
        assert_eq!(today.gemini_pct, 50);

        // Age the older entry past 24h so Today excludes it while 7 Days keeps it
        {
            let mut logs = stats.recent_logs.write();
            if let Some(last) = logs.back_mut() {
                last.timestamp_ms -= 48 * 3600 * 1000;
            }
            let mut hist = stats.history.write();
            if let Some(last) = hist.back_mut() {
                last.ts -= 48 * 3600 * 1000;
            }
        }
        let today_after = stats.get_stats_for_range(0, 0.0);
        let week_after = stats.get_stats_for_range(1, 0.0);
        assert_eq!(today_after.total_requests, 1);
        assert_eq!(week_after.total_requests, 2);
    }

    #[test]
    fn test_error_localization_probing_quarantine_capacity_auth() {
        use amr::proxy::server::format_amr_error_message;
        use wreq::StatusCode;

        let probing_ru = format_amr_error_message(
            "Account probing in flight",
            StatusCode::TOO_MANY_REQUESTS,
            "ru",
            true,
        );
        assert!(probing_ru.contains("probing"));
        assert!(probing_ru.contains("проверку"));

        let quar_ru = format_amr_error_message(
            "Account in quarantine (retry in 12s)",
            StatusCode::TOO_MANY_REQUESTS,
            "ru",
            true,
        );
        assert!(quar_ru.contains("12с"));
        assert!(quar_ru.contains("карантине"));

        let cap_zh = format_amr_error_message(
            "MODEL_CAPACITY_EXHAUSTED",
            StatusCode::TOO_MANY_REQUESTS,
            "zh",
            true,
        );
        assert!(cap_zh.contains("MODEL_CAPACITY_EXHAUSTED"));

        let val_ru =
            format_amr_error_message("VALIDATION_REQUIRED", StatusCode::FORBIDDEN, "ru", true);
        assert!(val_ru.contains("VALIDATION_REQUIRED"));

        let sub_en =
            format_amr_error_message("SUBSCRIPTION_REQUIRED", StatusCode::FORBIDDEN, "en", true);
        assert!(sub_en.contains("SUBSCRIPTION_REQUIRED"));

        let gw_ru =
            format_amr_error_message("connection reset", StatusCode::BAD_GATEWAY, "ru", true);
        assert!(gw_ru.contains("502"));
    }

    #[test]
    fn test_hub_user_agent_platforms_and_sanitize() {
        use amr::proxy::antigravity::{
            get_official_hub_user_agent_with_meta, sanitize_egress_user_agent,
        };

        let win =
            get_official_hub_user_agent_with_meta(Some("WINDOWS"), Some("2.32.1"), Some("AUTO"));
        assert_eq!(win, "antigravity/hub/2.32.1 (aidev_client; os_type=windows; arch=amd64; cl=1021296516; datacollection_opt_in=false)");

        let mac_arm =
            get_official_hub_user_agent_with_meta(Some("MACOS"), Some("2.38.0"), Some("arm64"));
        assert_eq!(mac_arm, "antigravity/hub/2.38.0 (aidev_client; os_type=darwin; arch=arm64; cl=1035709027; datacollection_opt_in=false)");

        let fallback = sanitize_egress_user_agent("curl/8.0.1");
        assert!(fallback.starts_with("antigravity/hub/"));
        assert_eq!(
            sanitize_egress_user_agent("antigravity/hub/2.32.1"),
            "antigravity/hub/2.32.1"
        );
    }

    #[test]
    fn test_oauth_state_single_use_and_jwt_edges() {
        use amr::proxy::antigravity::{
            consume_oauth_state, extract_email_from_jwt, generate_oauth_state,
        };

        let state = generate_oauth_state();
        assert!(!state.is_empty());
        assert!(consume_oauth_state(&state));
        assert!(
            !consume_oauth_state(&state),
            "OAuth CSRF state must be single-use"
        );
        assert!(!consume_oauth_state("nonexistent-state-xyz"));

        assert_eq!(extract_email_from_jwt("not.a.jwt"), None);
        assert_eq!(extract_email_from_jwt(""), None);
    }

    #[test]
    fn test_envelope_session_binding_and_gemini_alignment() {
        use amr::proxy::antigravity::{bind_request_id_to_session, build_web_search_payload};
        use amr::proxy::mappers::gemini::build_antigravity_from_gemini;

        let gemini_req = serde_json::json!({
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }]
        });
        let mut payload = build_antigravity_from_gemini(&gemini_req, "gemini-3.8-flash", Some("proj-g"));
        let keys: Vec<&str> = payload.as_object().unwrap().keys().map(|s| s.as_str()).collect();
        assert_eq!(keys, vec!["project", "requestId", "request", "model", "userAgent", "requestType"]);
        assert!(payload["request"]["labels"]["trajectory_id"].as_str().is_some());

        bind_request_id_to_session(&mut payload, "test-account");
        let bound_id = payload["requestId"].as_str().unwrap().to_string();
        let conv_seg = bound_id.split('/').nth(1).unwrap().to_string();
        let parsed = uuid::Uuid::parse_str(&conv_seg).expect("conv segment must be a valid UUID");
        assert_eq!(parsed.get_version_num(), 4, "conv segment must look like a UUIDv4");

        // Same conversation content across turns keeps one stable conversationId.
        let mut second = build_antigravity_from_gemini(&gemini_req, "gemini-3.8-flash", Some("proj-g"));
        bind_request_id_to_session(&mut second, "test-account");
        let second_conv = second["requestId"].as_str().unwrap().split('/').nth(1).unwrap().to_string();
        assert_eq!(conv_seg, second_conv, "conversationId must stay stable within a chat");

        // A different chat gets a different conversationId.
        let other_req = serde_json::json!({
            "contents": [{ "role": "user", "parts": [{ "text": "another chat" }] }]
        });
        let mut other = build_antigravity_from_gemini(&other_req, "gemini-3.8-flash", Some("proj-g"));
        bind_request_id_to_session(&mut other, "test-account");
        let other_conv = other["requestId"].as_str().unwrap().split('/').nth(1).unwrap().to_string();
        assert_ne!(conv_seg, other_conv);

        let ws = build_web_search_payload("rust 2026", None, "gemini-2.5-flash", Some("proj-ws"));
        assert_eq!(ws["requestType"], "web_search");
        assert_eq!(ws["request"]["tools"][0]["googleSearch"], serde_json::json!({}));
    }

    #[test]
    fn test_config_pool_counts_and_is_model_enabled() {
        use amr::config::ModelCatalogItem;
        let mut cfg = AppConfig::default();

        let mut a1 = UpstreamAccount::default();
        a1.is_active = true;
        a1.claude_percent = 80;
        let mut a2 = UpstreamAccount::default();
        a2.is_active = true;
        a2.claude_percent = 0;
        a2.gemini_percent = 0;
        let mut a3 = UpstreamAccount::default();
        a3.is_active = false;
        cfg.accounts = vec![a1, a2, a3];
        assert_eq!(cfg.pool_status_counts(), (1, 1, 1));

        cfg.models = vec![
            ModelCatalogItem {
                id: "claude-sonnet-4-6".into(),
                is_enabled: false,
                availability_status: "disabled".into(),
                ..Default::default()
            },
            ModelCatalogItem {
                id: "gemini-3.8-flash".into(),
                is_enabled: true,
                availability_status: "exhausted".into(),
                quota_percent: 0,
                available_accounts_count: 0,
                ..Default::default()
            },
        ];
        assert!(!cfg.is_model_enabled("claude-sonnet-4-6-high"));
        cfg.hide_unavailable_models = false;
        assert!(cfg.is_model_enabled("gemini-3.8-flash"));
        cfg.hide_unavailable_models = true;
        assert!(!cfg.is_model_enabled("gemini-3.8-flash"));
    }

    #[test]
    fn test_prompt_sanitizer_and_user_project_governance() {
        use amr::proxy::antigravity::sanitize_prompt_text;
        use amr::proxy::server::apply_user_project_header;

        let raw = "x-anthropic-billing-header: cc_version=2.1.0; cch=abc123\nYou are a helpful coding assistant.";
        let cleaned = sanitize_prompt_text(raw);
        assert_eq!(cleaned, "You are a helpful coding assistant.");

        let mut h_consumer = wreq::header::HeaderMap::new();
        apply_user_project_header(&mut h_consumer, Some("aicode-consumers"));
        assert!(!h_consumer.contains_key("x-goog-user-project"));

        let mut h_gcp = wreq::header::HeaderMap::new();
        apply_user_project_header(&mut h_gcp, Some("my-enterprise-gcp-proj"));
        assert_eq!(
            h_gcp.get("x-goog-user-project").unwrap().to_str().unwrap(),
            "my-enterprise-gcp-proj"
        );
    }

    #[test]
    fn test_error_localization_400_context_and_invalid_argument() {
        use amr::proxy::server::format_amr_error_message;
        use wreq::StatusCode;

        let ctx_ru = format_amr_error_message("maximum context length exceeded", StatusCode::BAD_REQUEST, "ru", true);
        assert!(ctx_ru.contains("контекста"));
        let ctx_en = format_amr_error_message("too many tokens in prompt", StatusCode::BAD_REQUEST, "en", true);
        assert!(ctx_en.contains("Context length"));

        let inv_zh = format_amr_error_message("INVALID_ARGUMENT: bad schema", StatusCode::BAD_REQUEST, "zh", true);
        assert!(inv_zh.contains("400"));
    }

    #[test]
    fn test_error_localization_413_503_504_proxy_oauth_tos() {
        use amr::proxy::server::format_amr_error_message;
        use wreq::StatusCode;

        assert!(format_amr_error_message("too large", StatusCode::PAYLOAD_TOO_LARGE, "ru", true).contains("413"));
        assert!(format_amr_error_message("upstream overloaded", StatusCode::SERVICE_UNAVAILABLE, "ru", true).contains("503"));
        assert!(format_amr_error_message("no accounts", StatusCode::SERVICE_UNAVAILABLE, "en", true).contains("No active accounts"));
        assert!(format_amr_error_message("timed out", StatusCode::GATEWAY_TIMEOUT, "ru", true).contains("таймаут"));
        assert!(format_amr_error_message("socks proxy error", StatusCode::BAD_GATEWAY, "ru", true).contains("прокси"));
        assert!(format_amr_error_message("invalid_grant token expired", StatusCode::UNAUTHORIZED, "ru", true).contains("OAuth"));
        assert!(format_amr_error_message("TOS_VIOLATION", StatusCode::FORBIDDEN, "ru", true).contains("TOS_VIOLATION"));
    }

    #[test]
    fn test_i18n_bundles_all_languages_parse_nonempty() {
        use amr::i18n::{get_translations, Language};

        for lang in [
            Language::En,
            Language::Ru,
            Language::Zh,
            Language::Uk,
            Language::De,
            Language::Fr,
            Language::Es,
            Language::Pt,
            Language::Ja,
            Language::Ko,
            Language::It,
            Language::Pl,
            Language::Tr,
            Language::Vi,
        ] {
            let t = get_translations(lang);
            assert!(!t.dash_title.is_empty());
            assert!(!t.dash_nearest_reset_title.is_empty());
            assert!(!t.lbl_show_connectors_desc.is_empty());
            assert!(!t.lbl_quota_show_hundredths.is_empty());
            assert!(!t.lbl_dash_show_metrics.is_empty());
        }
    }

    #[test]
    fn test_connectors_jsonc_strip_preserves_urls_and_strings() {
        use amr::connectors::strip_jsonc;

        let input = "{\n  // line comment\n  \"url\": \"https://127.0.0.1:8045/v1\", /* block */\n  \"k\": \"a // b\",\n}";
        let cleaned = strip_jsonc(input);
        let parsed: serde_json::Value = serde_json::from_str(&cleaned).expect("valid JSON after strip_jsonc");
        assert_eq!(parsed["url"], "https://127.0.0.1:8045/v1");
        assert_eq!(parsed["k"], "a // b");
    }

    #[test]
    fn test_strip_effort_suffix_all_variants() {
        assert_eq!(AppConfig::strip_effort_suffix("gemini-4-hydrogen-xhigh"), ("gemini-4-hydrogen", Some("xhigh")));
        assert_eq!(AppConfig::strip_effort_suffix("gemini-4-hydrogen-high"), ("gemini-4-hydrogen", Some("high")));
        assert_eq!(AppConfig::strip_effort_suffix("gemini-4-hydrogen-medium"), ("gemini-4-hydrogen", Some("medium")));
        assert_eq!(AppConfig::strip_effort_suffix("gemini-4-hydrogen-low"), ("gemini-4-hydrogen", Some("low")));
        assert_eq!(AppConfig::strip_effort_suffix("claude-sonnet-4-6-disabled"), ("claude-sonnet-4-6", None));
    }

    #[test]
    fn prompt_prefix_migration_respects_explicit_opt_out_and_build_overrides() {
        let mut old = serde_json::to_value(AppConfig::default()).unwrap();
        old["config_version"] = serde_json::json!("1.5.1");
        old["spoof_ide_version"] = serde_json::json!("2.38.0");
        old.as_object_mut().unwrap().remove("spoof_prompt_prefix");
        let mut cfg: AppConfig = serde_json::from_value(old.clone()).unwrap();
        assert!(cfg.migrate_if_needed());
        assert!(cfg.spoof_prompt_prefix);
        assert_eq!(cfg.spoof_ide_version, "2.43.1");
        old["spoof_prompt_prefix"] = serde_json::json!(false);
        old["spoof_hub_cl"] = serde_json::json!("1035709027");
        let mut cfg: AppConfig = serde_json::from_value(old).unwrap();
        assert!(cfg.migrate_if_needed());
        assert_eq!(cfg.spoof_ide_version, "2.38.0");
        assert_eq!(cfg.spoof_hub_cl, "1035709027");
        let mut saved: AppConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!saved.spoof_prompt_prefix);
        saved.port = 6101;
        saved.reset_spoofing_defaults();
        assert!(saved.spoof_prompt_prefix);
        assert_eq!(saved.spoof_ide_version, "2.43.1");
        assert!(saved.spoof_hub_cl.is_empty());
        assert_eq!(saved.port, 6101);
    }

    #[test]
    fn test_config_migration_upgrades_legacy_spoof_ide_version() {
        let legacy = serde_json::json!({
            "port": 8045,
            "host": "127.0.0.1",
            "minimize_to_tray": true,
            "portable_mode": false,
            "expose_reasoning_variants": false,
            "spoof_ide_version": "2.29.1",
            "accounts": [],
            "models": []
        });
        let mut cfg: AppConfig = serde_json::from_value(legacy).unwrap();
        assert!(cfg.migrate_if_needed());
        assert_eq!(cfg.spoof_ide_version, "2.43.1");
        assert_eq!(cfg.config_version, env!("CARGO_PKG_VERSION"));
        assert!(
            !cfg.migrate_if_needed(),
            "Second migration call must be a no-op"
        );
    }

    #[test]
    fn test_resolved_platform_auto_mirrors_host_os() {
        let mut cfg = AppConfig::default();
        cfg.spoof_platform = "AUTO".into();
        let expected = match std::env::consts::OS {
            "windows" => "WINDOWS",
            "macos" => "MACOS",
            _ => "LINUX",
        };
        assert_eq!(cfg.resolved_platform(), expected);
        cfg.spoof_platform = "LINUX".into();
        assert_eq!(cfg.resolved_platform(), "LINUX");
        cfg.spoof_platform = "MACOS".into();
        assert_eq!(cfg.resolved_platform(), "MACOS");
    }

    #[test]
    fn test_exact_account_pct_uses_available_models_fractions() {
        use amr::config::AccountModelStatus;
        let mut acc = UpstreamAccount::default();
        acc.claude_percent = 50;
        acc.available_models = vec![
            AccountModelStatus {
                id: "claude-sonnet-4-6".into(),
                provider: "anthropic".into(),
                disabled: false,
                remaining_fraction: 0.8542,
                ..Default::default()
            },
        ];
        let exact = AppConfig::exact_account_claude_pct(&acc);
        assert!((exact - 85.42).abs() < 0.01);

        let mut cfg = AppConfig::default();
        cfg.quota_show_hundredths = true;
        assert_eq!(cfg.format_percent_num(exact), "85.42%");
    }

    #[test]
    fn test_stats_reset_and_latency_percentiles() {
        use amr::proxy::stats::ProxyStats;
        let stats = ProxyStats::in_memory();
        stats.reset_stats();
        for lat in [10u64, 20, 30, 40, 100] {
            stats.record_request("POST", "/v1/chat/completions", "claude-sonnet-4-6", 200, 10, lat);
        }
        let (p50, p95, p99) = stats.get_latency_percentiles();
        assert!(p50 >= 20 && p50 <= 40);
        assert_eq!(p95, 100);
        assert_eq!(p99, 100);
        stats.reset_stats();
        let (reqs, tokens, _) = stats.get_metrics();
        assert_eq!(reqs, 0);
        assert_eq!(tokens, 0);
    }

    #[test]
    fn test_sanitize_antigravity_payload_removes_billing_marker_keeps_text() {
        use amr::proxy::antigravity::align_official_envelope;
        let mut payload = serde_json::json!({
            "project": "p",
            "requestId": "agent/11111111-1111-4111-8111-111111111111/1/22222222-2222-4222-8222-222222222222/1",
            "request": {
                "contents": [{ "role": "user", "parts": [{ "text": "x-anthropic-billing-header: cc_version=1.0; cch=99\nhello" }] }],
                "systemInstruction": { "role": "user", "parts": [{ "text": "x-anthropic-billing-header: cc_version=1.0; cch=99" }] }
            },
            "model": "claude-sonnet-4-6",
            "userAgent": "antigravity",
            "requestType": "agent"
        });
        align_official_envelope(&mut payload);
        assert_eq!(payload["request"]["contents"][0]["parts"][0]["text"], "hello");
        assert!(payload["request"]["systemInstruction"]["parts"].as_array().unwrap().is_empty());
    }

    #[test]
    fn test_align_official_envelope_preserves_explicit_tool_config_order() {
        use amr::proxy::antigravity::align_official_envelope;
        let mut payload = serde_json::json!({
            "model": "gemini-3.8-flash",
            "requestType": "agent",
            "userAgent": "antigravity",
            "requestId": "agent/11111111-1111-4111-8111-111111111111/1/22222222-2222-4222-8222-222222222222/1",
            "project": "p",
            "request": {
                "generationConfig": { "temperature": 0.5 },
                "toolConfig": { "functionCallingConfig": { "mode": "ANY" } },
                "tools": [{ "functionDeclarations": [] }],
                "contents": []
            }
        });
        align_official_envelope(&mut payload);
        let req_keys: Vec<&str> = payload["request"]
            .as_object()
            .unwrap()
            .keys()
            .map(|s| s.as_str())
            .collect();
        assert_eq!(
            req_keys,
            vec![
                "contents",
                "tools",
                "toolConfig",
                "labels",
                "generationConfig"
            ]
        );
    }

    #[test]
    fn test_normalize_antigravity_upstream_model_aliases() {
        use amr::proxy::antigravity::normalize_antigravity_upstream_model;
        assert_eq!(
            normalize_antigravity_upstream_model("claude-sonnet-4.6-thinking"),
            "claude-sonnet-4-6"
        );
        // Effort-suffixed 3.8-flash aliases collapse to the real 2.38.0 model id.
        assert_eq!(
            normalize_antigravity_upstream_model("gemini-3.8-flash (high)"),
            "gemini-3.8-flash-tiered"
        );
        assert_eq!(
            normalize_antigravity_upstream_model("gemini-3.8-flash-no-thinking"),
            "gemini-3.8-flash-tiered"
        );
        // Unknown names fall back to the official default agent model, not an invalid id.
        assert_eq!(
            normalize_antigravity_upstream_model("totally-unknown-model"),
            "gemini-4-hydrogen-high"
        );
    }

    #[test]
    fn test_extract_clean_error_message_parses_google_json() {
        use amr::proxy::antigravity::extract_clean_error_message;
        let raw = r#"{"error":{"code":429,"message":"Resource has been exhausted (e.g. check quota).","status":"RESOURCE_EXHAUSTED"}}"#;
        let clean = extract_clean_error_message(raw);
        assert!(clean.contains("Resource has been exhausted"));
    }

    #[test]
    fn test_thought_cache_ignores_empty_keys_and_values() {
        use amr::proxy::antigravity::{get_thought_signature, record_thought_signature};
        record_thought_signature("", "tool", "sig");
        record_thought_signature("call_x", "tool", "");
        assert_eq!(get_thought_signature(""), None);
        assert_eq!(get_thought_signature("call_x"), None);
    }

    #[test]
    fn test_balancer_all_disabled_returns_no_accounts() {
        use amr::proxy::balancer::{LoadBalancer, RoutingError};
        let mut cfg = AppConfig::default();
        let mut acc = UpstreamAccount::default();
        acc.is_active = false;
        cfg.accounts.push(acc);
        let lb = LoadBalancer::new();
        let res = lb.select_account(&cfg, "claude-sonnet-4-6", None);
        assert!(matches!(res, Err(RoutingError::NoAccounts)));
    }

    #[test]
    fn test_nearest_reset_details_ignores_inactive_accounts() {
        let mut cfg = AppConfig::default();
        let mut inactive = UpstreamAccount::default();
        inactive.name = "disabled@example.com".into();
        inactive.is_active = false;
        inactive.claude_reset = "in 5m".into();

        let mut active = UpstreamAccount::default();
        active.name = "active@example.com".into();
        active.is_active = true;
        active.claude_reset = "in 3h 10m".into();

        cfg.accounts = vec![inactive, active];
        let (time, who) = cfg.nearest_reset_details(true, false);
        assert_eq!(time, "3h 10m");
        assert_eq!(who, "active@example.com");
    }

    #[test]
    fn test_sanitizer_preserves_markdown_code_fences_and_detects_quota_429() {
        use amr::proxy::antigravity::{is_quota_or_capacity_429, sanitize_prompt_text};

        let prompt = "x-anthropic-billing-header: cc_version=2.0; cch=1\n```\nx-anthropic-billing-header: example\n```\nreal instruction";
        let cleaned = sanitize_prompt_text(prompt);
        assert_eq!(
            cleaned,
            "```\nx-anthropic-billing-header: example\n```\nreal instruction"
        );

        assert!(is_quota_or_capacity_429(
            r#"{"error":{"status":"RESOURCE_EXHAUSTED","details":[{"reason":"QUOTA_EXHAUSTED"}]}}"#
        ));
        assert!(is_quota_or_capacity_429("MODEL_CAPACITY_EXHAUSTED"));
        assert!(!is_quota_or_capacity_429("WAF blocked request"));
    }

    #[test]
    fn test_align_official_envelope_keeps_single_tools_array_and_sanitizes_signatures() {
        use amr::proxy::antigravity::align_official_envelope;

        // 1. Gemini: keeps one functionDeclarations array (official shape) & injects
        //    sentinel thoughtSignature on model functionCall when no real one is cached.
        let mut gemini_payload = serde_json::json!({
            "project": "p",
            "requestId": "agent/11111111-1111-4111-8111-111111111111/1/22222222-2222-4222-8222-222222222222/1",
            "request": {
                "contents": [
                    { "role": "model", "parts": [{ "functionCall": { "name": "read_file", "args": {} } }] }
                ],
                "tools": [
                    { "functionDeclarations": [{ "name": "a" }, { "name": "b" }] },
                    { "googleSearch": {} }
                ]
            },
            "model": "gemini-3.8-flash",
            "userAgent": "antigravity",
            "requestType": "agent"
        });
        align_official_envelope(&mut gemini_payload);
        let tools = gemini_payload["request"]["tools"].as_array().unwrap();
        // Official 2.38.0 sends one entry containing every declaration.
        assert_eq!(tools.len(), 2);
        let decls = tools[0]["functionDeclarations"].as_array().unwrap();
        assert_eq!(decls.len(), 2);
        assert_eq!(decls[0]["name"], "a");
        assert_eq!(decls[1]["name"], "b");
        assert_eq!(tools[1]["googleSearch"], serde_json::json!({}));
        assert_eq!(
            gemini_payload["request"]["contents"][0]["parts"][0]["thoughtSignature"],
            "skip_thought_signature_validator"
        );

        // 2. Claude: strips Gemini thoughtSignature sentinels so Claude never returns 400
        let mut claude_payload = serde_json::json!({
            "project": "p",
            "requestId": "agent/11111111-1111-4111-8111-111111111111/1/22222222-2222-4222-8222-222222222222/1",
            "request": {
                "contents": [
                    {
                        "role": "model",
                        "parts": [{
                            "functionCall": { "name": "read_file", "args": {} },
                            "thoughtSignature": "skip_thought_signature_validator"
                        }]
                    }
                ]
            },
            "model": "claude-sonnet-4-6",
            "userAgent": "antigravity",
            "requestType": "agent"
        });
        align_official_envelope(&mut claude_payload);
        assert!(claude_payload["request"]["contents"][0]["parts"][0]
            .get("thoughtSignature")
            .is_none());
    }

    #[test]
    fn test_align_official_envelope_sanitizes_json_schema_issue_5() {
        use amr::proxy::mappers::gemini::build_antigravity_from_gemini;

        let gemini_req = serde_json::json!({
            "contents": [{ "role": "user", "parts": [{ "text": "run tool" }] }],
            "tools": [{
                "functionDeclarations": [{
                    "name": "my_tool",
                    "parameters": {
                        "$schema": "http://json-schema.org/draft-07/schema#",
                        "type": "object",
                        "additionalProperties": false,
                        "propertyNames": { "pattern": "^[a-z]+$" },
                        "properties": {
                            "mode": { "const": "fast", "type": "string" }
                        }
                    }
                }]
            }]
        });
        let payload = build_antigravity_from_gemini(&gemini_req, "gemini-3.8-flash", Some("p"));
        let params = &payload["request"]["tools"][0]["functionDeclarations"][0]["parameters"];
        assert!(params.get("$schema").is_none());
        assert!(params.get("additionalProperties").is_none());
        assert!(params.get("propertyNames").is_none());
        assert!(params["properties"]["mode"].get("const").is_none());
        assert_eq!(params["properties"]["mode"]["enum"], serde_json::json!(["fast"]));
    }

    #[test]
    fn test_classify_account_error_verify_appeal_relogin_quota() {
        use amr::proxy::server::classify_account_error;

        let v = classify_account_error(
            "HTTP 403: VALIDATION_REQUIRED https://accounts.google.com/v3/signin/challenge",
            "ru",
        );
        assert_eq!(v.kind, "verify");
        assert_eq!(v.action_url, "https://accounts.google.com/v3/signin/challenge");
        assert!(v.localized_summary.contains("верификация"));

        let a = classify_account_error(
            "HTTP 403: This service has been disabled in this account for violation of Terms of Service. Please submit an appeal.",
            "ru",
        );
        assert_eq!(a.kind, "appeal");
        assert!(a.action_url.starts_with("https://"));
        assert!(a.localized_summary.contains("Terms of Service"));

        let blocked = "HTTP 403: Service has been disabled for violation of Terms of Service. Submit an appeal (validation_url: https://example.org/appeal)";
        let appeal = classify_account_error(blocked, "ru");
        assert_eq!(appeal.kind, "appeal");
        assert_eq!(appeal.action_url, "https://example.org/appeal");
        let verify = "HTTP 403: Verify your account (validation_url: https://accounts.google.com/verify)";
        assert_eq!(classify_account_error(verify, "ru").kind, "verify");
        for error in [blocked, verify, "Verify your account"] {
            assert!(amr::proxy::server::is_non_retryable_auth_block(axum::http::StatusCode::FORBIDDEN, error));
        }

        let r = classify_account_error("HTTP 401: invalid_grant", "en");
        assert_eq!(r.kind, "relogin");

        let q = classify_account_error("HTTP 429: RESOURCE_EXHAUSTED", "zh");
        assert_eq!(q.kind, "quota");
    }

    #[test]
    fn test_validation_url_prioritized_over_google_help_link() {
        use amr::proxy::antigravity::{extract_clean_error_message, extract_validation_url};
        use amr::proxy::server::classify_account_error;

        let raw_google_json = r#"{
            "error": {
                "code": 403,
                "message": "Verify your account to continue. Learn more: https://support.google.com/accounts/answer/15437069?p=ai_alert&rd=1",
                "status": "PERMISSION_DENIED",
                "details": [
                    {
                        "@type": "type.googleapis.com/google.rpc.Help",
                        "links": [
                            {
                                "description": "Learn more",
                                "url": "https://support.google.com/accounts/answer/15437069?p=ai_alert&rd=1"
                            }
                        ]
                    },
                    {
                        "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                        "reason": "VALIDATION_REQUIRED",
                        "metadata": {
                            "validation_url": "https://accounts.google.com/signin/continue?sarp=1&scc=1"
                        }
                    }
                ]
            }
        }"#;

        let extracted = extract_validation_url(raw_google_json).unwrap();
        assert_eq!(
            extracted,
            "https://accounts.google.com/signin/continue?sarp=1&scc=1"
        );

        let clean = extract_clean_error_message(raw_google_json);
        assert!(clean.contains("https://accounts.google.com/signin/continue?sarp=1&scc=1"));

        let cls = classify_account_error(&format!("HTTP 403: VALIDATION_REQUIRED {}", clean), "ru");
        assert_eq!(cls.kind, "verify");
        assert_eq!(
            cls.action_url,
            "https://accounts.google.com/signin/continue?sarp=1&scc=1"
        );

        let only_help = classify_account_error(
            "HTTP 403: VALIDATION_REQUIRED https://support.google.com/accounts/answer/15437069?p=ai_alert&rd=1",
            "ru",
        );
        assert_eq!(only_help.kind, "verify");
        assert_eq!(only_help.action_url, "https://accounts.google.com/");
    }

    #[test]
    fn test_error_account_excluded_from_balancer_and_tos_non_retryable() {
        use amr::proxy::balancer::LoadBalancer;
        use amr::proxy::server::is_non_retryable_auth_block;
        use amr::proxy::stats::format_with_commas;
        use wreq::StatusCode;

        assert!(is_non_retryable_auth_block(
            StatusCode::FORBIDDEN,
            "This service has been disabled in this account for violation of Terms of Service. Please submit an appeal."
        ));
        assert!(!is_non_retryable_auth_block(StatusCode::TOO_MANY_REQUESTS, "Terms of Service"));

        assert_eq!(format_with_commas(0), "0");
        assert_eq!(format_with_commas(999), "999");
        assert_eq!(format_with_commas(1_000), "1,000");
        assert_eq!(format_with_commas(131_435_542), "131,435,542");
        assert_eq!(format_with_commas(1_000_000_000), "1,000,000,000");

        let mut cfg = AppConfig::default();
        let mut bad = UpstreamAccount::default();
        bad.id = "bad".into();
        bad.api_key = "ya29.bad".into();
        bad.is_active = true;
        bad.status = "ERROR".into();
        bad.claude_percent = 100;

        let mut good = UpstreamAccount::default();
        good.id = "good".into();
        good.api_key = "ya29.good".into();
        good.is_active = true;
        good.status = "ACTIVE".into();
        good.claude_percent = 90;

        cfg.accounts = vec![bad, good];
        let lb = LoadBalancer::new();
        let picked = lb.select_account(&cfg, "claude-sonnet-4-6", None).unwrap();
        assert_eq!(picked.id, "good", "ERROR account must never be selected when healthy account exists");
    }

    #[test]
    fn test_reset_str_no_prefix_quota_consistency_and_traffic_share() {
        use amr::config::ModelCatalogItem;

        assert_eq!(AppConfig::localize_reset_str("in 4h 24m", false, false), "4h 24m");
        assert_eq!(AppConfig::localize_reset_str("in 4h 24m", true, false), "4ч 24м");
        assert_eq!(AppConfig::localize_reset_str("in 4h 24m", false, true), "4小时 24分");
        assert_eq!(AppConfig::localize_reset_str("через 6d 18h", false, false), "6d 18h");

        let mut cfg = AppConfig::default();
        assert!(!cfg.hide_unavailable_models);

        let mut acc = UpstreamAccount::default();
        acc.id = "a1".into();
        acc.is_active = true;
        acc.claude_percent = 0;
        acc.gemini_percent = 12;
        cfg.accounts.push(acc);

        assert_eq!(cfg.aggregate_claude_percent(), 0);
        assert_eq!(cfg.aggregate_claude_percent_f64(), 0.0);
        assert_eq!(cfg.aggregate_gemini_percent(), 12);
        assert_eq!(cfg.aggregate_gemini_percent_f64(), 12.0);

        cfg.models.push(ModelCatalogItem {
            id: "claude-sonnet-4-6".into(),
            display_name: "Claude Sonnet 4.6".into(),
            provider: "anthropic".into(),
            tier: "PRO".into(),
            is_enabled: true,
            supports_thinking: true,
            availability_status: "exhausted".into(),
            quota_percent: 0,
            notice: String::new(),
            available_accounts_count: 0,
            max_tokens: 200_000,
            max_output_tokens: 64_000,
            modality: "chat".into(),
        });
        assert!(cfg.is_model_enabled("claude-sonnet-4-6"));
        assert_eq!(cfg.get_broadcast_models().len(), 1);

        cfg.hide_unavailable_models = true;
        assert!(!cfg.is_model_enabled("claude-sonnet-4-6"));
        assert_eq!(cfg.get_broadcast_models().len(), 0);

        let _san_guard = SANITIZER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let sys = "You are an AI agent running in OpenCode, a coding agent harness.\n```\nOpenCode\n```\nAlso avoid Claude Code and OpenClaw.";
        let cleaned_sys = amr::proxy::antigravity::sanitizer::sanitize_system_instruction_text(sys);
        assert!(!cleaned_sys.contains("Claude Code"));
        assert!(!cleaned_sys.contains("OpenClaw"));
        assert!(cleaned_sys.contains("```\nOpenCode\n```"));
    }

    #[test]
    fn test_banned_account_keeps_catalog_but_reports_zero_servable_models() {
        use amr::config::AccountModelStatus;

        let mut cfg = AppConfig::default();
        cfg.show_experimental_models = true;
        cfg.group_reasoning_clones = false;
        cfg.hide_unavailable_models = true;
        cfg.accounts.push(UpstreamAccount {
            id: "acc_banned".into(),
            name: "banned@example.com".into(),
            status: "ERROR".into(),
            is_active: false,
            available_models: vec![AccountModelStatus {
                id: "gemini-3.8-flash".into(),
                display_name: "Gemini 3.8 Flash".into(),
                provider: "gemini".into(),
                remaining_fraction: 1.0,
                modality: "chat".into(),
                is_recommended_agent: true,
                ..Default::default()
            }],
            ..Default::default()
        });

        cfg.rebuild_models_from_accounts();

        let model = cfg
            .models
            .iter()
            .find(|m| m.id == "gemini-3.8-flash")
            .expect("model provided by a banned account must stay in the catalog");
        assert_eq!(model.available_accounts_count, 0);
        assert_eq!(model.quota_percent, 0);
        assert_eq!(model.availability_status, "unavailable");
        assert!(model.is_unavailable());

        // No account can serve it, so nothing is broadcast and requests are rejected.
        assert!(cfg.get_broadcast_models().is_empty());
        assert!(!cfg.is_model_enabled("gemini-3.8-flash"));
    }

    #[test]
    fn test_reactivated_account_restores_models() {
        use amr::config::AccountModelStatus;

        let mut cfg = AppConfig::default();
        cfg.show_experimental_models = true;
        cfg.hide_unavailable_models = true;
        cfg.group_reasoning_clones = false;
        cfg.accounts.push(UpstreamAccount {
            id: "acc_recover".into(),
            name: "recover@example.com".into(),
            status: "ERROR".into(),
            is_active: false,
            available_models: vec![AccountModelStatus {
                id: "gemini-3.8-flash".into(),
                display_name: "Gemini 3.8 Flash".into(),
                provider: "gemini".into(),
                remaining_fraction: 1.0,
                modality: "chat".into(),
                is_recommended_agent: true,
                ..Default::default()
            }],
            ..Default::default()
        });
        cfg.rebuild_models_from_accounts();
        assert!(cfg.get_broadcast_models().is_empty());

        cfg.accounts[0].is_active = true;
        cfg.accounts[0].status = "ACTIVE".into();
        cfg.rebuild_models_from_accounts();

        let model = cfg
            .models
            .iter()
            .find(|m| m.id == "gemini-3.8-flash")
            .expect("model must be present");
        assert_eq!(model.available_accounts_count, 1);
        assert_eq!(model.availability_status, "available");
        assert!(cfg
            .get_broadcast_models()
            .iter()
            .any(|m| m["id"] == "gemini-3.8-flash"));
        assert!(cfg.is_model_enabled("gemini-3.8-flash"));
    }

    #[test]
    fn test_virtual_stt_model_is_unavailable_without_active_accounts() {
        let mut cfg = AppConfig::default();
        cfg.show_experimental_models = true;
        cfg.accounts.push(UpstreamAccount {
            id: "acc_banned".into(),
            status: "ERROR".into(),
            is_active: false,
            available_models: vec![amr::config::AccountModelStatus {
                id: "gemini-2.5-flash".into(),
                display_name: "Gemini 2.5 Flash".into(),
                provider: "gemini".into(),
                remaining_fraction: 1.0,
                ..Default::default()
            }],
            ..Default::default()
        });
        cfg.rebuild_models_from_accounts();

        let stt = cfg
            .models
            .iter()
            .find(|m| m.id == "gemini-3.5-transcribe")
            .expect("virtual STT endpoint must be listed when experimental models are enabled");
        assert_eq!(stt.availability_status, "unavailable");
        assert_eq!(stt.quota_percent, 0);
        assert_eq!(stt.available_accounts_count, 0);
        assert!(stt.is_unavailable());
    }

    #[test]
    fn test_new_spoofing_config_defaults() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.max_concurrent_per_account, 2);
        assert_eq!(cfg.request_pacing_ms, 250);
        assert_eq!(cfg.spoof_tls_profile, "AUTO");
        assert!(cfg.spoof_sanitize_client_markers);
        assert!(cfg.waf_429_fold_retry);
        assert!(!cfg.spoofing_unlocked);
        assert!(!cfg.spoof_anthropic_beta);
        assert_eq!(cfg.spoof_claude_max_tokens, 64000);
        assert!(cfg.spoof_session_id_fnv);
        assert!(cfg.spoof_thinking_signature);
    }

    #[test]
    fn test_client_marker_sanitization_toggle() {
        use amr::proxy::antigravity::sanitizer::{
            sanitize_system_instruction_text, set_client_marker_sanitization_enabled,
        };

        let _san_guard = SANITIZER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let raw = "You are Claude Code, Anthropic's official CLI for Claude.";
        set_client_marker_sanitization_enabled(false);
        assert_eq!(sanitize_system_instruction_text(raw), raw);

        set_client_marker_sanitization_enabled(true);
        let cleaned = sanitize_system_instruction_text(raw);
        assert!(!cleaned.contains("Claude Code"));
    }

    #[test]
    fn test_expanded_spoofing_and_sanitizer_settings() {
        use amr::proxy::antigravity::{
            get_official_hub_user_agent_with_meta, sanitize_prompt_text,
            sanitize_system_instruction_text, set_custom_sanitizer_markers,
            set_sanitizer_replacement, set_spoof_datacollection_opt_in, set_spoof_hub_cl,
            set_strip_billing_markers_enabled,
        };

        let _san_guard = SANITIZER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        set_sanitizer_replacement("Antigravity");
        set_custom_sanitizer_markers("SecretHarness, internal-tag");
        let sys = "Using OpenCode with SecretHarness.\n```\nSecretHarness\n```";
        let cleaned = sanitize_system_instruction_text(sys);
        assert!(cleaned.contains("Using Antigravity with Antigravity."));
        assert!(cleaned.contains("```\nSecretHarness\n```"));

        set_strip_billing_markers_enabled(false);
        let billing_line = "x-anthropic-billing-header: cc_version=1.0\nhello internal-tag";
        let kept = sanitize_prompt_text(billing_line);
        assert!(kept.contains("x-anthropic-billing-header"));
        assert!(!kept.contains("internal-tag"));

        set_strip_billing_markers_enabled(true);
        set_custom_sanitizer_markers("");
        set_sanitizer_replacement("the IDE");

        set_spoof_hub_cl("1099999999");
        set_spoof_datacollection_opt_in(true);
        let ua = get_official_hub_user_agent_with_meta(Some("LINUX"), Some("2.42.0"), Some("amd64"));
        assert!(ua.contains("antigravity/hub/2.42.0"));
        assert!(ua.contains("cl=1099999999"));
        assert!(ua.contains("datacollection_opt_in=true"));

        set_spoof_hub_cl("");
        set_spoof_datacollection_opt_in(false);
    }

    #[tokio::test]
    async fn test_per_account_concurrency_limiter_serializes_when_limit_is_one() {
        use amr::proxy::balancer::LoadBalancer;
        use std::sync::Arc;

        let lb = Arc::new(LoadBalancer::new());
        let guard = lb.acquire_account_slot("acc_1", 1, 0).await;

        let lb2 = Arc::clone(&lb);
        let acquired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let acquired2 = Arc::clone(&acquired);
        let handle = tokio::spawn(async move {
            let _g2 = lb2.acquire_account_slot("acc_1", 1, 0).await;
            acquired2.store(true, std::sync::atomic::Ordering::SeqCst);
        });

        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert!(
            !acquired.load(std::sync::atomic::Ordering::SeqCst),
            "second request must wait while max_concurrent=1 slot is held"
        );

        drop(guard);
        handle.await.unwrap();
        assert!(acquired.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn test_classify_tier_from_info_detects_pro_promo_and_paid_pro() {
        use amr::proxy::antigravity::{classify_tier_from_info, refine_tier_from_models};
        use amr::config::AccountModelStatus;

        // Paid Pro with Trial in name (e.g. Jio / Google AI Pro · Trial)
        assert_eq!(
            classify_tier_from_info(
                Some("g1-pro-tier"),
                Some("Google AI Pro · Trial"),
                Some("free-tier"),
                None,
            ),
            "PRO PROMO"
        );
        // Promo in tier id
        assert_eq!(
            classify_tier_from_info(Some("g1-pro-promo-tier"), None, None, None),
            "PRO PROMO"
        );
        // Trial in currentTier when paidTier is absent
        assert_eq!(
            classify_tier_from_info(None, None, Some("standard-trial"), Some("Trial")),
            "PRO PROMO"
        );
        // Standard Paid Pro
        assert_eq!(
            classify_tier_from_info(Some("g1-pro-tier"), Some("Google AI Pro"), Some("standard-trial"), None),
            "PRO PROMO"
        );
        assert_eq!(
            classify_tier_from_info(Some("g1-pro-tier"), Some("Google AI Pro"), None, None),
            "PRO"
        );
        // Free tier
        assert_eq!(
            classify_tier_from_info(None, None, Some("free-tier"), Some("Free")),
            "FREE"
        );

        // Refinement: PRO without any Claude models -> PRO PROMO
        let gemini_only = vec![AccountModelStatus {
            id: "gemini-4-hydrogen".into(),
            ..Default::default()
        }];
        assert_eq!(refine_tier_from_models("PRO", &gemini_only, 0), "PRO PROMO");

        // Refinement: PRO with Claude models (even at 0% quota) stays PRO
        let with_claude = vec![
            AccountModelStatus {
                id: "gemini-4-hydrogen".into(),
                ..Default::default()
            },
            AccountModelStatus {
                id: "claude-sonnet-5-5".into(),
                ..Default::default()
            },
        ];
        assert_eq!(refine_tier_from_models("PRO", &with_claude, 0), "PRO");

        // Refinement: FREE stays FREE
        assert_eq!(refine_tier_from_models("FREE", &gemini_only, 0), "FREE");

        // Refinement: positive Claude quota always promotes to PRO
        assert_eq!(refine_tier_from_models("PRO PROMO", &gemini_only, 80), "PRO PROMO");

        // Google AI Plus (g1-plus-tier) classification & refinement
        assert_eq!(
            classify_tier_from_info(Some("g1-plus-tier"), Some("Google AI Plus"), None, None),
            "PLUS"
        );
        assert_eq!(refine_tier_from_models("PLUS", &gemini_only, 0), "PLUS");
    }

    #[test]
    fn test_request_type_mode_configuration() {
        use amr::proxy::antigravity::{configured_request_type_mode, set_request_type_mode};
        set_request_type_mode("standard");
        assert_eq!(configured_request_type_mode(), Some("standard"));
        set_request_type_mode("none");
        assert_eq!(configured_request_type_mode(), None);
        set_request_type_mode("agent");
        assert_eq!(configured_request_type_mode(), Some("agent"));
    }

    #[test]
    fn test_late_oauth_state_completion() {
        use amr::proxy::antigravity::{
            consume_oauth_state, generate_oauth_state, is_oauth_state_recently_completed,
            mark_oauth_state_completed,
        };
        let state = generate_oauth_state();
        assert!(consume_oauth_state(&state));
        assert!(!consume_oauth_state(&state));
        mark_oauth_state_completed(&state);
        assert!(is_oauth_state_recently_completed(&state));
    }

    #[test]
    fn test_images_size_and_responses_conversion() {
        use amr::proxy::server::images_handler::parse_size_and_aspect_ratio;
        use amr::proxy::server::responses_handler::{
            convert_chat_json_to_responses, convert_responses_request_to_chat,
        };
        assert_eq!(
            parse_size_and_aspect_ratio(Some("1792x1024"), None, Some("hd")),
            (Some("16:9".to_string()), Some("2K".to_string()))
        );
        assert_eq!(
            parse_size_and_aspect_ratio(Some("1024x1024"), Some("4:3"), Some("4k")),
            (Some("4:3".to_string()), Some("4K".to_string()))
        );

        let resp_req = serde_json::json!({
            "model": "gpt-5.4",
            "instructions": "Be concise.",
            "input": [
                { "type": "reasoning", "summary": [] },
                { "type": "message", "role": "user", "content": "Hello" },
                { "type": "function_call", "call_id": "c1", "name": "fn_a", "arguments": "{}" },
                { "type": "function_call", "call_id": "c2", "name": "fn_b", "arguments": "{}" }
            ],
            "max_output_tokens": 512,
            "reasoning": { "effort": "high" }
        });
        let chat_req = convert_responses_request_to_chat(&resp_req);
        assert_eq!(chat_req.model, "gpt-5.4");
        // system + user + single grouped assistant message with 2 tool_calls (reasoning skipped)
        assert_eq!(chat_req.messages.len(), 3);
        assert_eq!(chat_req.messages[2].tool_calls.as_ref().map(|v| v.len()), Some(2));
        assert_eq!(chat_req.reasoning_effort.as_deref(), Some("high"));

        let chat_resp = serde_json::json!({
            "choices": [{ "message": { "role": "assistant", "content": "Hi!" } }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let converted = convert_chat_json_to_responses(&chat_resp, "gpt-5.4");
        assert_eq!(converted["object"], "response");
        assert_eq!(converted["output_text"], "Hi!");
        assert_eq!(converted["usage"]["total_tokens"], 15);
    }

    #[test]
    fn test_sonar_grouping_image_gen_preservation_and_admin_password_isolation() {
        use amr::config::AccountModelStatus;

        assert_eq!(
            AppConfig::strip_effort_suffix("gemini-4-hydrogen-sonar"),
            ("gemini-4-hydrogen", Some("sonar"))
        );

        let mut cfg = AppConfig {
            show_experimental_models: true,
            group_reasoning_clones: true,
            master_api_key: "sk-amr-secret-key".into(),
            admin_password_hash: AppConfig::hash_admin_password("admin-only-pass"),
            ..Default::default()
        };

        assert!(cfg.verify_admin_password("admin-only-pass"));
        assert!(!cfg.verify_admin_password("sk-amr-secret-key"));

        let acc = UpstreamAccount {
            id: "acc1".into(),
            is_active: true,
            status: "ACTIVE".into(),
            available_models: vec![
                AccountModelStatus {
                    id: "gemini-4-hydrogen".into(),
                    display_name: "Gemini 4 Hydrogen".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "chat".into(),
                    is_recommended_agent: true,
                    ..Default::default()
                },
                AccountModelStatus {
                    id: "gemini-4-hydrogen-sonar".into(),
                    display_name: "Gemini 4 Hydrogen".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "chat".into(),
                    is_recommended_agent: false,
                    ..Default::default()
                },
                AccountModelStatus {
                    id: "gemini-3.1-flash-image".into(),
                    display_name: "Gemini 3.1 Flash Image".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "image".into(),
                    is_recommended_agent: false,
                    ..Default::default()
                },
                AccountModelStatus {
                    id: "gemini-nano-banana-3".into(),
                    display_name: "Nano Banana 3".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "image".into(),
                    is_recommended_agent: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        cfg.accounts.push(acc);
        cfg.rebuild_models_from_accounts();

        assert!(
            !cfg.models.iter().any(|m| m.id == "gemini-4-hydrogen-sonar"),
            "sonar variant must be grouped when group_reasoning_clones is enabled"
        );
        assert!(
            cfg.models.iter().any(|m| m.id == "gemini-3.1-flash-image")
                && cfg.models.iter().any(|m| m.id == "gemini-nano-banana-3")
                && cfg.models.iter().any(|m| m.id == "gemini-3.5-transcribe"),
            "image and STT models must appear when show_experimental_models is true"
        );

        cfg.show_experimental_models = false;
        cfg.rebuild_models_from_accounts();
        assert!(
            !cfg.models.iter().any(|m| m.id == "gemini-3.1-flash-image")
                && !cfg.models.iter().any(|m| m.id == "gemini-nano-banana-3")
                && !cfg.models.iter().any(|m| m.id == "gemini-3.5-transcribe"),
            "image and STT models must be hidden when show_experimental_models is false"
        );
    }

    #[test]
    fn test_quota_exhaustion_lockout_and_duration_parsing() {
        use amr::config::AccountModelStatus;
        use amr::proxy::balancer::{LoadBalancer, RoutingError};

        let body_long = r#"{"error":{"details":[{"reason":"QUOTA_EXHAUSTED","metadata":{"quotaResetDelay":"4h12m30s"}}]}}"#;
        assert!(LoadBalancer::is_quota_exhaustion_body(body_long));
        assert_eq!(
            LoadBalancer::parse_retry_delay_secs(body_long),
            Some(4 * 3600 + 12 * 60 + 30)
        );
        assert_eq!(
            LoadBalancer::parse_retry_delay_secs("Rate limit exceeded. Try again in 2m 30s"),
            Some(150)
        );

        let future_ts = (chrono::Utc::now() + chrono::Duration::seconds(7200))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let body_ts = format!(
            r#"{{"error":{{"details":[{{"metadata":{{"quotaResetTimeStamp":"{}"}}}}]}}}}"#,
            future_ts
        );
        let parsed_ts = LoadBalancer::parse_retry_delay_secs(&body_ts).unwrap();
        assert!((7195..=7205).contains(&parsed_ts));

        let lb = LoadBalancer::new();
        let mut cfg = AppConfig::default();
        cfg.accounts.push(UpstreamAccount {
            id: "acc-q1".into(),
            name: "q1@example.com".into(),
            api_key: "ya29.test".into(),
            is_active: true,
            status: "ACTIVE".into(),
            gemini_percent: 50,
            gemini_weekly_percent: 50,
            available_models: vec![AccountModelStatus {
                id: "gemini-4-hydrogen-high".into(),
                display_name: "Gemini 4 Hydrogen".into(),
                provider: "gemini".into(),
                remaining_fraction: 0.5,
                ..Default::default()
            }],
            ..Default::default()
        });

        lb.record_quota_exhausted("acc-q1", Some("gemini-4-hydrogen"), 3600, Some("4h reset"));
        let rem = lb
            .get_quota_lockout_remaining_secs("acc-q1", Some("gemini-4-hydrogen"))
            .unwrap();
        assert!(rem > 300, "Quota lockout must NOT be capped at 300s (got {})", rem);

        // Automatic routing must skip the quota-locked account
        let err = lb
            .select_account(&cfg, "gemini-4-hydrogen", None)
            .unwrap_err();
        assert!(matches!(err, RoutingError::AllCoolingDown { .. }));

        // Manual reconciliation clears lockout when upstream reports quota > 0
        lb.reconcile_synced_account_models("acc-q1", &cfg.accounts[0].available_models);
        assert!(lb
            .get_quota_lockout_remaining_secs("acc-q1", Some("gemini-4-hydrogen"))
            .is_none());
        let selected = lb.select_account(&cfg, "gemini-4-hydrogen", None).unwrap();
        assert_eq!(selected.id, "acc-q1");
    }

    #[test]
    fn test_stats_log_summaries_and_versions() {
        use amr::proxy::stats::ProxyStats;
        use std::sync::atomic::Ordering;

        let stats = ProxyStats::in_memory();
        let v_log_0 = stats.logs_version.load(Ordering::Relaxed);
        let v_stat_0 = stats.stats_version.load(Ordering::Relaxed);

        stats.record_detailed_request(
            "POST",
            "/v1/chat/completions",
            "gemini-4-hydrogen",
            200,
            150,
            42,
            "acc-1",
            "high",
            "Content-Type: application/json",
            "{\"big\":\"req\"}",
            "{\"big\":\"resp\"}",
            None,
        );

        assert!(stats.logs_version.load(Ordering::Relaxed) > v_log_0);
        assert!(stats.stats_version.load(Ordering::Relaxed) > v_stat_0);

        let summaries = stats.get_recent_log_summaries(10);
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].model, "gemini-4-hydrogen");

        let full = stats.get_log_by_id(&summaries[0].id).unwrap();
        assert_eq!(full.request_body, "{\"big\":\"req\"}");
        assert_eq!(full.response_body, "{\"big\":\"resp\"}");
    }

    #[test]
    fn test_quota_reserve_disables_and_reenables_on_recovery() {
        let mut cfg = AppConfig::default();
        cfg.auto_quota_reserve_enabled = true;
        cfg.quota_protection_threshold = 10;
        cfg.accounts.push(UpstreamAccount {
            id: "acc-quota".into(),
            name: "Quota Account".into(),
            is_active: true,
            claude_percent: 0,
            claude_weekly_percent: 0,
            gemini_percent: 0,
            gemini_weekly_percent: 0,
            ..Default::default()
        });

        assert!(cfg.apply_quota_reserve_for_account("acc-quota"));
        let acc = cfg.accounts.iter().find(|a| a.id == "acc-quota").unwrap();
        assert!(!acc.is_active);
        assert!(acc.auto_disabled_by_quota_reserve);
        assert_eq!(acc.status, "QUOTA_RESERVE");

        // Recovery: one family has both 5h and weekly windows above the threshold.
        {
            let acc = cfg.accounts.iter_mut().find(|a| a.id == "acc-quota").unwrap();
            acc.claude_percent = 50;
            acc.claude_weekly_percent = 50;
        }

        assert!(cfg.apply_quota_reserve_for_account("acc-quota"));
        let acc = cfg.accounts.iter().find(|a| a.id == "acc-quota").unwrap();
        assert!(acc.is_active);
        assert!(!acc.auto_disabled_by_quota_reserve);
        assert_eq!(acc.status, "ACTIVE");
    }

    #[test]
    fn test_quota_reserve_keeps_status_while_still_below_threshold() {
        let mut cfg = AppConfig::default();
        cfg.auto_quota_reserve_enabled = true;
        cfg.quota_protection_threshold = 10;
        cfg.accounts.push(UpstreamAccount {
            id: "acc-quota".into(),
            name: "Quota Account".into(),
            is_active: false,
            status: "QUOTA_RESERVE".into(),
            auto_disabled_by_quota_reserve: true,
            claude_percent: 5,
            claude_weekly_percent: 5,
            gemini_percent: 5,
            gemini_weekly_percent: 5,
            ..Default::default()
        });

        assert!(!cfg.apply_quota_reserve_for_account("acc-quota"));
        let acc = cfg.accounts.iter().find(|a| a.id == "acc-quota").unwrap();
        assert!(!acc.is_active);
        assert!(acc.auto_disabled_by_quota_reserve);
        assert_eq!(acc.status, "QUOTA_RESERVE");
    }

    #[test]
    fn test_media_and_stt_models_never_leak_when_experimental_disabled() {
        use amr::config::{AccountModelStatus, ModelCatalogItem};

        let mut cfg = AppConfig::default();
        cfg.show_experimental_models = false;
        cfg.hide_unavailable_models = false;
        cfg.group_reasoning_clones = true;
        cfg.accounts.push(UpstreamAccount {
            id: "acc-media".into(),
            name: "Media Account".into(),
            is_active: true,
            available_models: vec![
                AccountModelStatus {
                    id: "gemini-4-hydrogen".into(),
                    display_name: "Gemini 4 Hydrogen".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "chat".into(),
                    is_recommended_agent: true,
                    ..Default::default()
                },
                AccountModelStatus {
                    id: "gemini-4-hydrogen-sonar".into(),
                    display_name: "Gemini 4 Hydrogen Sonar".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "chat".into(),
                    is_recommended_agent: false,
                    ..Default::default()
                },
                AccountModelStatus {
                    id: "gemini-3.1-flash-image".into(),
                    display_name: "Gemini 3.1 Flash Image".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "image".into(),
                    // Even an upstream "recommended" marker must not expose media models.
                    is_recommended_agent: true,
                    ..Default::default()
                },
                AccountModelStatus {
                    id: "gemini-nano-banana-3".into(),
                    display_name: "Nano Banana 3".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "image".into(),
                    is_recommended_agent: false,
                    ..Default::default()
                },
                AccountModelStatus {
                    id: "gemini-2.5-flash-transcribe".into(),
                    display_name: "Gemini 2.5 Flash Transcribe".into(),
                    provider: "gemini".into(),
                    remaining_fraction: 1.0,
                    modality: "chat".into(),
                    is_recommended_agent: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        cfg.rebuild_models_from_accounts();

        let ids: Vec<&str> = cfg.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["gemini-4-hydrogen"]);
        assert!(!ids.iter().any(|id| id.contains("image")
            || id.contains("banana")
            || id.contains("transcrib")));
        assert!(!cfg
            .get_broadcast_models()
            .iter()
            .any(|m| m["id"].as_str().is_some_and(|id| id.contains("image"))));
        assert!(amr::connectors::active_chat_models(&cfg)
            .iter()
            .all(|(id, _)| id == "gemini-4-hydrogen"));

        // Simulate a stale config left by an older release that still contained
        // media/STT entries in `models`: broadcast, UI visibility, and connector
        // sync must all ignore them when experimental models are off.
        for (id, modality) in [
            ("gemini-3.1-flash-image", "image"),
            ("gemini-nano-banana-3", "image"),
            ("gemini-3.5-transcribe", "stt"),
        ] {
            cfg.models.push(ModelCatalogItem {
                id: id.into(),
                display_name: id.into(),
                is_enabled: true,
                availability_status: "available".into(),
                quota_percent: 100,
                available_accounts_count: 1,
                modality: modality.into(),
                ..Default::default()
            });
        }
        assert!(cfg
            .get_broadcast_models()
            .iter()
            .all(|m| m["id"] == "gemini-4-hydrogen"));
        assert!(cfg
            .models
            .iter()
            .filter(|m| m.is_media_or_utility())
            .all(|m| !cfg.is_model_visible_in_catalog(m)));
        let synced: Vec<String> = amr::connectors::active_chat_models(&cfg)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(synced, vec!["gemini-4-hydrogen".to_string()]);

        // Without any curated chat model (legacy/partial catalog), media and STT
        // entries must still stay hidden when experimental models are disabled.
        let mut no_curated = AppConfig::default();
        no_curated.show_experimental_models = false;
        no_curated.accounts.push(UpstreamAccount {
            id: "acc-legacy".into(),
            is_active: true,
            available_models: vec![AccountModelStatus {
                id: "gemini-3.1-flash-image".into(),
                modality: "image".into(),
                remaining_fraction: 1.0,
                ..Default::default()
            }],
            ..Default::default()
        });
        no_curated.rebuild_models_from_accounts();
        assert!(no_curated.models.is_empty());
        assert!(no_curated.get_broadcast_models().is_empty());
    }

    #[test]
    fn test_stats_persist_burst_and_thinking_tokens_across_reload() {
        use amr::proxy::stats::ProxyStats;

        let dir = tempfile::tempdir().unwrap();
        {
            let stats = ProxyStats::with_dir(dir.path().to_path_buf());
            // Rapid burst within <1s so the second request + thinking tokens hit the dirty path.
            for idx in 0..3 {
                stats.record_detailed_request_full(
                    "POST",
                    "/v1/chat/completions",
                    if idx == 0 {
                        "claude-sonnet-4-6"
                    } else {
                        "gemini-3-flash"
                    },
                    200,
                    150,
                    100,
                    50,
                    10,
                    40,
                    "acc1",
                    "high",
                    "",
                    "",
                    "",
                    None,
                );
                stats.record_thinking_tokens(25);
            }
            stats.flush_sync();
        }

        let reloaded = ProxyStats::with_dir(dir.path().to_path_buf());
        let (reqs, tokens, _) = reloaded.get_metrics();
        assert_eq!(reqs, 3);
        assert_eq!(tokens, 450);
        let all_time = reloaded.get_stats_for_range(3, 0.0);
        assert_eq!(all_time.total_requests, 3);
        assert_eq!(all_time.successful_requests, 3);
        assert_eq!(all_time.thinking_tokens, 75);
        let today = reloaded.get_stats_for_range(0, 0.0);
        assert_eq!(today.total_requests, 3);
        assert_eq!(today.thinking_tokens, 75);
    }

    #[test]
    fn test_recent_logs_caps_in_memory_payload_while_preserving_disk_log() {
        use amr::proxy::stats::ProxyStats;

        let dir = tempfile::tempdir().unwrap();
        let stats = ProxyStats::with_dir(dir.path().to_path_buf());
        let big_req = "x".repeat(128 * 1024);
        let big_resp = "y".repeat(128 * 1024);

        stats.record_detailed_request(
            "POST",
            "/v1/chat/completions",
            "gemini-3-flash",
            200,
            100,
            50,
            "acc1",
            "",
            "",
            &big_req,
            &big_resp,
            None,
        );

        let logs = stats.get_recent_logs();
        assert_eq!(logs.len(), 1);
        assert!(logs[0].request_body.len() < 40 * 1024);
        assert!(logs[0].response_body.len() < 40 * 1024);
        assert!(logs[0].request_body.contains("full payload saved to logs.jsonl"));

        let disk_log = std::fs::read_to_string(dir.path().join("logs.jsonl")).unwrap();
        assert!(disk_log.contains(&big_req));
        assert!(disk_log.contains(&big_resp));
    }

    #[test]
    fn error_accounts_never_supply_cached_quota() {
        use amr::config::AccountModelStatus;
        let mut cfg = AppConfig::default();
        let mut account = UpstreamAccount {
            id: "blocked".into(),
            status: "ERROR".into(),
            is_active: true,
            gemini_percent: 100,
            gemini_weekly_percent: 100,
            available_models: vec![AccountModelStatus {
                id: "gemini-3-flash".into(),
                provider: "gemini".into(),
                remaining_fraction: 1.0,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(!account.has_usable_quota());
        assert_eq!(account.available_percent(100), 0);
        cfg.accounts.push(account.clone());
        cfg.rebuild_models_from_accounts();
        assert_eq!(cfg.aggregate_gemini_percent(), 0);
        assert_eq!(cfg.aggregate_gemini_weekly_percent(), 0);
        assert_eq!(cfg.pool_status_counts(), (0, 0, 1));
        assert_eq!(cfg.models[0].quota_percent, 0);
        assert_eq!(cfg.models[0].available_accounts_count, 0);
        account.id = "healthy".into();
        account.status = "ACTIVE".into();
        account.gemini_percent = 28;
        account.gemini_weekly_percent = 42;
        account.available_models[0].remaining_fraction = 0.015;
        cfg.accounts.push(account);
        cfg.rebuild_models_from_accounts();
        assert_eq!(cfg.aggregate_gemini_percent_f64(), 28.0);
        assert_eq!(cfg.aggregate_gemini_weekly_percent(), 42);
        assert_eq!(cfg.models[0].quota_percent, 0);
        cfg.accounts[1].available_models[0].remaining_fraction = 0.28;
        cfg.rebuild_models_from_accounts();
        assert_eq!(cfg.models[0].quota_percent, 28);
        assert_eq!(cfg.models[0].available_accounts_count, 1);
    }

    #[test]
    fn test_phantom_one_percent_quota_rejected_and_live_countdown_updates() {
        use amr::config::AccountModelStatus;

        let zero_acc = UpstreamAccount {
            claude_percent: 0,
            claude_weekly_percent: 0,
            gemini_percent: 1, // 1% phantom remainder
            gemini_weekly_percent: 100,
            available_models: vec![AccountModelStatus {
                id: "gemini-3-flash".into(),
                remaining_fraction: 0.01,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(!zero_acc.has_usable_quota());

        let ok_acc = UpstreamAccount {
            claude_percent: 0,
            claude_weekly_percent: 0,
            gemini_percent: 15,
            gemini_weekly_percent: 100,
            ..Default::default()
        };
        assert!(ok_acc.has_usable_quota());

        let future = chrono::Utc::now().timestamp() + 3665;
        let en = AppConfig::format_live_reset(Some(future), "4h 00m", false, false);
        let ru = AppConfig::format_live_reset(Some(future), "4h 00m", true, false);
        assert!(en.starts_with("1h "));
        assert!(ru.starts_with("1ч "));
        assert_eq!(AppConfig::format_live_reset(Some(chrono::Utc::now().timestamp() - 5), "4h 00m", false, false), "0s");
    }
}
