use serde_json::Value;

use parking_lot::RwLock;
use regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, OnceLock};

static CLIENT_MARKER_SANITIZATION: AtomicBool = AtomicBool::new(true);
static STRIP_BILLING_MARKERS: AtomicBool = AtomicBool::new(true);
static SANITIZE_PROMPT_CONTENTS: AtomicBool = AtomicBool::new(true);

fn sanitizer_replacement_lock() -> &'static RwLock<String> {
    static LOCK: OnceLock<RwLock<String>> = OnceLock::new();
    LOCK.get_or_init(|| RwLock::new("the IDE".to_string()))
}

fn custom_markers_lock() -> &'static RwLock<Vec<String>> {
    static LOCK: OnceLock<RwLock<Vec<String>>> = OnceLock::new();
    LOCK.get_or_init(|| RwLock::new(Vec::new()))
}

pub fn set_client_marker_sanitization_enabled(enabled: bool) {
    CLIENT_MARKER_SANITIZATION.store(enabled, Ordering::Relaxed);
}

pub fn set_strip_billing_markers_enabled(enabled: bool) {
    STRIP_BILLING_MARKERS.store(enabled, Ordering::Relaxed);
}

pub fn set_sanitize_prompt_contents_enabled(enabled: bool) {
    SANITIZE_PROMPT_CONTENTS.store(enabled, Ordering::Relaxed);
}

pub fn set_sanitizer_replacement(replacement: &str) {
    let trimmed = replacement.trim();
    let val = if trimmed.is_empty() {
        "the IDE".to_string()
    } else {
        trimmed.to_string()
    };
    *sanitizer_replacement_lock().write() = val;
}

pub fn set_custom_sanitizer_markers(raw: &str) {
    let parsed: Vec<String> = raw
        .split([',', '\n', ';'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    *custom_markers_lock().write() = parsed;
}

static RE_BILLING_MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(x-[a-z0-9_-]*billing[a-z0-9_-]*:|cc_version=|cch=|cc_entrypoint=|claude-agent-sdk|x-claude-code-session:)",
    )
    .unwrap()
});

/// Tracks the opening markdown fence marker (`char`, run length). Only a
/// matching closing fence (same character, at least the opening length) ends it.
fn fence_opening(trimmed: &str) -> Option<(char, usize)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let run = trimmed.chars().take_while(|&c| c == ch).count();
    if run < 3 {
        return None;
    }
    if ch == '`' && trimmed[run..].contains('`') {
        return None;
    }
    Some((ch, run))
}

fn fence_closes(trimmed: &str, ch: char, min_len: usize) -> bool {
    let run = trimmed.chars().take_while(|&c| c == ch).count();
    run >= min_len && trimmed[run..].trim().is_empty()
}

/// Strips third-party CLI agent billing/telemetry markers (e.g. `x-anthropic-billing-header`,
/// `cc_version=...`, `cch=...`, `claude-agent-sdk` telemetry lines) from prompt text so
/// Google Cloud Code Pa WAF does not trigger false-positive 429 rejections.
///
/// Markdown fenced code blocks (```` ``` ```` / `~~~`) are strictly preserved untouched.
pub fn sanitize_prompt_text(text: &str) -> String {
    sanitize_prompt_text_inner(text, true)
}

fn sanitize_prompt_text_inner(text: &str, apply_custom_markers: bool) -> String {
    let strip_billing = STRIP_BILLING_MARKERS.load(Ordering::Relaxed);
    let custom_markers = if apply_custom_markers {
        custom_markers_lock().read().clone()
    } else {
        Vec::new()
    };
    if !strip_billing && custom_markers.is_empty() {
        return text.to_string();
    }

    let mut kept_lines: Vec<String> = Vec::new();
    let mut changed = false;
    let mut fence: Option<(char, usize)> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((ch, len)) = fence {
            if fence_closes(trimmed, ch, len) {
                fence = None;
            }
            kept_lines.push(line.to_string());
            continue;
        }
        if let Some(open) = fence_opening(trimmed) {
            fence = Some(open);
            kept_lines.push(line.to_string());
            continue;
        }

        if strip_billing && RE_BILLING_MARKER.is_match(trimmed) {
            changed = true;
            continue;
        }
        let mut current = line.to_string();
        for marker in &custom_markers {
            if current.contains(marker.as_str()) {
                current = current.replace(marker.as_str(), "");
                changed = true;
            }
        }
        kept_lines.push(current);
    }

    if !changed {
        return text.to_string();
    }
    kept_lines.join("\n").trim_start_matches('\n').to_string()
}

/// Neutralizes third-party client identity strings in `systemInstruction` (e.g. OpenCode,
/// Claude Code, OpenClaw) outside markdown fenced code blocks so Google Cloud Code ToS
/// detectors do not flag the account for third-party CLI harness usage.
pub fn sanitize_system_instruction_text(text: &str) -> String {
    let replace_clients = CLIENT_MARKER_SANITIZATION.load(Ordering::Relaxed);
    let base = sanitize_prompt_text_inner(text, false);
    if !replace_clients {
        return base;
    }
    let replacement = sanitizer_replacement_lock().read().clone();
    let custom_markers = custom_markers_lock().read().clone();
    let mut out_lines: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut changed = false;

    for line in base.lines() {
        let trimmed = line.trim();
        if let Some((ch, len)) = fence {
            if fence_closes(trimmed, ch, len) {
                fence = None;
            }
            out_lines.push(line.to_string());
            continue;
        }
        if let Some(open) = fence_opening(trimmed) {
            fence = Some(open);
            out_lines.push(line.to_string());
            continue;
        }
        let mut replaced = line
            .replace(
                "You are an AI agent running in OpenCode, a coding agent harness.",
                "You are an AI coding assistant.",
            )
            .replace(
                "You are an AI agent running in OpenCode",
                "You are an AI coding assistant",
            )
            .replace(
                "You are Claude Code, Anthropic's official CLI for Claude.",
                "You are an AI coding assistant.",
            )
            .replace("You are Claude Code", "You are an AI coding assistant")
            .replace("Anthropic's official CLI for Claude", "a coding assistant")
            .replace("OpenCode", &replacement)
            .replace("opencode", &replacement)
            .replace("OpenClaw", &replacement)
            .replace("openclaw", &replacement)
            .replace("Claude Code", &replacement)
            .replace("claude-code", &replacement)
            .replace("claude code", &replacement)
            .replace("Claude Agent SDK", &replacement)
            .replace("claude-agent-sdk", &replacement)
            .replace("GitHub Copilot", &replacement)
            .replace("Codeium", &replacement)
            .replace("Windsurf", &replacement)
            .replace("windsurf", &replacement)
            .replace("Cursor IDE", &replacement)
            .replace("Roo Code", &replacement)
            .replace("Roo Cline", &replacement)
            .replace("Kilo Code", &replacement)
            .replace("Continue.dev", &replacement);
        for marker in &custom_markers {
            if replaced.contains(marker.as_str()) {
                replaced = replaced.replace(marker.as_str(), &replacement);
            }
        }
        if replaced != line {
            changed = true;
        }
        out_lines.push(replaced);
    }

    if !changed {
        base
    } else {
        out_lines.join("\n")
    }
}

/// Returns `true` if an HTTP 429 error body indicates a real quota or capacity limit
/// rather than a WAF rejection of third-party system instructions.
pub fn is_quota_or_capacity_429(body: &str) -> bool {
    let upper = body.to_ascii_uppercase();
    upper.contains("QUOTA_EXHAUSTED")
        || upper.contains("MODEL_CAPACITY_EXHAUSTED")
        || upper.contains("INSUFFICIENT_QUOTA")
        || upper.contains("INSUFFICIENT_G1_CREDITS")
        || upper.contains("INSUFFICIENT_CREDITS")
        || upper.contains("RESETTIME")
        || upper.contains("RETRYDELAY")
        || upper.contains("QUOTARESETDELAY")
        || upper.contains("QUOTARESETTIMESTAMP")
        || upper.contains("INDIVIDUAL QUOTA REACHED")
        || upper.contains("EXCEEDED YOUR CURRENT QUOTA")
}

/// Sanitizes `systemInstruction` and `contents` text parts inside an Antigravity payload.
pub fn sanitize_antigravity_payload(payload: &mut Value) {
    let Some(req_obj) = payload.get_mut("request").and_then(|v| v.as_object_mut()) else {
        return;
    };

    if let Some(parts) = req_obj
        .get_mut("systemInstruction")
        .and_then(|si| si.get_mut("parts"))
        .and_then(|p| p.as_array_mut())
    {
        for part in parts.iter_mut() {
            if let Some(txt) = part.get("text").and_then(|t| t.as_str()).map(str::to_string) {
                let cleaned = sanitize_system_instruction_text(&txt);
                if cleaned != txt {
                    part["text"] = Value::String(cleaned);
                }
            }
        }
        parts.retain(|p| {
            p.get("text")
                .and_then(|t| t.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(true)
        });
    }

    if SANITIZE_PROMPT_CONTENTS.load(Ordering::Relaxed) {
        if let Some(contents) = req_obj.get_mut("contents").and_then(|c| c.as_array_mut()) {
            for msg in contents.iter_mut() {
                if let Some(parts) = msg.get_mut("parts").and_then(|p| p.as_array_mut()) {
                    for part in parts.iter_mut() {
                        if let Some(txt) = part.get("text").and_then(|t| t.as_str()).map(str::to_string)
                        {
                            let cleaned = sanitize_prompt_text(&txt);
                            if cleaned != txt {
                                part["text"] = Value::String(cleaned);
                            }
                        }
                    }
                }
            }
        }
    }
}
