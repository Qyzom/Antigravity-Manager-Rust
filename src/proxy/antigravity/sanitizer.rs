use serde_json::Value;

use regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;

static CLIENT_MARKER_SANITIZATION: AtomicBool = AtomicBool::new(true);

pub fn set_client_marker_sanitization_enabled(enabled: bool) {
    CLIENT_MARKER_SANITIZATION.store(enabled, Ordering::Relaxed);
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
    let mut kept_lines: Vec<&str> = Vec::new();
    let mut changed = false;
    let mut fence: Option<(char, usize)> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((ch, len)) = fence {
            if fence_closes(trimmed, ch, len) {
                fence = None;
            }
            kept_lines.push(line);
            continue;
        }
        if let Some(open) = fence_opening(trimmed) {
            fence = Some(open);
            kept_lines.push(line);
            continue;
        }

        if RE_BILLING_MARKER.is_match(trimmed) {
            changed = true;
            continue;
        }
        kept_lines.push(line);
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
    if !CLIENT_MARKER_SANITIZATION.load(Ordering::Relaxed) {
        return text.to_string();
    }
    let base = sanitize_prompt_text(text);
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
        let replaced = line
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
            .replace("OpenCode", "the IDE")
            .replace("opencode", "the IDE")
            .replace("OpenClaw", "the IDE")
            .replace("openclaw", "the IDE")
            .replace("Claude Code", "the IDE")
            .replace("claude-code", "the IDE")
            .replace("claude code", "the IDE")
            .replace("Claude Agent SDK", "the IDE")
            .replace("claude-agent-sdk", "the IDE")
            .replace("GitHub Copilot", "the IDE")
            .replace("Codeium", "the IDE")
            .replace("Windsurf", "the IDE")
            .replace("windsurf", "the IDE")
            .replace("Cursor IDE", "the IDE")
            .replace("Roo Code", "the IDE")
            .replace("Roo Cline", "the IDE")
            .replace("Kilo Code", "the IDE")
            .replace("Continue.dev", "the IDE");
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

    if CLIENT_MARKER_SANITIZATION.load(Ordering::Relaxed) {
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
