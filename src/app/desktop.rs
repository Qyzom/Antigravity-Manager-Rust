use super::i18n_bridge::apply_translations;
use crate::{AccountData, ConnectorItemData, LogEntryData, MainWindow, ModelItemData};
use amr::i18n::{get_translations, Language};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::rc::Rc;

#[cfg(target_os = "linux")]
pub(crate) fn setup_linux_desktop_integration() {
    if let Some(home) = dirs::home_dir() {
        let app_dir = home.join(".local/share/applications");
        let icons_base = home.join(".local/share/icons/hicolor");
        let pixmaps_dir = home.join(".local/share/pixmaps");
        let fonts_dir = home.join(".local/share/fonts/amr");

        let _ = std::fs::create_dir_all(&app_dir);
        let _ = std::fs::create_dir_all(&pixmaps_dir);
        let _ = std::fs::create_dir_all(&fonts_dir);

        let icon_sizes: [(u32, &[u8]); 7] = [
            (16, include_bytes!("../../assets/icons/logo_16.png").as_slice()),
            (32, include_bytes!("../../assets/icons/logo_32.png").as_slice()),
            (48, include_bytes!("../../assets/icons/logo_48.png").as_slice()),
            (64, include_bytes!("../../assets/icons/logo_64.png").as_slice()),
            (
                128,
                include_bytes!("../../assets/icons/logo_128.png").as_slice(),
            ),
            (
                256,
                include_bytes!("../../assets/icons/logo_256.png").as_slice(),
            ),
            (
                512,
                include_bytes!("../../assets/icons/logo_512.png").as_slice(),
            ),
        ];

        for (sz, bytes) in icon_sizes {
            let sz_dir = icons_base.join(format!("{}x{}/apps", sz, sz));
            let _ = std::fs::create_dir_all(&sz_dir);
            let _ = std::fs::write(sz_dir.join("amr.png"), bytes);
        }

        let _ = std::fs::write(
            pixmaps_dir.join("amr.png"),
            include_bytes!("../../assets/icons/logo_256.png"),
        );
        let _ = std::fs::write(
            home.join(".local/share/icons").join("amr.png"),
            include_bytes!("../../assets/icons/logo_256.png"),
        );
        let _ = std::fs::write(
            fonts_dir.join("Unbounded.ttf"),
            include_bytes!("../../ui/fonts/Unbounded.ttf"),
        );

        let exec_path = if let Ok(appimage) = std::env::var("APPIMAGE") {
            appimage
        } else if let Ok(exe) = std::env::current_exe() {
            exe.to_string_lossy().to_string()
        } else {
            "amr".to_string()
        };

        let desktop_content = format!(
            "[Desktop Entry]\n\
            Name=AMR\n\
            Comment=AMR (Antigravity Manager Rust) — Ultra-lightweight AI Protocol Proxy\n\
            Exec=\"{}\"\n\
            Icon=amr\n\
            Terminal=false\n\
            Type=Application\n\
            Categories=Development;Network;Utility;\n\
            StartupNotify=false\n\
            StartupWMClass=amr\n\
            Keywords=ai;proxy;openai;claude;gemini;antigravity;amr;\n",
            exec_path
        );

        let has_external_desktop = if let Ok(entries) = std::fs::read_dir(&app_dir) {
            entries.filter_map(|e| e.ok()).any(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name != "amr.desktop"
                    && (name.starts_with("amr-")
                        || name.starts_with("io.github.amr")
                        || name.starts_with("appimagekit_amr"))
                    && name.ends_with(".desktop")
            })
        } else {
            false
        };

        let desktop_file = app_dir.join("amr.desktop");
        let managed_by_integrator = std::fs::read_to_string(&desktop_file)
            .map(|c| c.contains("DESKTOPINTEGRATION=1") || c.contains("X-AppImage-Name="))
            .unwrap_or(false);
        if has_external_desktop {
            if desktop_file.exists() && !managed_by_integrator {
                let _ = std::fs::remove_file(&desktop_file);
            }
        } else if !managed_by_integrator {
            let _ = std::fs::write(&desktop_file, desktop_content);
        }

        let _ = std::process::Command::new("update-desktop-database")
            .arg(&app_dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .arg("-f")
            .arg("-t")
            .arg(&icons_base)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        let _ = std::process::Command::new("fc-cache")
            .arg("-f")
            .arg(&fonts_dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
    }
}

pub(crate) fn capture_and_save_screenshots(target_dir: &str) -> Result<(), Box<dyn std::error::Error>> {
    let main_window = MainWindow::new()?;
    apply_translations(&main_window, Language::En);

    main_window.set_proxy_running(true);
    main_window.set_proxy_port(8045);
    main_window.set_proxy_host("127.0.0.1".into());
    main_window.set_total_requests("1,428".into());
    main_window.set_total_tokens("384.2k".into());
    main_window.set_avg_latency("412 ms".into());
    main_window.set_app_memory("22.4 MB".into());
    main_window.set_healthy_accounts_count(2);

    main_window.set_global_claude_percent(100);
    main_window.set_global_claude_label("100% Available".into());
    main_window.set_global_claude_reset("in 2h 44m".into());
    main_window.set_global_claude_weekly_percent(81);
    main_window.set_global_claude_weekly_label("81% Available".into());
    main_window.set_global_claude_weekly_reset("in 3d 11h".into());

    main_window.set_global_gemini_percent(91);
    main_window.set_global_gemini_label("91% Available".into());
    main_window.set_global_gemini_reset("in 4h 08m".into());
    main_window.set_global_gemini_weekly_percent(28);
    main_window.set_global_gemini_weekly_label("28% Available".into());
    main_window.set_global_gemini_weekly_reset("in 3d 11h".into());

    let accounts = vec![
        AccountData {
            id: "acc_1".into(),
            name: "t0***l@gmail.com".into(),
            provider: "Google Antigravity".into(),
            base_url: "https://cloudcode-pa.googleapis.com".into(),
            api_key_masked: "ya29.a0AehfTO...".into(),
            fingerprint: "Google Antigravity Client (1.107.0)".into(),
            proxy_url: "".into(),
            tier: "PRO".into(),
            quota_used: 17510,
            quota_limit: 100000,
            quota_percent: 82,
            quota_reset: "in 4h 08m".into(),
            claude_percent: 100,
            claude_pct_text: "100%".into(),
            claude_reset: "in 2h 44m".into(),
            claude_weekly_percent: 100,
            claude_weekly_pct_text: "100%".into(),
            claude_weekly_reset: "in 4d 21h".into(),
            gemini_percent: 82,
            gemini_pct_text: "82%".into(),
            gemini_reset: "in 4h 08m".into(),
            gemini_weekly_percent: 48,
            gemini_weekly_pct_text: "48%".into(),
            gemini_weekly_reset: "in 4d 21h".into(),
            status: "ACTIVE".into(),
            is_active: true,
            error_message: "".into(),
            is_updating: false,
            update_status_text: "".into(),
            added_at_text: "2 days ago".into(),
        },
        AccountData {
            id: "acc_2".into(),
            name: "ag***t@gmail.com".into(),
            provider: "Google Antigravity".into(),
            base_url: "https://cloudcode-pa.googleapis.com".into(),
            api_key_masked: "ya29.a0AehfTO...".into(),
            fingerprint: "Google Antigravity Client (1.107.0)".into(),
            proxy_url: "".into(),
            tier: "PRO".into(),
            quota_used: 91882,
            quota_limit: 100000,
            quota_percent: 8,
            quota_reset: "in 49h 50m".into(),
            claude_percent: 100,
            claude_pct_text: "100%".into(),
            claude_reset: "in 4h 00m".into(),
            claude_weekly_percent: 62,
            claude_weekly_pct_text: "62%".into(),
            claude_weekly_reset: "in 1d 02h".into(),
            gemini_percent: 100,
            gemini_pct_text: "100%".into(),
            gemini_reset: "in 4h 00m".into(),
            gemini_weekly_percent: 8,
            gemini_weekly_pct_text: "8%".into(),
            gemini_weekly_reset: "in 2d 01h".into(),
            status: "ACTIVE".into(),
            is_active: true,
            error_message: "".into(),
            is_updating: false,
            update_status_text: "".into(),
            added_at_text: "2 days ago".into(),
        },
    ];
    main_window.set_accounts(Rc::new(VecModel::from(accounts)).into());

    main_window.set_master_api_key("sk-amr-v110-demo-master-key-98765432".into());
    main_window.set_master_key_visible(false);

    let models = vec![
        ModelItemData {
            id: "gemini-4-hydrogen".into(),
            display_name: "Gemini 4 Hydrogen".into(),
            provider: "google".into(),
            tier: "PRO".into(),
            is_enabled: true,
            supports_thinking: true,
            modality: "chat".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 100,
            notice: "".into(),
            available_accounts_count: 2,
        },
        ModelItemData {
            id: "gemini-4-carbon".into(),
            display_name: "Gemini 4 Carbon".into(),
            provider: "google".into(),
            tier: "PRO".into(),
            is_enabled: true,
            supports_thinking: true,
            modality: "chat".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 100,
            notice: "".into(),
            available_accounts_count: 2,
        },
        ModelItemData {
            id: "gemini-4-neon".into(),
            display_name: "Gemini 4 Neon".into(),
            provider: "google".into(),
            tier: "PRO".into(),
            is_enabled: true,
            supports_thinking: true,
            modality: "chat".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 91,
            notice: "".into(),
            available_accounts_count: 2,
        },
        ModelItemData {
            id: "claude-opus-5-5".into(),
            display_name: "Claude Opus 5.5".into(),
            provider: "anthropic".into(),
            tier: "PRO".into(),
            is_enabled: true,
            supports_thinking: true,
            modality: "chat".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 100,
            notice: "".into(),
            available_accounts_count: 2,
        },
        ModelItemData {
            id: "claude-sonnet-5-5".into(),
            display_name: "Claude Sonnet 5.5".into(),
            provider: "anthropic".into(),
            tier: "PRO".into(),
            is_enabled: true,
            supports_thinking: true,
            modality: "chat".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 100,
            notice: "".into(),
            available_accounts_count: 2,
        },
        ModelItemData {
            id: "gemini-3.1-flash-image".into(),
            display_name: "Gemini 3.1 Flash Image".into(),
            provider: "google".into(),
            tier: "PRO".into(),
            is_enabled: true,
            supports_thinking: false,
            modality: "image".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 91,
            notice: "".into(),
            available_accounts_count: 2,
        },
        ModelItemData {
            id: "gemini-nano-banana-3".into(),
            display_name: "Nano Banana 3".into(),
            provider: "google".into(),
            tier: "FREE".into(),
            is_enabled: true,
            supports_thinking: false,
            modality: "image".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 91,
            notice: "".into(),
            available_accounts_count: 2,
        },
        ModelItemData {
            id: "gemini-3.5-transcribe".into(),
            display_name: "Gemini 3.5 Transcribe (Audio STT)".into(),
            provider: "google".into(),
            tier: "FREE".into(),
            is_enabled: true,
            supports_thinking: false,
            modality: "audio".into(),
            availability_status: "ACTIVE".into(),
            quota_percent: 91,
            notice: "".into(),
            available_accounts_count: 2,
        },
    ];
    main_window.set_models(Rc::new(VecModel::from(models)).into());

    let logs = vec![
        LogEntryData {
            id: "req_01".into(),
            time: "19:02:14".into(),
            method: "POST".into(),
            path: "/v1/chat/completions (stream)".into(),
            model: "gemini-4-hydrogen".into(),
            status: 200,
            tokens: 520,
            latency_ms: 1420,
        },
        LogEntryData {
            id: "req_02".into(),
            time: "19:01:50".into(),
            method: "POST".into(),
            path: "/v1/messages (stream)".into(),
            model: "claude-opus-5-5".into(),
            status: 200,
            tokens: 1850,
            latency_ms: 3210,
        },
        LogEntryData {
            id: "req_03".into(),
            time: "19:00:22".into(),
            method: "POST".into(),
            path: "/v1/chat/completions (stream)".into(),
            model: "claude-sonnet-5-5".into(),
            status: 200,
            tokens: 890,
            latency_ms: 1940,
        },
        LogEntryData {
            id: "req_04".into(),
            time: "18:59:05".into(),
            method: "GET".into(),
            path: "/v1/models".into(),
            model: "system".into(),
            status: 200,
            tokens: 0,
            latency_ms: 2,
        },
    ];
    main_window.set_log_entries(Rc::new(VecModel::from(logs)).into());

    let t = get_translations(Language::En);
    let demo_connectors: Vec<ConnectorItemData> = amr::connectors::CONNECTORS
        .iter()
        .map(|desc| {
            let enabled = matches!(
                desc.id,
                "opencode_api" | "opencode_mcp" | "claude_code_api" | "claude_code_mcp"
            );
            let path_str = match desc.id {
                "opencode_api" | "opencode_mcp" => "~/.config/opencode/opencode.json",
                "claude_code_api" => "~/.claude/settings.json",
                "claude_code_mcp" => "~/.claude.json",
                "codex_api" | "codex_mcp" => "~/.codex/config.toml",
                "gemini_cli_api" | "gemini_cli_mcp" => "~/.gemini/settings.json",
                "deepseek_harness" => "~/.deepseek/config.json",
                "cursor" => "~/.cursor/mcp.json",
                "cline" => "~/.amr/connectors/cline-amr.json",
                _ => "-",
            };
            let description = match desc.id {
                "opencode_api" => t.conn_opencode_desc.clone(),
                "opencode_mcp" => format!("MCP ({}) -> opencode.json", desc.category),
                "claude_code_api" => t.conn_claude_code_desc.clone(),
                "claude_code_mcp" => format!("MCP ({}) -> ~/.claude.json", desc.category),
                "codex_api" => t.conn_codex_desc.clone(),
                "codex_mcp" => format!("MCP ({}) -> config.toml", desc.category),
                "gemini_cli_api" => t.conn_gemini_cli_desc.clone(),
                "gemini_cli_mcp" => format!("MCP ({}) -> settings.json", desc.category),
                "deepseek_harness" => t.conn_deepseek_harness_desc.clone(),
                "cursor" => t.conn_cursor_desc.clone(),
                "cline" => t.conn_cline_desc.clone(),
                _ => String::new(),
            };
            let (status_text, status_kind) = if enabled {
                (t.conn_status_synced.clone(), "synced")
            } else {
                (t.conn_status_not_synced.clone(), "not_synced")
            };
            ConnectorItemData {
                id: desc.id.into(),
                name: desc.name.into(),
                category: desc.category.into(),
                description: description.into(),
                config_path: path_str.into(),
                enabled,
                status_text: status_text.into(),
                status_kind: status_kind.into(),
            }
        })
        .collect();
    main_window.set_connectors_list(ModelRc::new(VecModel::from(demo_connectors)));

    main_window.set_stat_prompt_tokens("42,840".into());
    main_window.set_stat_completion_tokens("18,410".into());
    main_window.set_stat_thinking_tokens("12,150".into());
    main_window.set_stat_prompt_pct(58);
    main_window.set_stat_comp_pct(25);
    main_window.set_stat_think_pct(17);
    main_window.set_stat_success_rate("99.4%".into());
    main_window.set_stat_success_pct(99);
    main_window.set_stat_error_count("2".into());
    main_window.set_stat_error_pct(1);
    main_window.set_stat_max_latency("3210 ms".into());
    main_window.set_stat_claude_pct(64);
    main_window.set_stat_gemini_pct(36);

    let out_dir = std::path::PathBuf::from(target_dir);
    std::fs::create_dir_all(&out_dir)?;

    let tabs: Vec<(i32, &'static str)> = vec![
        (0, "dashboard.png"),
        (1, "accounts.png"),
        (2, "models.png"),
        (3, "balancer.png"),
        (4, "spoofing.png"),
        (5, "logs.png"),
        (6, "stats.png"),
        (7, "settings.png"),
        (8, "connectors.png"),
    ];

    main_window.show()?;
    let ui_weak = main_window.as_weak();
    let step = Rc::new(std::cell::Cell::new(0usize));
    let timer = Rc::new(slint::Timer::default());
    let timer_clone = Rc::clone(&timer);

    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(250),
        move || {
            let cur = step.get();
            if cur >= tabs.len() * 2 {
                timer_clone.stop();
                println!("All screenshots captured successfully in English!");
                slint::quit_event_loop().ok();
                return;
            }

            let tab_idx = cur / 2;
            let is_capture_tick = (cur % 2) == 1;

            if let Some(ui) = ui_weak.upgrade() {
                if !is_capture_tick {
                    let (tid, _) = tabs[tab_idx];
                    ui.set_active_tab(tid);
                    ui.window().request_redraw();
                } else {
                    let (_, filename) = tabs[tab_idx];
                    let target_path = out_dir.join(filename);
                    match ui.window().take_snapshot() {
                        Ok(snapshot) => {
                            let w = snapshot.width();
                            let h = snapshot.height();
                            let slice = snapshot.as_slice();
                            let mut raw = Vec::with_capacity((w * h * 4) as usize);
                            for p in slice {
                                raw.push(p.r);
                                raw.push(p.g);
                                raw.push(p.b);
                                raw.push(p.a);
                            }
                            if let Some(img) = image::RgbaImage::from_raw(w, h, raw) {
                                if let Err(e) = img.save(&target_path) {
                                    eprintln!("Failed to save screenshot {}: {}", filename, e);
                                } else {
                                    println!("Saved screenshot: {}", target_path.display());
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("Failed to take snapshot for {}: {:?}", filename, e);
                        }
                    }
                }
            }
            step.set(cur + 1);
        },
    );

    slint::run_event_loop()?;
    std::process::exit(0);
}
