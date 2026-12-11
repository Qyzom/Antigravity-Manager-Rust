use crate::{AccountData, ConnectorItemData, MainWindow, ModelItemData};
use amr::config::AppConfig;
use amr::i18n::{get_translations, Language};
use amr::proxy::antigravity;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::sync::atomic::Ordering;

pub(crate) fn refresh_connectors_ui(ui: &MainWindow, config: &AppConfig) {
    let t = get_translations(Language::from_str_code(&config.language));
    let mut items = Vec::new();
    for desc in amr::connectors::CONNECTORS {
        let enabled = config.enabled_connectors.iter().any(|x| x == desc.id);
        let path_str = amr::connectors::connector_config_path(desc.id)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "-".to_string());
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
        let (status_text, status_kind) = if !enabled {
            (t.conn_status_not_synced.clone(), "not_synced")
        } else {
            let status = match amr::connectors::check_connector_status(desc.id, config) {
                amr::connectors::ConnectorSyncStatus::Outdated => {
                    match amr::connectors::sync_connector(desc.id, config, true) {
                        Ok(()) => amr::connectors::ConnectorSyncStatus::Synced,
                        Err(e) => amr::connectors::ConnectorSyncStatus::Error(e),
                    }
                }
                other => other,
            };
            match status {
                amr::connectors::ConnectorSyncStatus::Synced => (t.conn_status_synced.clone(), "synced"),
                amr::connectors::ConnectorSyncStatus::Outdated => {
                    (t.conn_status_outdated.clone(), "outdated")
                }
                amr::connectors::ConnectorSyncStatus::NotSynced => {
                    (t.conn_status_not_synced.clone(), "not_synced")
                }
                amr::connectors::ConnectorSyncStatus::Error(e) => {
                    (format!("{}: {}", t.conn_status_error, e), "error")
                }
            }
        };
        items.push(ConnectorItemData {
            id: desc.id.into(),
            name: desc.name.into(),
            category: desc.category.into(),
            description: description.into(),
            config_path: path_str.into(),
            enabled,
            status_text: status_text.into(),
            status_kind: status_kind.into(),
        });
    }
    ui.set_connectors_list(ModelRc::new(VecModel::from(items)));
}

pub(crate) fn open_in_system(target: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut wide: Vec<u16> = std::ffi::OsStr::new(target).encode_wide().collect();
        wide.push(0);
        let mut operation: Vec<u16> = std::ffi::OsStr::new("open").encode_wide().collect();
        operation.push(0);
        let res = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        };
        if res as usize <= 32 {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", target])
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .spawn();
        }
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(target).spawn();
}

pub(crate) fn is_newer_version(remote: &str, current: &str) -> bool {
    let parse_ver = |s: &str| -> (u32, u32, u32) {
        let clean = s.trim().trim_start_matches('v');
        let parts: Vec<u32> = clean.split('.').filter_map(|p| p.parse::<u32>().ok()).collect();
        (
            parts.first().copied().unwrap_or(0),
            parts.get(1).copied().unwrap_or(0),
            parts.get(2).copied().unwrap_or(0),
        )
    };
    parse_ver(remote) > parse_ver(current)
}

#[cfg(windows)]
fn focus_winit_hwnd_windows(w: &MainWindow) {
    use i_slint_backend_winit::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use i_slint_backend_winit::WinitWindowAccessor;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
        SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    w.window().with_winit_window(|win| {
        if let Ok(handle) = win.window_handle() {
            if let RawWindowHandle::Win32(h) = handle.as_raw() {
                let hwnd = h.hwnd.get() as windows_sys::Win32::Foundation::HWND;
                unsafe {
                    if IsIconic(hwnd) != 0 {
                        ShowWindow(hwnd, SW_RESTORE);
                    } else {
                        ShowWindow(hwnd, SW_SHOW);
                    }
                    let fg = GetForegroundWindow();
                    let cur_tid = GetCurrentThreadId();
                    let fg_tid = if !fg.is_null() {
                        GetWindowThreadProcessId(fg, std::ptr::null_mut())
                    } else {
                        0
                    };
                    if fg_tid != 0 && fg_tid != cur_tid {
                        AttachThreadInput(cur_tid, fg_tid, 1);
                        SetForegroundWindow(hwnd);
                        BringWindowToTop(hwnd);
                        AttachThreadInput(cur_tid, fg_tid, 0);
                    } else {
                        SetForegroundWindow(hwnd);
                        BringWindowToTop(hwnd);
                    }
                }
            }
        }
        win.focus_window();
    });
}

pub fn show_and_focus_window(w: &MainWindow) {
    w.window().set_minimized(false);
    let _ = w.show();
    w.window().request_redraw();

    #[cfg(not(windows))]
    {
        use i_slint_backend_winit::WinitWindowAccessor;
        w.window().with_winit_window(|win| {
            win.set_minimized(false);
            win.set_visible(true);
            win.focus_window();
        });
    }

    #[cfg(windows)]
    {
        use i_slint_backend_winit::WinitWindowAccessor;
        use std::time::Duration;
        if w.window().has_winit_window() {
            focus_winit_hwnd_windows(w);
        } else {
            // When launched with --start-minimized, winit creates the HWND asynchronously on about_to_wait.
            let weak = w.as_weak();
            slint::Timer::single_shot(Duration::from_millis(40), move || {
                if let Some(win_up) = weak.upgrade() {
                    focus_winit_hwnd_windows(&win_up);
                }
            });
        }
    }
}

pub fn hide_window_to_tray(w: &MainWindow) {
    w.window().dispatch_event(slint::platform::WindowEvent::PointerExited);
    let _ = w.hide();
    #[cfg(not(windows))]
    {
        use i_slint_backend_winit::WinitWindowAccessor;
        w.window().with_winit_window(|win| {
            #[cfg(not(target_os = "macos"))]
            win.set_minimized(true);
            win.set_visible(false);
        });
    }
    #[cfg(target_os = "linux")]
    unsafe {
        libc::malloc_trim(0);
    }
}

pub(crate) fn format_elapsed_time(added_at: u64, lang: Language) -> String {
    if added_at == 0 {
        return match lang {
            Language::Ru => "только что".to_string(),
            Language::Zh => "刚刚".to_string(),
            Language::Uk => "щойно".to_string(),
            Language::De => "gerade eben".to_string(),
            Language::Fr => "à l'instant".to_string(),
            Language::Es => "ahora mismo".to_string(),
            Language::Pt => "agora mesmo".to_string(),
            Language::Ja => "たった今".to_string(),
            Language::Ko => "방금".to_string(),
            Language::It => "proprio ora".to_string(),
            Language::Pl => "przed chwilą".to_string(),
            Language::Tr => "az önce".to_string(),
            Language::Vi => "vừa xong".to_string(),
            Language::En => "just now".to_string(),
        };
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(added_at);
    let diff = now.saturating_sub(added_at);
    if diff < 60 {
        match lang {
            Language::Ru => "только что".to_string(),
            Language::Zh => "刚刚".to_string(),
            Language::Uk => "щойно".to_string(),
            Language::De => "gerade eben".to_string(),
            Language::Fr => "à l'instant".to_string(),
            Language::Es => "ahora mismo".to_string(),
            Language::Pt => "agora mesmo".to_string(),
            Language::Ja => "たった今".to_string(),
            Language::Ko => "방금".to_string(),
            Language::It => "proprio ora".to_string(),
            Language::Pl => "przed chwilą".to_string(),
            Language::Tr => "az önce".to_string(),
            Language::Vi => "vừa xong".to_string(),
            Language::En => "just now".to_string(),
        }
    } else if diff < 3600 {
        let mins = diff / 60;
        match lang {
            Language::Ru => format!("{} мин. назад", mins),
            Language::Zh => format!("{} 分钟前", mins),
            Language::Uk => format!("{} хв. тому", mins),
            Language::De => format!("vor {} Min.", mins),
            Language::Fr => format!("il y a {}m", mins),
            Language::Es => format!("hace {}m", mins),
            Language::Pt => format!("há {}m", mins),
            Language::Ja => format!("{}分前", mins),
            Language::Ko => format!("{}분 전", mins),
            Language::It => format!("{}m fa", mins),
            Language::Pl => format!("{}m temu", mins),
            Language::Tr => format!("{}dk önce", mins),
            Language::Vi => format!("{} phút trước", mins),
            Language::En => format!("{}m ago", mins),
        }
    } else if diff < 86400 {
        let hours = diff / 3600;
        match lang {
            Language::Ru => format!("{} ч. назад", hours),
            Language::Zh => format!("{} 小时前", hours),
            Language::Uk => format!("{} год. тому", hours),
            Language::De => format!("vor {} Std.", hours),
            Language::Fr => format!("il y a {}h", hours),
            Language::Es => format!("hace {}h", hours),
            Language::Pt => format!("há {}h", hours),
            Language::Ja => format!("{}時間前", hours),
            Language::Ko => format!("{}시간 전", hours),
            Language::It => format!("{}h fa", hours),
            Language::Pl => format!("{}g temu", hours),
            Language::Tr => format!("{}sa önce", hours),
            Language::Vi => format!("{} giờ trước", hours),
            Language::En => format!("{}h ago", hours),
        }
    } else {
        let days = diff / 86400;
        match lang {
            Language::Ru => format!("{} дн. назад", days),
            Language::Zh => format!("{} 天前", days),
            Language::Uk => format!("{} дн. тому", days),
            Language::De => format!("vor {} T.", days),
            Language::Fr => format!("il y a {}j", days),
            Language::Es => format!("hace {}d", days),
            Language::Pt => format!("há {}d", days),
            Language::Ja => format!("{}日前", days),
            Language::Ko => format!("{}일 전", days),
            Language::It => format!("{}g fa", days),
            Language::Pl => format!("{}d temu", days),
            Language::Tr => format!("{}g önce", days),
            Language::Vi => format!("{} ngày trước", days),
            Language::En => format!("{}d ago", days),
        }
    }
}

pub(crate) fn configured_ua_for_config(cfg: &AppConfig) -> String {
    antigravity::get_official_hub_user_agent_with_meta(
        Some(cfg.resolved_platform()),
        Some(&cfg.spoof_ide_version),
        Some(&cfg.spoof_arch),
    )
}

/// Shared account quota & model catalog sync helper with proxy isolation, configured UA, and OAuth refresh.
pub(crate) async fn sync_account_quota_and_models(
    app_state: &amr::proxy::server::AppState,
    acc_id: &str,
    ensure_project_id: bool,
    mark_error_on_any_failure: bool,
) -> bool {
    let acc_snapshot = {
        let cfg = app_state.config.read();
        cfg.accounts.iter().find(|a| a.id == acc_id).cloned()
    };
    let Some(acc_snapshot) = acc_snapshot else {
        return false;
    };

    let mut token = acc_snapshot.api_key.clone();
    let refresh_tok = acc_snapshot.refresh_token.clone();
    let mut pid = acc_snapshot.project_id.clone();
    let client = app_state.get_client_for_account(&acc_snapshot);
    let ua = {
        let cfg = app_state.config.read();
        configured_ua_for_config(&cfg)
    };

    if ensure_project_id {
        let (pid_opt, tier) =
            antigravity::fetch_project_and_tier_with_ua(&client, &token, Some(&ua)).await;
        if pid_opt.is_some()
            && (pid.is_none() || pid.as_deref() == Some("aicode-consumers"))
        {
            pid = pid_opt.clone();
        }
        let mut cfg = app_state.config.write();
        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
            if let Some(new_pid) = pid_opt {
                if acc.project_id.is_none()
                    || acc.project_id.as_deref() == Some("aicode-consumers")
                {
                    acc.project_id = Some(new_pid);
                }
            }
            acc.tier = tier;
        }
        let _ = cfg.save();
    }

    let mut quota_res = antigravity::fetch_account_models_and_quota_with_ua(
        &client,
        &token,
        pid.as_deref(),
        Some(&ua),
    )
    .await;

    if quota_res.is_err() {
        if let Some(ref rtok) = refresh_tok {
            if let Ok(ref_res) =
                antigravity::refresh_token_with_ua(&client, rtok, Some(&ua)).await
            {
                token = ref_res.access_token.clone();
                {
                    let mut cfg = app_state.config.write();
                    if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                        acc.api_key = token.clone();
                        if ref_res.refresh_token.is_some() {
                            acc.refresh_token = ref_res.refresh_token;
                        }
                    }
                    let _ = cfg.save();
                }
                if ensure_project_id {
                    let (pid_opt, tier) =
                        antigravity::fetch_project_and_tier_with_ua(&client, &token, Some(&ua))
                            .await;
                    if pid_opt.is_some()
                        && (pid.is_none() || pid.as_deref() == Some("aicode-consumers"))
                    {
                        pid = pid_opt.clone();
                    }
                    let mut cfg = app_state.config.write();
                    if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                        if let Some(new_pid) = pid_opt {
                            if acc.project_id.is_none()
                                || acc.project_id.as_deref() == Some("aicode-consumers")
                            {
                                acc.project_id = Some(new_pid);
                            }
                        }
                        acc.tier = tier;
                    }
                    let _ = cfg.save();
                }
                quota_res = antigravity::fetch_account_models_and_quota_with_ua(
                    &client,
                    &token,
                    pid.as_deref(),
                    Some(&ua),
                )
                .await;
            }
        }
    }

    match quota_res {
        Ok((acc_models, _models, used, limit, reset, detailed_quota)) => {
            {
                let mut cfg = app_state.config.write();
                if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                    acc.available_models = acc_models;
                    acc.quota_used = used;
                    acc.quota_limit = limit;
                    acc.quota_reset = reset;
                    acc.claude_percent = detailed_quota.claude_percent;
                    acc.claude_reset = detailed_quota.claude_reset;
                    acc.claude_weekly_percent = detailed_quota.claude_weekly_percent;
                    acc.claude_weekly_reset = detailed_quota.claude_weekly_reset;
                    acc.gemini_percent = detailed_quota.gemini_percent;
                    acc.gemini_reset = detailed_quota.gemini_reset;
                    acc.gemini_weekly_percent = detailed_quota.gemini_weekly_percent;
                    acc.gemini_weekly_reset = detailed_quota.gemini_weekly_reset;
                    if acc.status != "ERROR" {
                        acc.error_message = None;
                        acc.status = if acc.is_active {
                            "ACTIVE".to_string()
                        } else {
                            "DISABLED".to_string()
                        };
                    }
                    acc.tier = antigravity::refine_tier_from_models(
                        &acc.tier,
                        &acc.available_models,
                        detailed_quota.claude_percent,
                    );
                }
                cfg.rebuild_models_from_accounts();
                let _ = cfg.save();
            }
            app_state.cfg_version.fetch_add(1, Ordering::SeqCst);
            true
        }
        Err(e) => {
            let err_str = e.to_string();
            let is_auth = err_str.contains("401")
                || err_str.contains("403")
                || err_str.contains("invalid_grant");
            if is_auth || mark_error_on_any_failure {
                {
                    let mut cfg = app_state.config.write();
                    if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                        acc.status = "ERROR".to_string();
                        if acc.refresh_token.is_none() {
                            acc.error_message = Some("Google OAuth access token (ya29...) has expired. Please Login via Browser to obtain a persistent session.".to_string());
                        } else if is_auth {
                            acc.error_message = Some(format!("Authentication failed: {}", err_str));
                        }
                    }
                    let _ = cfg.save();
                }
                app_state.cfg_version.fetch_add(1, Ordering::SeqCst);
            }
            false
        }
    }
}

pub(crate) fn detect_model_modality(id: &str) -> &'static str {
    let lower = id.to_lowercase();
    if lower.contains("whisper") || lower.contains("transcrib") || lower == "stt-1" {
        "stt"
    } else if lower.contains("web-search") || lower.contains("google-search") {
        "search"
    } else {
        "chat"
    }
}

pub(crate) fn get_display_models(cfg: &AppConfig) -> Vec<ModelItemData> {
    let mut result = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    for m in &cfg.models {
        if !seen_ids.insert(m.id.clone()) {
            continue;
        }
        if cfg.hide_unavailable_models && amr::connectors::is_model_unavailable(m) {
            continue;
        }
        let modality = detect_model_modality(&m.id);

        result.push(ModelItemData {
            id: m.id.clone().into(),
            display_name: m.display_name.clone().into(),
            provider: m.provider.clone().into(),
            tier: m.tier.clone().into(),
            is_enabled: m.is_enabled,
            supports_thinking: m.supports_thinking,
            modality: modality.into(),
            availability_status: m.availability_status.clone().into(),
            quota_percent: m.quota_percent,
            notice: m.notice.clone().into(),
            available_accounts_count: m.available_accounts_count as i32,
        });
    }
    result
}

pub(crate) fn build_account_data_list(cfg: &AppConfig) -> Vec<AccountData> {
    let is_ru = cfg.language.eq_ignore_ascii_case("ru");
    let is_zh = cfg.language.eq_ignore_ascii_case("zh");
    let lang = Language::from_str_code(&cfg.language);

    cfg.accounts
        .iter()
        .map(|acc| AccountData {
            id: acc.id.clone().into(),
            name: acc.name.clone().into(),
            provider: acc.provider.clone().into(),
            base_url: acc.base_url.clone().into(),
            api_key_masked: if acc.api_key.is_empty() {
                "No key".into()
            } else {
                "••••••••".into()
            },
            fingerprint: acc.fingerprint.clone().into(),
            tier: acc.tier.clone().into(),
            quota_used: acc.quota_used as i32,
            quota_limit: acc.quota_limit as i32,
            quota_percent: acc.claude_percent,
            quota_reset: AppConfig::localize_reset_str(&acc.claude_reset, is_ru, is_zh).into(),
            claude_percent: acc.claude_percent,
            claude_pct_text: cfg.format_percent_num(acc.claude_percent as f64).into(),
            claude_reset: AppConfig::localize_reset_str(&acc.claude_reset, is_ru, is_zh).into(),
            claude_weekly_percent: acc.claude_weekly_percent,
            claude_weekly_pct_text: cfg
                .format_percent_num(acc.claude_weekly_percent as f64)
                .into(),
            claude_weekly_reset: AppConfig::localize_reset_str(
                &acc.claude_weekly_reset,
                is_ru,
                is_zh,
            )
            .into(),
            gemini_percent: acc.gemini_percent,
            gemini_pct_text: cfg.format_percent_num(acc.gemini_percent as f64).into(),
            gemini_reset: AppConfig::localize_reset_str(&acc.gemini_reset, is_ru, is_zh).into(),
            gemini_weekly_percent: acc.gemini_weekly_percent,
            gemini_weekly_pct_text: cfg
                .format_percent_num(acc.gemini_weekly_percent as f64)
                .into(),
            gemini_weekly_reset: AppConfig::localize_reset_str(
                &acc.gemini_weekly_reset,
                is_ru,
                is_zh,
            )
            .into(),
            status: acc.status.clone().into(),
            is_active: acc.is_active,
            error_message: acc.error_message.clone().unwrap_or_default().into(),
            is_updating: false,
            update_status_text: "".into(),
            added_at_text: format_elapsed_time(acc.added_at.unwrap_or(0), lang).into(),
            proxy_url: acc.proxy_url.clone().unwrap_or_default().into(),
        })
        .collect()
}

pub(crate) fn sync_dashboard_quota_summary(w: &MainWindow, cfg: &AppConfig) {
    let (nearest_cl_time, nearest_cl_acc) = cfg.nearest_reset_details(true, false);
    let (nearest_gm_time, nearest_gm_acc) = cfg.nearest_reset_details(false, false);
    let (pool_act, pool_exh, pool_dis) = cfg.pool_status_counts();
    w.set_global_claude_percent(cfg.aggregate_claude_percent());
    w.set_global_claude_label(cfg.format_claude_quota().into());
    w.set_global_claude_reset(nearest_cl_time.into());
    w.set_dash_nearest_claude_account(nearest_cl_acc.into());
    w.set_global_claude_weekly_percent(cfg.aggregate_claude_weekly_percent());
    w.set_global_claude_weekly_label(cfg.format_claude_weekly_quota().into());
    w.set_global_claude_weekly_reset(cfg.nearest_claude_weekly_reset().into());
    w.set_global_gemini_percent(cfg.aggregate_gemini_percent());
    w.set_global_gemini_label(cfg.format_gemini_quota().into());
    w.set_global_gemini_reset(nearest_gm_time.into());
    w.set_dash_nearest_gemini_account(nearest_gm_acc.into());
    w.set_global_gemini_weekly_percent(cfg.aggregate_gemini_weekly_percent());
    w.set_global_gemini_weekly_label(cfg.format_gemini_weekly_quota().into());
    w.set_global_gemini_weekly_reset(cfg.nearest_gemini_weekly_reset().into());
    w.set_dash_pool_summary(
        format!("{} active | {} disabled", pool_act + pool_exh, pool_dis).into(),
    );
    w.set_healthy_accounts_count(cfg.accounts.iter().filter(|a| a.is_active).count() as i32);
}

