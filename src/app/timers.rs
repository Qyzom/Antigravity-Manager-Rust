use amr::config::AppConfig;
use amr::i18n::{get_translations, Language};
use amr::proxy::stats::ProxyStats;
use amr::sys_metrics::get_process_memory_string;
use parking_lot::RwLock;
use slint::{Model, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::app::ui_helpers::*;
use crate::{AccountData, LogEntryData, MainWindow, ModelItemData};

thread_local! {
    static UI_ANIM_TIMER: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

const ANIM_STEPS: u8 = 7;

#[derive(Clone, Copy, Debug)]
struct SteppedTween {
    start: f64,
    current: f64,
    target: f64,
    step: u8,
    initialized: bool,
}

impl Default for SteppedTween {
    fn default() -> Self {
        Self {
            start: 0.0,
            current: 0.0,
            target: 0.0,
            step: ANIM_STEPS,
            initialized: false,
        }
    }
}

impl SteppedTween {
    fn set_target(&mut self, next_target: f64, animate: bool) {
        if !self.initialized {
            self.start = next_target;
            self.current = next_target;
            self.target = next_target;
            self.step = ANIM_STEPS;
            self.initialized = true;
            return;
        }
        if !animate {
            self.start = next_target;
            self.current = next_target;
            self.target = next_target;
            self.step = ANIM_STEPS;
            return;
        }
        if (self.target - next_target).abs() > 1e-6 {
            self.start = self.current;
            self.target = next_target;
            self.step = 0;
        }
    }

    fn is_active(&self) -> bool {
        self.initialized && self.step < ANIM_STEPS
    }

    fn advance(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.step += 1;
        if self.step >= ANIM_STEPS {
            self.current = self.target;
        } else {
            let t = self.step as f64 / ANIM_STEPS as f64;
            let eased = 1.0 - (1.0 - t) * (1.0 - t);
            self.current = self.start + (self.target - self.start) * eased;
        }
        true
    }

    fn u64_val(&self) -> u64 {
        self.current.round().max(0.0) as u64
    }

    fn i32_val(&self) -> i32 {
        self.current.round() as i32
    }

    fn f64_val(&self) -> f64 {
        self.current.max(0.0)
    }
}

#[derive(Default)]
struct UiAnimationState {
    enabled: bool,
    // Dashboard & Stats tweens
    all_reqs: SteppedTween,
    total_tokens: SteppedTween,
    avg_latency_ms: SteppedTween,
    prompt_tokens: SteppedTween,
    completion_tokens: SteppedTween,
    thinking_tokens: SteppedTween,
    prompt_pct: SteppedTween,
    comp_pct: SteppedTween,
    think_pct: SteppedTween,
    success_rate: SteppedTween,
    success_pct: SteppedTween,
    success_count: SteppedTween,
    error_count: SteppedTween,
    error_pct: SteppedTween,
    max_latency_ms: SteppedTween,
    claude_pct: SteppedTween,
    gemini_pct: SteppedTween,
    cache_hit_rate: SteppedTween,
    p50_latency_ms: SteppedTween,
    p95_latency_ms: SteppedTween,
    p99_latency_ms: SteppedTween,
    mcp_total: SteppedTween,
    mcp_search: SteppedTween,
    mcp_fetch: SteppedTween,
    catalog_refreshes: SteppedTween,
    // Dashboard quota tweens
    dash_claude_5h: SteppedTween,
    dash_claude_wk: SteppedTween,
    dash_gemini_5h: SteppedTween,
    dash_gemini_wk: SteppedTween,
    dash_healthy_count: SteppedTween,
    dash_pool_active: SteppedTween,
    dash_pool_disabled: SteppedTween,
    // Per-account tweens: (cl_5h, cl_wk, gm_5h, gm_wk, cooldown_secs)
    account_quotas: HashMap<String, [SteppedTween; 4]>,
    account_cooldowns: HashMap<String, (String, SteppedTween)>,
    // Account info modal tweens
    info_cl_5h: SteppedTween,
    info_cl_wk: SteppedTween,
    info_gm_5h: SteppedTween,
    info_gm_wk: SteppedTween,
    info_cooldown: SteppedTween,
    // Per-model tweens: (quota_percent, available_accounts_count)
    model_tweens: HashMap<String, [SteppedTween; 2]>,
    // Formatting context
    is_ru: bool,
    is_zh: bool,
    show_hundredths: bool,
}

impl UiAnimationState {
    fn has_active_tweens(&self) -> bool {
        self.all_reqs.is_active()
            || self.total_tokens.is_active()
            || self.avg_latency_ms.is_active()
            || self.prompt_tokens.is_active()
            || self.completion_tokens.is_active()
            || self.thinking_tokens.is_active()
            || self.prompt_pct.is_active()
            || self.comp_pct.is_active()
            || self.think_pct.is_active()
            || self.success_rate.is_active()
            || self.success_pct.is_active()
            || self.success_count.is_active()
            || self.error_count.is_active()
            || self.error_pct.is_active()
            || self.max_latency_ms.is_active()
            || self.claude_pct.is_active()
            || self.gemini_pct.is_active()
            || self.cache_hit_rate.is_active()
            || self.p50_latency_ms.is_active()
            || self.p95_latency_ms.is_active()
            || self.p99_latency_ms.is_active()
            || self.mcp_total.is_active()
            || self.mcp_search.is_active()
            || self.mcp_fetch.is_active()
            || self.catalog_refreshes.is_active()
            || self.dash_claude_5h.is_active()
            || self.dash_claude_wk.is_active()
            || self.dash_gemini_5h.is_active()
            || self.dash_gemini_wk.is_active()
            || self.dash_healthy_count.is_active()
            || self.dash_pool_active.is_active()
            || self.dash_pool_disabled.is_active()
            || self.info_cl_5h.is_active()
            || self.info_cl_wk.is_active()
            || self.info_gm_5h.is_active()
            || self.info_gm_wk.is_active()
            || self.info_cooldown.is_active()
            || self
                .account_quotas
                .values()
                .any(|arr| arr.iter().any(|t| t.is_active()))
            || self
                .account_cooldowns
                .values()
                .any(|(_, t)| t.is_active())
            || self
                .model_tweens
                .values()
                .any(|arr| arr[0].is_active() || arr[1].is_active())
    }

    fn format_pct_label(&self, val: f64) -> String {
        let clamped = val.clamp(0.0, 100.0);
        if self.show_hundredths {
            format!("{:.2}%", clamped)
        } else {
            format!("{}%", clamped.round() as i32)
        }
    }

    fn format_dash_quota_label(&self, val: f64) -> String {
        let pct_str = self.format_pct_label(val);
        if self.is_ru {
            format!("{} доступно", pct_str)
        } else if self.is_zh {
            format!("{} 可用", pct_str)
        } else {
            format!("{} Available", pct_str)
        }
    }

    fn apply_stats_to_window(&self, w: &MainWindow) {
        w.set_total_requests(amr::proxy::stats::format_with_commas(self.all_reqs.u64_val()).into());
        w.set_total_tokens(amr::proxy::stats::format_with_commas(self.total_tokens.u64_val()).into());
        w.set_avg_latency(
            format!(
                "{} ms",
                amr::proxy::stats::format_with_commas(self.avg_latency_ms.u64_val())
            )
            .into(),
        );
        w.set_stat_prompt_tokens(
            amr::proxy::stats::format_with_commas(self.prompt_tokens.u64_val()).into(),
        );
        w.set_stat_completion_tokens(
            amr::proxy::stats::format_with_commas(self.completion_tokens.u64_val()).into(),
        );
        w.set_stat_thinking_tokens(
            amr::proxy::stats::format_with_commas(self.thinking_tokens.u64_val()).into(),
        );
        w.set_stat_prompt_pct(self.prompt_pct.i32_val());
        w.set_stat_comp_pct(self.comp_pct.i32_val());
        w.set_stat_think_pct(self.think_pct.i32_val());

        let sr = self.success_rate.f64_val();
        let sr_str = if self.all_reqs.target > 0.0 || sr > 0.0 {
            format!("{:.1}%", sr)
        } else {
            "0%".to_string()
        };
        w.set_stat_success_rate(sr_str.into());
        w.set_stat_success_pct(self.success_pct.i32_val());
        w.set_stat_success_count(
            amr::proxy::stats::format_with_commas(self.success_count.u64_val()).into(),
        );
        w.set_stat_error_count(
            amr::proxy::stats::format_with_commas(self.error_count.u64_val()).into(),
        );
        w.set_stat_error_pct(self.error_pct.i32_val());
        w.set_stat_max_latency(
            format!(
                "{} ms",
                amr::proxy::stats::format_with_commas(self.max_latency_ms.u64_val())
            )
            .into(),
        );
        w.set_stat_claude_pct(self.claude_pct.i32_val());
        w.set_stat_gemini_pct(self.gemini_pct.i32_val());
        w.set_stat_cache_hit_rate(format!("{:.1}%", self.cache_hit_rate.f64_val()).into());
        w.set_stat_p50_latency(
            format!(
                "{} ms",
                amr::proxy::stats::format_with_commas(self.p50_latency_ms.u64_val())
            )
            .into(),
        );
        w.set_stat_p95_latency(
            format!(
                "{} ms",
                amr::proxy::stats::format_with_commas(self.p95_latency_ms.u64_val())
            )
            .into(),
        );
        w.set_stat_p99_latency(
            format!(
                "{} ms",
                amr::proxy::stats::format_with_commas(self.p99_latency_ms.u64_val())
            )
            .into(),
        );
        w.set_stat_mcp_total(self.mcp_total.u64_val().to_string().into());
        w.set_stat_mcp_search(self.mcp_search.u64_val().to_string().into());
        w.set_stat_mcp_fetch(self.mcp_fetch.u64_val().to_string().into());
        w.set_stat_catalog_refreshes(self.catalog_refreshes.u64_val().to_string().into());
    }

    fn apply_dash_quotas_to_window(&self, w: &MainWindow) {
        let cl5 = self.dash_claude_5h.f64_val();
        let clw = self.dash_claude_wk.f64_val();
        let gm5 = self.dash_gemini_5h.f64_val();
        let gmw = self.dash_gemini_wk.f64_val();
        w.set_global_claude_percent(cl5.round() as i32);
        w.set_global_claude_label(self.format_dash_quota_label(cl5).into());
        w.set_global_claude_weekly_percent(clw.round() as i32);
        w.set_global_claude_weekly_label(self.format_dash_quota_label(clw).into());
        w.set_global_gemini_percent(gm5.round() as i32);
        w.set_global_gemini_label(self.format_dash_quota_label(gm5).into());
        w.set_global_gemini_weekly_percent(gmw.round() as i32);
        w.set_global_gemini_weekly_label(self.format_dash_quota_label(gmw).into());
        w.set_healthy_accounts_count(self.dash_healthy_count.i32_val());
        w.set_dash_pool_summary(
            format!(
                "{} active | {} disabled",
                self.dash_pool_active.u64_val(),
                self.dash_pool_disabled.u64_val()
            )
            .into(),
        );
    }

    fn advance_all(&mut self) -> (bool, bool, bool, bool, bool) {
        let mut stats_dirty = false;
        for tw in [
            &mut self.all_reqs,
            &mut self.total_tokens,
            &mut self.avg_latency_ms,
            &mut self.prompt_tokens,
            &mut self.completion_tokens,
            &mut self.thinking_tokens,
            &mut self.prompt_pct,
            &mut self.comp_pct,
            &mut self.think_pct,
            &mut self.success_rate,
            &mut self.success_pct,
            &mut self.success_count,
            &mut self.error_count,
            &mut self.error_pct,
            &mut self.max_latency_ms,
            &mut self.claude_pct,
            &mut self.gemini_pct,
            &mut self.cache_hit_rate,
            &mut self.p50_latency_ms,
            &mut self.p95_latency_ms,
            &mut self.p99_latency_ms,
            &mut self.mcp_total,
            &mut self.mcp_search,
            &mut self.mcp_fetch,
            &mut self.catalog_refreshes,
        ] {
            if tw.advance() {
                stats_dirty = true;
            }
        }

        let mut dash_dirty = false;
        for tw in [
            &mut self.dash_claude_5h,
            &mut self.dash_claude_wk,
            &mut self.dash_gemini_5h,
            &mut self.dash_gemini_wk,
            &mut self.dash_healthy_count,
            &mut self.dash_pool_active,
            &mut self.dash_pool_disabled,
        ] {
            if tw.advance() {
                dash_dirty = true;
            }
        }

        let mut acc_dirty = false;
        for arr in self.account_quotas.values_mut() {
            for tw in arr.iter_mut() {
                if tw.advance() {
                    acc_dirty = true;
                }
            }
        }
        for (_, tw) in self.account_cooldowns.values_mut() {
            if tw.advance() {
                acc_dirty = true;
            }
        }

        let mut info_dirty = false;
        for tw in [
            &mut self.info_cl_5h,
            &mut self.info_cl_wk,
            &mut self.info_gm_5h,
            &mut self.info_gm_wk,
            &mut self.info_cooldown,
        ] {
            if tw.advance() {
                info_dirty = true;
            }
        }

        let mut mod_dirty = false;
        for arr in self.model_tweens.values_mut() {
            if arr[0].advance() {
                mod_dirty = true;
            }
            if arr[1].advance() {
                mod_dirty = true;
            }
        }

        (stats_dirty, dash_dirty, acc_dirty, info_dirty, mod_dirty)
    }
}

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
    let anim_state = Rc::new(RefCell::new(UiAnimationState::default()));

    // Fast 55ms stepped-animation & add-button loading timer (no-op when idle)
    let anim_state_fast = Rc::clone(&anim_state);
    let w_fast = window_handle.clone();
    let acc_model_fast = accounts_model.clone();
    let mod_model_fast = models_model.clone();
    let mut loading_subtick: u8 = 0;

    let anim_timer = slint::Timer::default();
    anim_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(55),
        move || {
            let Some(w) = w_fast.upgrade() else {
                return;
            };

            if w.get_acc_adding_in_progress() {
                loading_subtick = (loading_subtick + 1) % 4;
                if loading_subtick == 0 {
                    let next_dot = (w.get_acc_add_anim_tick() + 1) % 3;
                    w.set_acc_add_anim_tick(next_dot);
                }
            } else {
                loading_subtick = 0;
            }

            let mut st = anim_state_fast.borrow_mut();
            if !st.has_active_tweens() {
                return;
            }
            let (stats_dirty, dash_dirty, acc_dirty, info_dirty, mod_dirty) = st.advance_all();

            if stats_dirty {
                st.apply_stats_to_window(&w);
            }
            if dash_dirty {
                st.apply_dash_quotas_to_window(&w);
            }
            if acc_dirty {
                for idx in 0..acc_model_fast.row_count() {
                    if let Some(mut row) = acc_model_fast.row_data(idx) {
                        let mut changed = false;
                        if let Some(arr) = st.account_quotas.get(row.id.as_str()) {
                            let c5 = arr[0].i32_val();
                            let cw = arr[1].i32_val();
                            let g5 = arr[2].i32_val();
                            let gw = arr[3].i32_val();
                            if row.claude_percent != c5
                                || row.claude_weekly_percent != cw
                                || row.gemini_percent != g5
                                || row.gemini_weekly_percent != gw
                            {
                                row.claude_percent = c5;
                                row.quota_percent = c5;
                                row.claude_pct_text = st.format_pct_label(arr[0].f64_val()).into();
                                row.claude_weekly_percent = cw;
                                row.claude_weekly_pct_text =
                                    st.format_pct_label(arr[1].f64_val()).into();
                                row.gemini_percent = g5;
                                row.gemini_pct_text = st.format_pct_label(arr[2].f64_val()).into();
                                row.gemini_weekly_percent = gw;
                                row.gemini_weekly_pct_text =
                                    st.format_pct_label(arr[3].f64_val()).into();
                                changed = true;
                            }
                        }
                        if let Some((prefix, tw)) = st.account_cooldowns.get(row.id.as_str()) {
                            let new_status: slint::SharedString =
                                format!("{} ({}s)", prefix, tw.u64_val()).into();
                            if row.status != new_status {
                                row.status = new_status;
                                changed = true;
                            }
                        }
                        if changed {
                            acc_model_fast.set_row_data(idx, row);
                        }
                    }
                }
            }
            if info_dirty && w.get_show_account_info() {
                w.set_info_account_claude_5h_pct(st.info_cl_5h.i32_val());
                w.set_info_account_claude_week_pct(st.info_cl_wk.i32_val());
                w.set_info_account_gemini_5h_pct(st.info_gm_5h.i32_val());
                w.set_info_account_gemini_week_pct(st.info_gm_wk.i32_val());
                if w.get_info_account_is_cooling() {
                    w.set_info_account_health_remaining(
                        format!("{}s", st.info_cooldown.u64_val()).into(),
                    );
                }
            }
            if mod_dirty {
                for idx in 0..mod_model_fast.row_count() {
                    if let Some(mut row) = mod_model_fast.row_data(idx) {
                        if let Some(arr) = st.model_tweens.get(row.id.as_str()) {
                            let qp = arr[0].i32_val();
                            let ac = arr[1].i32_val();
                            if row.quota_percent != qp || row.available_accounts_count != ac {
                                row.quota_percent = qp;
                                row.available_accounts_count = ac;
                                mod_model_fast.set_row_data(idx, row);
                            }
                        }
                    }
                }
            }
        },
    );
    UI_ANIM_TIMER.with(|cell| *cell.borrow_mut() = Some(anim_timer));

    // Periodic UI data sync timer (500ms, version-gated & cached)
    let timer = slint::Timer::default();
    let s_timer = Arc::clone(&stats_arc);
    let c_timer = Arc::clone(&config_arc);
    let b_timer = Arc::clone(&balancer_arc);
    let v_timer = Arc::clone(&cfg_version);
    let states_timer = Arc::clone(&account_update_states);
    let p_running_timer = Arc::clone(&proxy_running);
    type StatsSyncKey = (i32, u64, u64, u64, u64, u64, u64, bool);
    let mut last_seen_version: u64 = 0;
    let mut last_logs_version: u64 = 0;
    let mut last_stats_key: Option<StatsSyncKey> = None;
    let mut mem_tick: u8 = 0;
    let w_timer = window_handle;

    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            let Some(w) = w_timer.upgrade() else {
                return;
            };

            w.set_proxy_running(p_running_timer.load(Ordering::SeqCst));

            let animate = w.get_animate_ui_numbers();
            let range_idx = w.get_stat_time_range_index();
            let stats_ver = s_timer.stats_version.load(Ordering::Relaxed);
            let mcp_total = s_timer.mcp_total_calls.load(Ordering::Relaxed);
            let mcp_search = s_timer.mcp_search_calls.load(Ordering::Relaxed);
            let mcp_fetch = s_timer.mcp_fetch_calls.load(Ordering::Relaxed);
            let cat_ref = s_timer.catalog_refreshes.load(Ordering::Relaxed);
            let (_, _, _, balancer_hit_rate, _) = b_timer.get_metrics();

            if mem_tick == 0 {
                w.set_app_memory(get_process_memory_string().into());
                s_timer.flush_if_dirty();
            }
            mem_tick = (mem_tick + 1) % 4;

            let stats_key = (
                range_idx,
                stats_ver,
                mcp_total,
                mcp_search,
                mcp_fetch,
                cat_ref,
                balancer_hit_rate.to_bits(),
                animate,
            );
            if last_stats_key != Some(stats_key) {
                last_stats_key = Some(stats_key);
                let rs = s_timer.get_stats_for_range(range_idx, balancer_hit_rate);
                w.set_app_memory(get_process_memory_string().into());

                let prompt_tok = rs.prompt_tokens;
                let comp_tok = rs.completion_tokens;
                let think_tok = rs.thinking_tokens;
                let reqs = rs.total_requests;
                let succ = rs.successful_requests;
                let errs = rs.error_requests;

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

                let (succ_pct, err_pct, succ_rate_val) = if reqs > 0 {
                    let s = (succ as f64 / reqs as f64) * 100.0;
                    let e = (errs as f64 / reqs as f64) * 100.0;
                    (s.round() as i32, e.round() as i32, s)
                } else {
                    (0, 0, 0.0)
                };

                let mut st = anim_state.borrow_mut();
                st.enabled = animate;
                st.all_reqs.set_target(reqs as f64, animate);
                st.total_tokens.set_target(rs.total_tokens as f64, animate);
                st.avg_latency_ms
                    .set_target(rs.avg_latency_ms as f64, animate);
                st.prompt_tokens.set_target(prompt_tok as f64, animate);
                st.completion_tokens.set_target(comp_tok as f64, animate);
                st.thinking_tokens.set_target(think_tok as f64, animate);
                st.prompt_pct.set_target(p_pct as f64, animate);
                st.comp_pct.set_target(c_pct as f64, animate);
                st.think_pct.set_target(t_pct as f64, animate);
                st.success_rate.set_target(succ_rate_val, animate);
                st.success_pct.set_target(succ_pct as f64, animate);
                st.success_count.set_target(succ as f64, animate);
                st.error_count.set_target(errs as f64, animate);
                st.error_pct.set_target(err_pct as f64, animate);
                st.max_latency_ms
                    .set_target(rs.max_latency_ms as f64, animate);
                st.claude_pct.set_target(rs.claude_pct as f64, animate);
                st.gemini_pct.set_target(rs.gemini_pct as f64, animate);
                st.cache_hit_rate.set_target(rs.cache_hit_rate, animate);
                st.p50_latency_ms
                    .set_target(rs.p50_latency_ms as f64, animate);
                st.p95_latency_ms
                    .set_target(rs.p95_latency_ms as f64, animate);
                st.p99_latency_ms
                    .set_target(rs.p99_latency_ms as f64, animate);
                st.mcp_total.set_target(mcp_total as f64, animate);
                st.mcp_search.set_target(mcp_search as f64, animate);
                st.mcp_fetch.set_target(mcp_fetch as f64, animate);
                st.catalog_refreshes.set_target(cat_ref as f64, animate);

                if !animate || !st.has_active_tweens() {
                    st.apply_stats_to_window(&w);
                }
            }

            // Sync accounts & models if config changed
            let current_version = v_timer.load(Ordering::Relaxed);
            let accounts_len = c_timer.read().accounts.len();
            if current_version != last_seen_version || accounts_len != accounts_model.row_count() {
                last_seen_version = current_version;
                let cfg = c_timer.read();
                let new_acc_data = build_account_data_list(&cfg);
                let new_mod_data = get_display_models(&cfg);

                {
                    let mut st = anim_state.borrow_mut();
                    st.enabled = animate;
                    st.is_ru = cfg.language.eq_ignore_ascii_case("ru");
                    st.is_zh = cfg.language.eq_ignore_ascii_case("zh");
                    st.show_hundredths = cfg.quota_show_hundredths;

                    let (nearest_cl_time, nearest_cl_acc) = cfg.nearest_reset_details(true, false);
                    let (nearest_gm_time, nearest_gm_acc) = cfg.nearest_reset_details(false, false);
                    let (pool_act, pool_exh, pool_dis) = cfg.pool_status_counts();
                    let cl5 = cfg.aggregate_claude_percent() as f64;
                    let clw = cfg.aggregate_claude_weekly_percent() as f64;
                    let gm5 = cfg.aggregate_gemini_percent() as f64;
                    let gmw = cfg.aggregate_gemini_weekly_percent() as f64;
                    let healthy_cnt = cfg.accounts.iter().filter(|a| a.is_pool_active()).count() as f64;

                    w.set_global_claude_reset(nearest_cl_time.into());
                    w.set_dash_nearest_claude_account(nearest_cl_acc.into());
                    w.set_global_claude_weekly_reset(cfg.nearest_claude_weekly_reset().into());
                    w.set_global_gemini_reset(nearest_gm_time.into());
                    w.set_dash_nearest_gemini_account(nearest_gm_acc.into());
                    w.set_global_gemini_weekly_reset(cfg.nearest_gemini_weekly_reset().into());

                    st.dash_claude_5h.set_target(cl5, animate);
                    st.dash_claude_wk.set_target(clw, animate);
                    st.dash_gemini_5h.set_target(gm5, animate);
                    st.dash_gemini_wk.set_target(gmw, animate);
                    st.dash_healthy_count.set_target(healthy_cnt, animate);
                    st.dash_pool_active
                        .set_target((pool_act + pool_exh) as f64, animate);
                    st.dash_pool_disabled.set_target(pool_dis as f64, animate);
                    if !animate {
                        st.apply_dash_quotas_to_window(&w);
                    }

                    // Update per-account quota tweens while keeping displayed numbers smooth
                    let cur_states = states_timer.read();
                    let mut final_accs = new_acc_data;
                    for row in &mut final_accs {
                        if let Some((is_updating, status_text)) = cur_states.get(row.id.as_str()) {
                            row.is_updating = *is_updating;
                            row.update_status_text = status_text.clone().into();
                        }
                        let vals: Option<[f64; 4]> = {
                            let entry = st
                                .account_quotas
                                .entry(row.id.to_string())
                                .or_insert_with(|| [SteppedTween::default(); 4]);
                            entry[0].set_target(row.claude_percent as f64, animate);
                            entry[1].set_target(row.claude_weekly_percent as f64, animate);
                            entry[2].set_target(row.gemini_percent as f64, animate);
                            entry[3].set_target(row.gemini_weekly_percent as f64, animate);
                            animate.then(|| {
                                [
                                    entry[0].f64_val(),
                                    entry[1].f64_val(),
                                    entry[2].f64_val(),
                                    entry[3].f64_val(),
                                ]
                            })
                        };
                        if let Some([c5, cw, g5, gw]) = vals {
                            row.claude_percent = c5.round() as i32;
                            row.quota_percent = row.claude_percent;
                            row.claude_pct_text = st.format_pct_label(c5).into();
                            row.claude_weekly_percent = cw.round() as i32;
                            row.claude_weekly_pct_text = st.format_pct_label(cw).into();
                            row.gemini_percent = g5.round() as i32;
                            row.gemini_pct_text = st.format_pct_label(g5).into();
                            row.gemini_weekly_percent = gw.round() as i32;
                            row.gemini_weekly_pct_text = st.format_pct_label(gw).into();
                        }
                    }

                    if accounts_len != accounts_model.row_count() {
                        accounts_model.set_vec(final_accs);
                    } else {
                        for (idx, row) in final_accs.into_iter().enumerate() {
                            accounts_model.set_row_data(idx, row);
                        }
                    }

                    st.account_quotas
                        .retain(|id, _| cfg.accounts.iter().any(|a| a.id == *id));

                    // Update per-model quota & account count tweens
                    let mut final_mods = new_mod_data;
                    for m in &mut final_mods {
                        let entry = st
                            .model_tweens
                            .entry(m.id.to_string())
                            .or_insert_with(|| [SteppedTween::default(); 2]);
                        entry[0].set_target(m.quota_percent as f64, animate);
                        entry[1].set_target(m.available_accounts_count as f64, animate);
                        if animate {
                            m.quota_percent = entry[0].i32_val();
                            m.available_accounts_count = entry[1].i32_val();
                        }
                    }
                    st.model_tweens
                        .retain(|id, _| final_mods.iter().any(|m| m.id.as_str() == id));
                    if final_mods.len() != models_model.row_count() {
                        models_model.set_vec(final_mods);
                    } else {
                        for (idx, row) in final_mods.into_iter().enumerate() {
                            models_model.set_row_data(idx, row);
                        }
                    }
                }

                let cfg_for_sync = cfg.clone();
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

            // Real-time Adaptive Backoff Ladder, Quota Lockouts & Auto-Heal status sync (single read lock!)
            {
                let acc_cfg_map: HashMap<String, (bool, String, i32, i32, i32, i32)> = {
                    let cfg = c_timer.read();
                    cfg.accounts
                        .iter()
                        .map(|a| {
                            (
                                a.id.clone(),
                                (
                                    a.is_active,
                                    a.status.clone(),
                                    a.available_percent(a.claude_percent),
                                    a.available_percent(a.claude_weekly_percent),
                                    a.available_percent(a.gemini_percent),
                                    a.available_percent(a.gemini_weekly_percent),
                                ),
                            )
                        })
                        .collect()
                };
                let mut st = anim_state.borrow_mut();
                for idx in 0..accounts_model.row_count() {
                    if let Some(mut row) = accounts_model.row_data(idx) {
                        let Some(&(is_active, ref cfg_status, _, _, _, _)) =
                            acc_cfg_map.get(row.id.as_str())
                        else {
                            continue;
                        };
                        if !is_active || cfg_status == "ERROR" || cfg_status == "DISABLED" {
                            st.account_cooldowns.remove(row.id.as_str());
                            let expected_status: slint::SharedString = cfg_status.as_str().into();
                            if row.status != expected_status {
                                row.status = expected_status;
                                accounts_model.set_row_data(idx, row);
                            }
                            continue;
                        }

                        let (h_stage, _f_count, rem_opt) = b_timer.get_health_status(row.id.as_str());
                        let prefix_opt = match h_stage {
                            amr::proxy::balancer::HealthStage::Healthy => None,
                            amr::proxy::balancer::HealthStage::SoftPause => Some("PAUSE"),
                            amr::proxy::balancer::HealthStage::Backoff => Some("BACKOFF"),
                            amr::proxy::balancer::HealthStage::Cooldown => Some("COOLDOWN"),
                            amr::proxy::balancer::HealthStage::Quarantine => Some("QUARANTINE"),
                            amr::proxy::balancer::HealthStage::Probing => None,
                        };

                        if let Some(prefix) = prefix_opt {
                            let target_secs = rem_opt.unwrap_or(1) as f64;
                            let entry = st
                                .account_cooldowns
                                .entry(row.id.to_string())
                                .or_insert_with(|| (prefix.to_string(), SteppedTween::default()));
                            entry.0 = prefix.to_string();
                            entry.1.set_target(target_secs, animate);
                            let expected: slint::SharedString =
                                format!("{} ({}s)", prefix, entry.1.u64_val()).into();
                            if row.status != expected {
                                row.status = expected;
                                accounts_model.set_row_data(idx, row);
                            }
                        } else {
                            st.account_cooldowns.remove(row.id.as_str());
                            let expected: slint::SharedString =
                                if h_stage == amr::proxy::balancer::HealthStage::Probing {
                                    "PROBING (1 TRY)".into()
                                } else {
                                    cfg_status.as_str().into()
                                };
                            if row.status != expected {
                                row.status = expected;
                                accounts_model.set_row_data(idx, row);
                            }
                        }
                    }
                }

                // Real-time quarantine countdown & quotas in account info modal
                if w.get_show_account_info() {
                    let acc_id = w.get_info_account_id();
                    if let Some(&(_, ref status, cl5, clw, gm5, gmw)) = acc_cfg_map.get(acc_id.as_str()) {
                        w.set_info_account_status(status.as_str().into());
                        st.info_cl_5h.set_target(cl5 as f64, animate);
                        st.info_cl_wk.set_target(clw as f64, animate);
                        st.info_gm_5h.set_target(gm5 as f64, animate);
                        st.info_gm_wk.set_target(gmw as f64, animate);
                        if !animate {
                            w.set_info_account_claude_5h_pct(cl5);
                            w.set_info_account_claude_week_pct(clw);
                            w.set_info_account_gemini_5h_pct(gm5);
                            w.set_info_account_gemini_week_pct(gmw);
                        }
                    }
                    let health = b_timer.get_detailed_health(acc_id.as_str());
                    if let Some(rem) = health.remaining_secs {
                        st.info_cooldown.set_target(rem as f64, animate);
                        w.set_info_account_is_cooling(true);
                        w.set_info_account_health_remaining(
                            format!("{}s", st.info_cooldown.u64_val()).into(),
                        );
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
            }

            // Live 1-second quota reset countdown refresh (Dashboard, Accounts, Account Info modal)
            if mem_tick % 2 == 0 {
                let cfg = c_timer.read();
                let is_ru = cfg.language.eq_ignore_ascii_case("ru");
                let is_zh = cfg.language.eq_ignore_ascii_case("zh");
                let (nearest_cl_time, nearest_cl_acc) = cfg.nearest_reset_details(true, false);
                let (nearest_gm_time, nearest_gm_acc) = cfg.nearest_reset_details(false, false);
                w.set_global_claude_reset(nearest_cl_time.into());
                w.set_dash_nearest_claude_account(nearest_cl_acc.into());
                w.set_global_claude_weekly_reset(cfg.nearest_claude_weekly_reset().into());
                w.set_global_gemini_reset(nearest_gm_time.into());
                w.set_dash_nearest_gemini_account(nearest_gm_acc.into());
                w.set_global_gemini_weekly_reset(cfg.nearest_gemini_weekly_reset().into());

                for idx in 0..accounts_model.row_count() {
                    if let Some(mut row) = accounts_model.row_data(idx) {
                        if let Some(acc) = cfg.accounts.iter().find(|a| a.id == row.id.as_str()) {
                            let c5: slint::SharedString = AppConfig::format_live_reset(acc.claude_reset_at, &acc.claude_reset, is_ru, is_zh).into();
                            let cw: slint::SharedString = AppConfig::format_live_reset(acc.claude_weekly_reset_at, &acc.claude_weekly_reset, is_ru, is_zh).into();
                            let g5: slint::SharedString = AppConfig::format_live_reset(acc.gemini_reset_at, &acc.gemini_reset, is_ru, is_zh).into();
                            let gw: slint::SharedString = AppConfig::format_live_reset(acc.gemini_weekly_reset_at, &acc.gemini_weekly_reset, is_ru, is_zh).into();
                            if row.claude_reset != c5 || row.claude_weekly_reset != cw || row.gemini_reset != g5 || row.gemini_weekly_reset != gw {
                                row.quota_reset = c5.clone();
                                row.claude_reset = c5;
                                row.claude_weekly_reset = cw;
                                row.gemini_reset = g5;
                                row.gemini_weekly_reset = gw;
                                accounts_model.set_row_data(idx, row);
                            }
                        }
                    }
                }

                if w.get_show_account_info() {
                    let acc_id = w.get_info_account_id();
                    if let Some(acc) = cfg.accounts.iter().find(|a| a.id == acc_id.as_str()) {
                        w.set_info_account_claude_5h_reset(AppConfig::format_live_reset(acc.claude_reset_at, &acc.claude_reset, is_ru, is_zh).into());
                        w.set_info_account_claude_week_reset(AppConfig::format_live_reset(acc.claude_weekly_reset_at, &acc.claude_weekly_reset, is_ru, is_zh).into());
                        w.set_info_account_gemini_5h_reset(AppConfig::format_live_reset(acc.gemini_reset_at, &acc.gemini_reset, is_ru, is_zh).into());
                        w.set_info_account_gemini_week_reset(AppConfig::format_live_reset(acc.gemini_weekly_reset_at, &acc.gemini_weekly_reset, is_ru, is_zh).into());
                    }
                }
            }

            // Lightweight, version-gated logs sync (never clones request/response bodies!)
            let cur_logs_ver = s_timer.logs_version.load(Ordering::Relaxed);
            if cur_logs_ver != last_logs_version {
                last_logs_version = cur_logs_ver;
                let max_cap = s_timer.max_log_capacity.load(Ordering::Relaxed).max(10);
                let summaries = s_timer.get_recent_log_summaries(max_cap);
                logs_model.set_vec(
                    summaries
                        .into_iter()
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
        },
    );

    timer
}
