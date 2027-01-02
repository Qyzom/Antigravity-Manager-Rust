use super::{AppConfig, UpstreamAccount};
use crate::i18n::{get_translations, Language};

impl AppConfig {
    pub fn calculate_jittered_secs(base_mins: u32, jitter_percent: u8) -> u64 {
        let base_secs = (base_mins.max(1) as u64) * 60;
        if jitter_percent == 0 {
            return base_secs;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let mut x = nanos ^ (nanos << 13) ^ (nanos >> 17) ^ (nanos << 5);
        if x == 0 {
            x = 1234567;
        }
        let range = (jitter_percent as u32 * 2) + 1;
        let pct_offset = ((x % range) as i32) - (jitter_percent as i32);
        let factor = 1.0 + (pct_offset as f64 / 100.0);
        let jittered = ((base_secs as f64) * factor).round() as u64;
        jittered.max(20)
    }

    pub fn random_delay_ms(min_ms: u64, max_ms: u64) -> u64 {
        if min_ms >= max_ms {
            return min_ms;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let mut x = nanos ^ (nanos << 7) ^ (nanos >> 11) ^ (nanos << 3);
        if x == 0 {
            x = 7654321;
        }
        min_ms + ((x as u64) % (max_ms - min_ms + 1))
    }

    pub fn format_live_reset(
        reset_at: Option<i64>,
        fallback: &str,
        is_ru: bool,
        is_zh: bool,
    ) -> String {
        if let Some(ts) = reset_at {
            let now = chrono::Utc::now().timestamp();
            let rem_secs = (ts - now).max(0) as u64;
            let days = rem_secs / 86_400;
            let hours = (rem_secs % 86_400) / 3_600;
            let mins = (rem_secs % 3_600) / 60;
            let secs = rem_secs % 60;
            let raw = if days > 0 {
                format!("{}d {:02}h", days, hours)
            } else if hours > 0 {
                format!("{}h {:02}m", hours, mins)
            } else if mins >= 10 {
                format!("{}m", mins)
            } else if mins > 0 {
                format!("{}m {:02}s", mins, secs)
            } else {
                format!("{}s", secs)
            };
            return if is_ru {
                raw.replace('d', "д")
                    .replace('h', "ч")
                    .replace('m', "м")
                    .replace('s', "с")
            } else if is_zh {
                raw.replace('d', "天")
                    .replace('h', "小时")
                    .replace('m', "分")
                    .replace('s', "秒")
            } else {
                raw
            };
        }
        Self::localize_reset_str(fallback, is_ru, is_zh)
    }

    pub fn localize_reset_str(raw: &str, is_ru: bool, is_zh: bool) -> String {
        let clean = raw
            .trim()
            .trim_start_matches("Reset: in ")
            .trim_start_matches("Reset: ")
            .trim_start_matches("in ")
            .trim_start_matches("через ")
            .trim_start_matches("约 ")
            .trim();
        if clean.is_empty() || clean == "—" || clean == "-" {
            return "—".to_string();
        }
        if is_ru {
            clean.replace('d', "д").replace('h', "ч").replace('m', "м")
        } else if is_zh {
            clean
                .replace('d', "天")
                .replace('h', "小时")
                .replace('m', "分")
        } else {
            clean.to_string()
        }
    }

    pub fn format_percent_num(&self, pct: f64) -> String {
        let clamped = pct.clamp(0.0, 100.0);
        if self.quota_show_hundredths {
            format!("{:.2}%", clamped)
        } else {
            format!("{}%", clamped.round() as i32)
        }
    }

    pub fn format_quota_label_f64(&self, pct: f64) -> String {
        let lang = Language::from_str_code(&self.language);
        let t = get_translations(lang);
        format!("{} {}", self.format_percent_num(pct), t.lbl_available)
    }

    pub fn format_quota_label(&self, pct: i32) -> String {
        self.format_quota_label_f64(pct as f64)
    }

    pub fn exact_account_claude_pct(acc: &UpstreamAccount) -> f64 {
        if acc.status == "ERROR" {
            return 0.0;
        }
        let vals: Vec<f64> = acc
            .available_models
            .iter()
            .filter(|m| !m.disabled && m.provider != "gemini")
            .map(|m| (m.remaining_fraction * 100.0).clamp(0.0, 100.0))
            .collect();
        if !vals.is_empty() {
            vals.iter().sum::<f64>() / vals.len() as f64
        } else {
            acc.claude_percent as f64
        }
    }

    pub fn aggregate_claude_percent_f64(&self) -> f64 {
        let active: Vec<_> = self.accounts.iter().filter(|a| a.is_pool_active()).collect();
        if active.is_empty() {
            return 0.0;
        }
        let sum: f64 = active.iter().map(|a| a.available_percent(a.claude_percent) as f64).sum();
        sum / active.len() as f64
    }

    pub fn aggregate_gemini_percent_f64(&self) -> f64 {
        let active: Vec<_> = self.accounts.iter().filter(|a| a.is_pool_active()).collect();
        if active.is_empty() {
            return 0.0;
        }
        let sum: f64 = active.iter().map(|a| a.available_percent(a.gemini_percent) as f64).sum();
        sum / active.len() as f64
    }

    pub fn format_claude_quota(&self) -> String {
        self.format_quota_label_f64(self.aggregate_claude_percent_f64())
    }

    pub fn format_gemini_quota(&self) -> String {
        self.format_quota_label_f64(self.aggregate_gemini_percent_f64())
    }

    pub fn format_claude_weekly_quota(&self) -> String {
        self.format_quota_label(self.aggregate_claude_weekly_percent())
    }

    pub fn format_gemini_weekly_quota(&self) -> String {
        self.format_quota_label(self.aggregate_gemini_weekly_percent())
    }

    pub fn aggregate_claude_percent(&self) -> i32 {
        let active: Vec<_> = self.accounts.iter().filter(|a| a.is_pool_active()).collect();
        if active.is_empty() {
            return 0;
        }
        let sum: i32 = active.iter().map(|a| a.available_percent(a.claude_percent)).sum();
        sum / active.len() as i32
    }

    pub fn aggregate_claude_weekly_percent(&self) -> i32 {
        let active: Vec<_> = self.accounts.iter().filter(|a| a.is_pool_active()).collect();
        if active.is_empty() {
            return 0;
        }
        let sum: i32 = active.iter().map(|a| a.available_percent(a.claude_weekly_percent)).sum();
        sum / active.len() as i32
    }

    pub fn aggregate_gemini_percent(&self) -> i32 {
        let active: Vec<_> = self.accounts.iter().filter(|a| a.is_pool_active()).collect();
        if active.is_empty() {
            return 0;
        }
        let sum: i32 = active.iter().map(|a| a.available_percent(a.gemini_percent)).sum();
        sum / active.len() as i32
    }

    pub fn aggregate_gemini_weekly_percent(&self) -> i32 {
        let active: Vec<_> = self.accounts.iter().filter(|a| a.is_pool_active()).collect();
        if active.is_empty() {
            return 0;
        }
        let sum: i32 = active.iter().map(|a| a.available_percent(a.gemini_weekly_percent)).sum();
        sum / active.len() as i32
    }

    fn parse_reset_minutes(raw: &str) -> Option<u64> {
        let s = raw.trim().to_lowercase();
        if s.is_empty() || s == "—" || s == "-" || s == "ready" || s == "n/a" {
            return None;
        }
        let mut total_mins: u64 = 0;
        let mut found = false;
        for token in s.split_whitespace() {
            if let Some(num) = token.strip_suffix('d').and_then(|v| v.parse::<u64>().ok()) {
                total_mins = total_mins.saturating_add(num.saturating_mul(24 * 60));
                found = true;
            } else if let Some(num) = token.strip_suffix('h').and_then(|v| v.parse::<u64>().ok()) {
                total_mins = total_mins.saturating_add(num.saturating_mul(60));
                found = true;
            } else if let Some(num) = token.strip_suffix('m').and_then(|v| v.parse::<u64>().ok()) {
                total_mins = total_mins.saturating_add(num);
                found = true;
            }
        }
        if found {
            Some(total_mins)
        } else {
            None
        }
    }

    /// Returns `(localized_reset_time, account_label)` for the earliest resetting active account.
    pub fn nearest_reset_details(&self, is_claude: bool, weekly: bool) -> (String, String) {
        let is_ru = self.language.eq_ignore_ascii_case("ru");
        let is_zh = self.language.eq_ignore_ascii_case("zh");
        let now_secs = chrono::Utc::now().timestamp();
        let mut best: Option<(u64, String, String)> = None;
        let mut fallback: Option<(String, String)> = None;

        for acc in self.accounts.iter().filter(|a| a.is_pool_active()) {
            let (raw, reset_at) = match (is_claude, weekly) {
                (true, false) => (&acc.claude_reset, acc.claude_reset_at),
                (true, true) => (&acc.claude_weekly_reset, acc.claude_weekly_reset_at),
                (false, false) => (&acc.gemini_reset, acc.gemini_reset_at),
                (false, true) => (&acc.gemini_weekly_reset, acc.gemini_weekly_reset_at),
            };
            let localized = Self::format_live_reset(reset_at, raw, is_ru, is_zh);
            let label = acc.name.clone();
            if let Some(ts) = reset_at {
                let mins = ((ts - now_secs).max(0) as u64) / 60;
                if best.as_ref().is_none_or(|(b_mins, _, _)| mins < *b_mins) {
                    best = Some((mins, localized, label));
                }
            } else if let Some(mins) = Self::parse_reset_minutes(raw) {
                if best.as_ref().is_none_or(|(b_mins, _, _)| mins < *b_mins) {
                    best = Some((mins, localized, label));
                }
            } else if fallback.is_none() && localized != "—" {
                fallback = Some((localized, label));
            }
        }

        if let Some((_, time, acc_label)) = best {
            (time, acc_label)
        } else if let Some((time, acc_label)) = fallback {
            (time, acc_label)
        } else {
            ("—".to_string(), String::new())
        }
    }

    pub fn pool_status_counts(&self) -> (usize, usize, usize) {
        let mut active = 0usize;
        let mut exhausted = 0usize;
        let mut disabled = 0usize;
        for acc in &self.accounts {
            if !acc.is_pool_active() {
                disabled += 1;
            } else if acc.available_percent(acc.claude_percent) == 0 && acc.available_percent(acc.gemini_percent) == 0 {
                exhausted += 1;
            } else {
                active += 1;
            }
        }
        (active, exhausted, disabled)
    }

    pub fn nearest_claude_reset(&self) -> String {
        self.nearest_reset_details(true, false).0
    }

    pub fn nearest_claude_weekly_reset(&self) -> String {
        self.nearest_reset_details(true, true).0
    }

    pub fn nearest_gemini_reset(&self) -> String {
        self.nearest_reset_details(false, false).0
    }

    pub fn nearest_gemini_weekly_reset(&self) -> String {
        self.nearest_reset_details(false, true).0
    }

    /// Evaluates an account against `auto_quota_reserve_enabled` and `quota_protection_threshold`:
    /// - When enabled and both Claude & Gemini (checking 5h AND weekly windows) are at or below threshold,
    ///   automatically disables the account (`status = "QUOTA_RESERVE"`) so remaining quota is preserved.
    /// - When either family's 5h AND weekly quota recovers above threshold, automatically re-enables
    ///   accounts that were disabled by Quota Reserve (never touching manually disabled accounts).
    pub fn apply_quota_reserve_for_account(&mut self, account_id: &str) -> bool {
        let thr = self.quota_protection_threshold as i32;
        let enabled = self.auto_quota_reserve_enabled && thr > 0;
        let mut changed = false;

        if let Some(acc) = self.accounts.iter_mut().find(|a| a.id == account_id) {
            if acc.status == "ERROR" {
                return false;
            }
            if !enabled {
                if !acc.is_active && acc.auto_disabled_by_quota_reserve {
                    acc.is_active = true;
                    acc.status = "ACTIVE".to_string();
                    acc.auto_disabled_by_quota_reserve = false;
                    changed = true;
                }
            } else {
                let claude_above = acc.claude_percent > thr && acc.claude_weekly_percent > thr;
                let gemini_above = acc.gemini_percent > thr && acc.gemini_weekly_percent > thr;

                if !claude_above && !gemini_above {
                    if acc.is_active {
                        acc.is_active = false;
                        acc.status = "QUOTA_RESERVE".to_string();
                        acc.auto_disabled_by_quota_reserve = true;
                        changed = true;
                        log::info!(
                            "[QuotaReserve] Auto-disabled '{}' (Claude 5h/wk: {}%/{}%, Gemini 5h/wk: {}%/{}%, threshold: {}%)",
                            acc.name,
                            acc.claude_percent,
                            acc.claude_weekly_percent,
                            acc.gemini_percent,
                            acc.gemini_weekly_percent,
                            thr
                        );
                    }
                } else if !acc.is_active && acc.auto_disabled_by_quota_reserve {
                    acc.is_active = true;
                    acc.status = "ACTIVE".to_string();
                    acc.auto_disabled_by_quota_reserve = false;
                    changed = true;
                    log::info!(
                        "[QuotaReserve] Auto-enabled '{}' after quota recovery (Claude 5h/wk: {}%/{}%, Gemini 5h/wk: {}%/{}%, threshold: {}%)",
                        acc.name,
                        acc.claude_percent,
                        acc.claude_weekly_percent,
                        acc.gemini_percent,
                        acc.gemini_weekly_percent,
                        thr
                    );
                }
            }
        }

        if changed && self.accounts.iter().any(|a| !a.available_models.is_empty()) {
            self.rebuild_models_from_accounts();
        }
        changed
    }

    pub fn apply_quota_reserve_all(&mut self) -> bool {
        let ids: Vec<String> = self.accounts.iter().map(|a| a.id.clone()).collect();
        let mut any_changed = false;
        for id in ids {
            if self.apply_quota_reserve_for_account(&id) {
                any_changed = true;
            }
        }
        any_changed
    }
}
