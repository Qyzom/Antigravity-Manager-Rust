pub mod jsonc;
pub mod writers;

pub use jsonc::strip_jsonc;

use crate::config::AppConfig;
use std::path::PathBuf;
use writers::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectorSyncStatus {
    Synced,
    Outdated,
    NotSynced,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct ConnectorDescriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
}

pub const CONNECTORS: &[ConnectorDescriptor] = &[
    ConnectorDescriptor {
        id: "opencode_api",
        name: "OpenCode — API",
        category: "API",
    },
    ConnectorDescriptor {
        id: "opencode_mcp",
        name: "OpenCode — MCP",
        category: "MCP",
    },
    ConnectorDescriptor {
        id: "claude_code_api",
        name: "Claude Code — API",
        category: "API",
    },
    ConnectorDescriptor {
        id: "claude_code_mcp",
        name: "Claude Code — MCP",
        category: "MCP",
    },
    ConnectorDescriptor {
        id: "codex_api",
        name: "Codex CLI — API",
        category: "API",
    },
    ConnectorDescriptor {
        id: "codex_mcp",
        name: "Codex CLI — MCP",
        category: "MCP",
    },
    ConnectorDescriptor {
        id: "gemini_cli_api",
        name: "Gemini CLI — API",
        category: "API",
    },
    ConnectorDescriptor {
        id: "gemini_cli_mcp",
        name: "Gemini CLI — MCP",
        category: "MCP",
    },
    ConnectorDescriptor {
        id: "deepseek_harness",
        name: "DeepSeek Harness — API",
        category: "API",
    },
    ConnectorDescriptor {
        id: "cursor",
        name: "Cursor — MCP",
        category: "MCP",
    },
    ConnectorDescriptor {
        id: "cline",
        name: "Cline / Roo Code",
        category: "API & MCP",
    },
    ConnectorDescriptor {
        id: "openclaw_api",
        name: "OpenClaw — API",
        category: "API",
    },
    ConnectorDescriptor {
        id: "windsurf_mcp",
        name: "Windsurf — MCP",
        category: "MCP",
    },
    ConnectorDescriptor {
        id: "factory_droid_api",
        name: "Factory Droid — API",
        category: "API",
    },
    ConnectorDescriptor {
        id: "hermes_api",
        name: "Hermes — API",
        category: "API",
    },
];

pub fn migrate_legacy_connector_ids(config: &mut AppConfig) -> bool {
    let mut changed = false;
    let mut next = Vec::new();
    for id in &config.enabled_connectors {
        match id.as_str() {
            "opencode" => {
                next.push("opencode_api".to_string());
                next.push("opencode_mcp".to_string());
                changed = true;
            }
            "claude_code" => {
                next.push("claude_code_api".to_string());
                next.push("claude_code_mcp".to_string());
                changed = true;
            }
            "codex" => {
                next.push("codex_api".to_string());
                next.push("codex_mcp".to_string());
                changed = true;
            }
            "gemini_cli" => {
                next.push("gemini_cli_api".to_string());
                next.push("gemini_cli_mcp".to_string());
                changed = true;
            }
            _ => next.push(id.clone()),
        }
    }
    if changed {
        next.sort();
        next.dedup();
        config.enabled_connectors = next;
    }
    changed
}

fn home_dir() -> Option<PathBuf> {
    dirs::home_dir()
}

pub fn connector_config_path(id: &str) -> Option<PathBuf> {
    let home = home_dir()?;
    match id {
        "opencode_api" | "opencode_mcp" => {
            #[cfg(windows)]
            {
                if let Some(appdata) = dirs::config_dir() {
                    return Some(appdata.join("opencode").join("opencode.json"));
                }
            }
            Some(home.join(".config").join("opencode").join("opencode.json"))
        }
        "claude_code_api" => Some(home.join(".claude").join("settings.json")),
        "claude_code_mcp" => Some(home.join(".claude.json")),
        "codex_api" | "codex_mcp" => Some(home.join(".codex").join("config.toml")),
        "gemini_cli_api" => Some(home.join(".gemini").join(".env")),
        "gemini_cli_mcp" => Some(home.join(".gemini").join("settings.json")),
        "deepseek_harness" => Some(home.join(".deepseek").join("config.json")),
        "cursor" => Some(home.join(".cursor").join("mcp.json")),
        "cline" => Some(home.join(".amr").join("connectors").join("cline-amr.json")),
        "openclaw_api" => Some(home.join(".openclaw").join("openclaw.json")),
        "windsurf_mcp" => Some(home.join(".codeium").join("windsurf").join("mcp_config.json")),
        "factory_droid_api" => Some(home.join(".factory").join("config.json")),
        "hermes_api" => Some(home.join(".hermes").join("config.json")),
        _ => None,
    }
}

pub(crate) fn model_has_xhigh_variant(config: &AppConfig, model_id: &str) -> bool {
    let clean_req = model_id.strip_suffix("-disabled").unwrap_or(model_id);
    let (base, _) = AppConfig::strip_effort_suffix(clean_req);
    config.accounts.iter().filter(|a| a.is_pool_active()).any(|acc| {
        acc.available_models.iter().any(|am| {
            let clean = am.id.strip_suffix("-disabled").unwrap_or(&am.id);
            let (am_base, eff) = AppConfig::strip_effort_suffix(clean);
            am_base == base && eff == Some("xhigh")
        })
    })
}

pub fn active_chat_models(config: &AppConfig) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = config
        .models
        .iter()
        .filter(|m| m.is_enabled && !m.id.is_empty())
        .filter(|m| !m.is_media_or_utility())
        .filter(|m| config.is_model_visible_in_catalog(m))
        .filter(|m| config.is_model_enabled(&m.id))
        .map(|m| {
            let name = if m.display_name.trim().is_empty() {
                m.id.clone()
            } else {
                m.display_name.clone()
            };
            (m.id.clone(), name)
        })
        .collect();
    items.sort_by(|a, b| AppConfig::compare_model_ids_by_effort(&a.0, &b.0));
    items.dedup_by(|a, b| a.0 == b.0);
    items
}

pub fn sync_connector(id: &str, config: &AppConfig, enable: bool) -> Result<(), String> {
    let path = connector_config_path(id).ok_or_else(|| format!("Unknown connector: {}", id))?;
    // Disabling a connector must never create a config file that did not exist.
    if !enable && !path.exists() {
        return Ok(());
    }
    match id {
        "opencode_api" => sync_opencode_api(&path, config, enable),
        "opencode_mcp" => sync_opencode_mcp(&path, config, enable),
        "claude_code_api" => sync_claude_code_api(&path, config, enable),
        "claude_code_mcp" => sync_claude_code_mcp(&path, config, enable),
        "codex_api" => sync_codex_block(
            &path,
            CODEX_API_START,
            CODEX_API_END,
            &build_codex_api_block(config),
            enable,
        ),
        "codex_mcp" => sync_codex_block(
            &path,
            CODEX_MCP_START,
            CODEX_MCP_END,
            &build_codex_mcp_block(config),
            enable,
        ),
        "gemini_cli_api" => sync_gemini_cli_api(&path, config, enable),
        "gemini_cli_mcp" => sync_gemini_cli_mcp(&path, config, enable),
        "deepseek_harness" => sync_deepseek_harness(&path, config, enable),
        "cursor" => sync_cursor(&path, config, enable),
        "cline" => sync_cline(&path, config, enable),
        "openclaw_api" => sync_openclaw_api(&path, config, enable),
        "windsurf_mcp" => sync_cursor(&path, config, enable),
        "factory_droid_api" => sync_provider_amr_entry(&path, config, enable),
        "hermes_api" => sync_provider_amr_entry(&path, config, enable),
        _ => Err(format!("Unsupported connector: {}", id)),
    }
}

pub fn check_connector_status(id: &str, config: &AppConfig) -> ConnectorSyncStatus {
    let Some(path) = connector_config_path(id) else {
        return ConnectorSyncStatus::Error("Unknown connector".to_string());
    };
    match id {
        "opencode_api" => check_opencode_api_status(&path, config),
        "opencode_mcp" => check_opencode_mcp_status(&path, config),
        "claude_code_api" => check_claude_code_api_status(&path, config),
        "claude_code_mcp" => check_claude_code_mcp_status(&path, config),
        "codex_api" => check_codex_block_status(
            &path,
            CODEX_API_START,
            CODEX_API_END,
            &build_codex_api_block(config),
        ),
        "codex_mcp" => check_codex_block_status(
            &path,
            CODEX_MCP_START,
            CODEX_MCP_END,
            &build_codex_mcp_block(config),
        ),
        "gemini_cli_api" => check_gemini_cli_api_status(&path, config),
        "gemini_cli_mcp" => check_gemini_cli_mcp_status(&path, config),
        "deepseek_harness" => check_deepseek_harness_status(&path, config),
        "cursor" => check_cursor_status(&path, config),
        "cline" => check_cline_status(&path, config),
        "openclaw_api" => check_openclaw_api_status(&path, config),
        "windsurf_mcp" => check_cursor_status(&path, config),
        "factory_droid_api" => check_provider_amr_entry_status(&path, config),
        "hermes_api" => check_provider_amr_entry_status(&path, config),
        _ => ConnectorSyncStatus::Error("Unknown connector".to_string()),
    }
}

pub fn sync_all_enabled(config: &AppConfig) {
    for id in &config.enabled_connectors {
        if let Err(e) = sync_connector(id, config, true) {
            eprintln!("[AMR Connectors] Failed to auto-sync {}: {}", id, e);
        }
    }
}
