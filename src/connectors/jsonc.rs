use crate::config::AppConfig;
use serde_json::{Map, Value};
use std::fs;
use std::io::Write;
use std::path::Path;

pub(crate) fn base_http_url(config: &AppConfig) -> String {
    let raw_host = config.host.trim();
    let host = match raw_host {
        "" | "0.0.0.0" => "127.0.0.1",
        "::" | "[::]" => "::1",
        other => other.trim_matches(['[', ']']),
    };
    if host.contains(':') {
        format!("http://[{}]:{}", host, config.port)
    } else {
        format!("http://{}:{}", host, config.port)
    }
}

pub(crate) fn mcp_http_url(config: &AppConfig) -> String {
    format!("{}/mcp", base_http_url(config))
}

pub(crate) fn atomic_write(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create dir: {}", e))?;
    }
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| format!("Failed to create temp file: {}", e))?;
    if let Ok(metadata) = fs::metadata(path) {
        let _ = tmp.as_file().set_permissions(metadata.permissions());
    }
    tmp.write_all(content)
        .map_err(|e| format!("Failed to write temp file: {}", e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("Failed to sync temp file: {}", e))?;
    tmp.persist(path)
        .map_err(|e| format!("Failed to persist config: {}", e))?;
    Ok(())
}

pub fn strip_jsonc(input: &str) -> String {
    let input = input.trim_start_matches('\u{FEFF}');
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if c == '"' {
            in_string = true;
            out.push(c);
            i += 1;
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
        } else {
            out.push(c);
            i += 1;
        }
    }

    // Remove trailing commas before '}' or ']' outside strings
    let out_chars: Vec<char> = out.chars().collect();
    let mut cleaned = String::with_capacity(out_chars.len());
    in_string = false;
    escaped = false;
    let mut j = 0;
    while j < out_chars.len() {
        let c = out_chars[j];
        if in_string {
            cleaned.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        if c == '"' {
            in_string = true;
            cleaned.push(c);
            j += 1;
            continue;
        }
        if c == ',' {
            let mut k = j + 1;
            while k < out_chars.len() && out_chars[k].is_whitespace() {
                k += 1;
            }
            if k < out_chars.len() && (out_chars[k] == '}' || out_chars[k] == ']') {
                j += 1;
                continue;
            }
        }
        cleaned.push(c);
        j += 1;
    }
    cleaned
}

pub(crate) fn read_json_object(path: &Path) -> Result<Map<String, Value>, String> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("Read error: {}", e))?;
    let stripped = strip_jsonc(&raw);
    if stripped.trim().is_empty() {
        return Ok(Map::new());
    }
    let val: Value = serde_json::from_str(&stripped).map_err(|e| format!("Invalid JSON: {}", e))?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err("Config root is not a JSON object".to_string()),
    }
}

pub(crate) fn write_json_object(path: &Path, map: &Map<String, Value>) -> Result<(), String> {
    let pretty = serde_json::to_string_pretty(&Value::Object(map.clone()))
        .map_err(|e| format!("JSON serialize error: {}", e))?;
    atomic_write(path, format!("{}\n", pretty).as_bytes())
}
