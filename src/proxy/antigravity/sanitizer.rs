use serde_json::Value;

/// Strips third-party CLI agent billing/telemetry markers (e.g. `x-anthropic-billing-header`,
/// `cc_version=...`, `cch=...`) from prompt text so Google Cloud Code Pa WAF does not
/// trigger false-positive 429 rejections on third-party coding agents.
pub fn sanitize_prompt_text(text: &str) -> String {
    let mut kept_lines: Vec<&str> = Vec::new();
    let mut changed = false;

    for line in text.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("x-anthropic-billing-header:")
            || lower.contains("cc_version=") && lower.contains("cch=")
        {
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
                let cleaned = sanitize_prompt_text(&txt);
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

    if let Some(contents) = req_obj.get_mut("contents").and_then(|c| c.as_array_mut()) {
        for msg in contents.iter_mut() {
            if let Some(parts) = msg.get_mut("parts").and_then(|p| p.as_array_mut()) {
                for part in parts.iter_mut() {
                    if let Some(txt) = part.get("text").and_then(|t| t.as_str()).map(str::to_string) {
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
