use amr::config::AppConfig;
use amr::i18n::{get_translations, Language};
use amr::proxy::stats::ProxyStats;
use amr::sys_metrics::get_process_memory_string;
use parking_lot::RwLock;
use slint::{Model, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::app::ui_helpers::*;
use crate::{AccountData, LogEntryData, MainWindow, ModelItemData};

#[allow(clippy::too_many_arguments)]
pub fn setup_ui_timer(
    window_handle: slint::Weak<MainWindow>,
    stats_arc: Arc<ProxyStats>,
    config_arc: Arc<RwLock<AppConfig>>,
    balancer_arc: Arc<amr::proxy::balancer::LoadBalancer>,
    cfg_version: Arc<AtomicU64>,
    account_update_states: Arc<RwLock<HashMap<String, (bool, String)>>>,
    proxy_running: Arc<AtomicBool>,
    accounts_model: Rc<VecModel<AccountData>>,
    models_model: Rc<VecModel<ModelItemData>>,
    logs_model: Rc<VecModel<LogEntryData>>,
) -> slint::Timer {
    // Periodic UI stats and state updater timer
    let timer = slint::Timer::default();
    let s_timer = Arc::clone(&stats_arc);
    let c_timer = Arc::clone(&config_arc);
    let b_timer = Arc::clone(&balancer_arc);
    let v_timer = Arc::clone(&cfg_version);
    let states_timer = Arc::clone(&account_update_states);
    let p_running_timer = Arc::clone(&proxy_running);
    type StatsSyncKey = (i32, u64, u64, u64, u64, u64, u64, u64, u64);
    let mut last_seen_version: u64 = 0;
    let mut last_stats_key: Option<StatsSyncKey> = None;
    let w_timer = window_handle.clone();

    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            if let Some(w) = w_timer.upgrade() {
                w.set_proxy_running(p_running_timer.load(Ordering::SeqCst));
                let range_idx = w.get_stat_time_range_index();
                let (all_reqs, all_toks, _) = s_timer.get_metrics();
                let all_think = s_timer.thinking_tokens.load(Ordering::Relaxed);
                let mcp_total = s_timer.mcp_total_calls.load(Ordering::Relaxed);
                let mcp_search = s_timer.mcp_search_calls.load(Ordering::Relaxed);
                let mcp_fetch = s_timer.mcp_fetch_calls.load(Ordering::Relaxed);
                let cat_ref = s_timer.catalog_refreshes.load(Ordering::Relaxed);
                let (_, _, _, balancer_hit_rate, _) = b_timer.get_metrics();
                let stats_key = (
                    range_idx,
                    all_reqs,
                    all_toks,
                    all_think,
                    mcp_total,
                    mcp_search,
                    mcp_fetch,
                    cat_ref,
                    balancer_hit_rate.to_bits(),
                );
                if last_stats_key != Some(stats_key) {
                    last_stats_key = Some(stats_key);
                    let rs = s_timer.get_stats_for_range(range_idx, balancer_hit_rate);
                    w.set_total_requests(amr::proxy::stats::format_with_commas(all_reqs).into());
                    w.set_total_tokens(amr::proxy::stats::format_with_commas(rs.total_tokens).into());
                    w.set_avg_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.avg_latency_ms)).into());
                    w.set_app_memory(get_process_memory_string().into());

                // Detailed stats for selected time range
                let prompt_tok = rs.prompt_tokens;
                let comp_tok = rs.completion_tokens;
                let think_tok = rs.thinking_tokens;
                let reqs = rs.total_requests;
                let succ = rs.successful_requests;
                let errs = rs.error_requests;

                w.set_stat_prompt_tokens(amr::proxy::stats::format_with_commas(prompt_tok).into());
                w.set_stat_completion_tokens(amr::proxy::stats::format_with_commas(comp_tok).into());
                w.set_stat_thinking_tokens(amr::proxy::stats::format_with_commas(think_tok).into());

                let total_tok = prompt_tok + comp_tok + think_tok;
                let (p_pct, c_pct, t_pct) = if total_tok > 0 {
                    let p = ((prompt_tok as f64 / total_tok as f64) * 100.0).round() as i32;
                    let c = ((comp_tok as f64 / total_tok as f64) * 100.0).round() as i32;
                    let t = if think_tok > 0 {
                        (100 - p - c).max(1)
                    } else {
                        0
                    };
                    (
                        if prompt_tok > 0 { p.max(1) } else { 0 },
                        if comp_tok > 0 { c.max(1) } else { 0 },
                        t,
                    )
                } else {
                    (0, 0, 0)
                };
                w.set_stat_prompt_pct(p_pct);
                w.set_stat_comp_pct(c_pct);
                w.set_stat_think_pct(t_pct);

                let (succ_pct, err_pct, succ_rate) = if reqs > 0 {
                    let s = (succ as f64 / reqs as f64) * 100.0;
                    let e = (errs as f64 / reqs as f64) * 100.0;
                    (s.round() as i32, e.round() as i32, format!("{:.1}%", s))
                } else {
                    (0, 0, "0%".to_string())
                };
                w.set_stat_success_rate(succ_rate.into());
                w.set_stat_success_pct(succ_pct);
                w.set_stat_error_count(amr::proxy::stats::format_with_commas(errs).into());
                w.set_stat_error_pct(err_pct);
                w.set_stat_max_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.max_latency_ms)).into());

                w.set_stat_claude_pct(rs.claude_pct);
                w.set_stat_gemini_pct(rs.gemini_pct);

                w.set_stat_cache_hit_rate(format!("{:.1}%", rs.cache_hit_rate).into());
                w.set_stat_p50_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.p50_latency_ms)).into());
                w.set_stat_p95_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.p95_latency_ms)).into());
                w.set_stat_p99_latency(format!("{} ms", amr::proxy::stats::format_with_commas(rs.p99_latency_ms)).into());

                // MCP & Dynamic Catalog Metrics
                w.set_stat_mcp_total(s_timer.mcp_total_calls.load(Ordering::Relaxed).to_string().into());
                w.set_stat_mcp_search(s_timer.mcp_search_calls.load(Ordering::Relaxed).to_string().into());
                w.set_stat_mcp_fetch(s_timer.mcp_fetch_calls.load(Ordering::Relaxed).to_string().into());
                w.set_stat_catalog_refreshes(s_timer.catalog_refreshes.load(Ordering::Relaxed).to_string().into());
                }

                // Sync accounts & models if changed
                let current_version = v_timer.load(Ordering::Relaxed);
                let accounts_len = c_timer.read().accounts.len();
                if current_version != last_seen_version
                    || accounts_len != accounts_model.row_count()
                {
                    last_seen_version = current_version;
                    let cfg = c_timer.read();
                    let new_acc_data = build_account_data_list(&cfg);

                    if accounts_len != accounts_model.row_count() {
                        let cur_states = states_timer.read();
                        let mut final_accs = new_acc_data;
                        for row in &mut final_accs {
                            if let Some((is_updating, status_text)) =
                                cur_states.get(row.id.as_str())
                            {
                                row.is_updating = *is_updating;
                                row.update_status_text = status_text.clone().into();
                            }
                        }
                        accounts_model.set_vec(final_accs);
                    } else {
                        let cur_states = states_timer.read();
                        for (idx, item) in new_acc_data.into_iter().enumerate() {
                            let mut row = item;
                            if let Some((is_updating, status_text)) =
                                cur_states.get(row.id.as_str())
                            {
                                row.is_updating = *is_updating;
                                row.update_status_text = status_text.clone().into();
                            }
                            accounts_model.set_row_data(idx, row);
                        }
                    }

                    models_model.set_vec(get_display_models(&cfg));
                    refresh_connectors_ui(&w, &cfg);
                    let cfg_for_sync = cfg.clone();
                    sync_dashboard_quota_summary(&w, &cfg);
                    drop(cfg);
                    let w_conn_sync = w_timer.clone();
                    tokio::task::spawn_blocking(move || {
                        amr::connectors::sync_all_enabled(&cfg_for_sync);
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w_ui) = w_conn_sync.upgrade() {
                                refresh_connectors_ui(&w_ui, &cfg_for_sync);
                            }
                        });
                    });
                }

                // Real-time Adaptive Backoff Ladder & Auto-Heal status sync (only for active accounts)
                for idx in 0..accounts_model.row_count() {
                    if let Some(mut row) = accounts_model.row_data(idx) {
                        let cfg_status_opt: Option<(bool, String)> = {
                            let cfg = c_timer.read();
                            cfg.accounts
                                .iter()
                                .find(|a| a.id == row.id.as_str())
                                .map(|a| (a.is_active, a.status.clone()))
                        };
                        let Some((is_active, cfg_status)) = cfg_status_opt else {
                            continue;
                        };
                        let expected_status: slint::SharedString =
                            if !is_active || cfg_status == "ERROR" || cfg_status == "DISABLED" {
                                cfg_status.into()
                            } else {
                                let (h_stage, _f_count, rem_opt) =
                                    b_timer.get_health_status(row.id.as_str());
                                match h_stage {
                                    amr::proxy::balancer::HealthStage::Healthy => cfg_status.into(),
                                    amr::proxy::balancer::HealthStage::SoftPause => {
                                        format!("PAUSE ({}s)", rem_opt.unwrap_or(3)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Backoff => {
                                        format!("BACKOFF ({}s)", rem_opt.unwrap_or(15)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Cooldown => {
                                        format!("COOLDOWN ({}s)", rem_opt.unwrap_or(60)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Quarantine => {
                                        format!("QUARANTINE ({}s)", rem_opt.unwrap_or(300)).into()
                                    }
                                    amr::proxy::balancer::HealthStage::Probing => {
                                        "PROBING (1 TRY)".into()
                                    }
                                }
                            };
                        if row.status != expected_status {
                            row.status = expected_status;
                            accounts_model.set_row_data(idx, row);
                        }
                    }
                }

                // Real-time quarantine countdown in account info modal
                if w.get_show_account_info() {
                    let acc_id = w.get_info_account_id();
                    let health = b_timer.get_detailed_health(acc_id.as_str());
                    if let Some(rem) = health.remaining_secs {
                        w.set_info_account_health_remaining(format!("{}s", rem).into());
                        w.set_info_account_is_cooling(true);
                    } else if w.get_info_account_is_cooling() {
                        let cfg = c_timer.read();
                        let lang = Language::from_str_code(&cfg.language);
                        let t = get_translations(lang);
                        w.set_info_account_is_cooling(false);
                        w.set_info_account_health_remaining(t.lbl_modal_quarantine_active.into());
                        if health.stage == amr::proxy::balancer::HealthStage::Healthy {
                            w.set_info_account_health_stage(t.lbl_stage_healthy.into());
                            w.set_info_account_health_level(0);
                        }
                    }
                }

                let logs = s_timer.get_recent_logs();
                let newest_id = logs.first().map(|l| l.id.as_str()).unwrap_or("");
                let current_first_id = if logs_model.row_count() > 0 {
                    logs_model.row_data(0).map(|r| r.id.to_string()).unwrap_or_default()
                } else {
                    String::new()
                };
                if logs.len() != logs_model.row_count() || newest_id != current_first_id {
                    logs_model.set_vec(
                        logs.into_iter()
                            .map(|l| LogEntryData {
                                id: l.id.into(),
                                time: l.time.into(),
                                method: l.method.into(),
                                path: l.path.into(),
                                model: l.model.into(),
                                status: l.status as i32,
                                tokens: l.tokens as i32,
                                latency_ms: l.latency_ms as i32,
                            })
                            .collect::<Vec<_>>(),
                    );
                }
            }
        },
    );

    timer
}
