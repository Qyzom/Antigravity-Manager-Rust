use super::AppState;
use crate::config::{AppConfig, RoutingStrategy};
use axum::{
    extract::{Path, State},
    http::{header, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

const MAX_ROUTING_RULES: usize = 64;
const MAX_RULE_PATTERN_LEN: usize = 256;

const ADMIN_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>AMR Web Admin</title>
<style>
  :root { color-scheme: dark; }
  body { margin: 0; font-family: Inter, system-ui, -apple-system, sans-serif; background: #09090b; color: #fafafa; }
  .wrap { max-width: 1080px; margin: 0 auto; padding: 24px; }
  .top { display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; margin-bottom: 20px; }
  .card { background: #18181b; border: 1px solid #27272a; border-radius: 8px; padding: 16px; margin-bottom: 16px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: 12px; margin-bottom: 16px; }
  .stat { font-size: 22px; font-weight: 700; color: #4ade80; }
  .lbl { font-size: 12px; color: #a1a1aa; margin-bottom: 4px; }
  input, select, textarea, button { background: #09090b; color: #fafafa; border: 1px solid #27272a; border-radius: 6px; padding: 8px 10px; font-size: 13px; }
  button { cursor: pointer; background: #27272a; font-weight: 600; }
  button.primary { background: #4ade80; color: #09090b; border-color: #4ade80; }
  table { width: 100%; border-collapse: collapse; font-size: 13px; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid #27272a; }
  th { color: #a1a1aa; font-weight: 600; }
  .badge { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 11px; font-weight: 700; background: #27272a; }
  .ok { color: #4ade80; } .warn { color: #fbbf24; } .err { color: #f87171; }
  .row { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
</style>
</head>
<body>
<div class="wrap">
  <div class="top">
    <div>
      <h2 style="margin:0">AMR Headless Web Admin</h2>
      <div class="lbl" id="ver">Connecting...</div>
    </div>
    <div class="row">
      <input id="apikey" type="password" placeholder="Master API Key (sk-amr-...)" style="min-width:260px" />
      <button class="primary" id="btn-refresh">Connect / Refresh</button>
    </div>
  </div>
  <div id="err" class="lbl err" style="margin-bottom:12px"></div>
  <div class="grid">
    <div class="card"><div class="lbl">Total Requests</div><div class="stat" id="reqs">0</div></div>
    <div class="card"><div class="lbl">Total Tokens</div><div class="stat" id="toks">0</div></div>
    <div class="card"><div class="lbl">Avg Latency</div><div class="stat" id="lat">0 ms</div></div>
    <div class="card"><div class="lbl">Active Accounts</div><div class="stat" id="accs">0</div></div>
  </div>
  <div class="card">
    <h3 style="margin-top:0">Gateway Settings</h3>
    <div class="row" style="margin-bottom:12px">
      <label class="lbl">requestType Mode:
        <select id="rtmode">
          <option value="agent">agent</option>
          <option value="standard">standard (1x)</option>
          <option value="none">none</option>
        </select>
      </label>
      <label class="lbl">Routing Strategy:
        <select id="rstrat">
          <option value="0">QuotaAware</option>
          <option value="1">RoundRobin</option>
          <option value="2">Failover</option>
        </select>
      </label>
      <label class="lbl"><input type="checkbox" id="failover429" /> Failover on 429</label>
    </div>
    <div class="lbl">Regex / Series Model Routing Rules (one per line: <code>pattern => target</code>)</div>
    <textarea id="rules" rows="4" style="width:100%;box-sizing:border-box;margin:6px 0 10px 0" placeholder="^claude-3-5-sonnet.* => claude-sonnet-4-6"></textarea>
    <button class="primary" id="btn-save">Save Settings</button>
  </div>
  <div class="card">
    <h3 style="margin-top:0">Accounts</h3>
    <table>
      <thead><tr><th>Account</th><th>Tier</th><th>Status</th><th>Claude</th><th>Gemini</th><th>Action</th></tr></thead>
      <tbody id="acctbody"></tbody>
    </table>
  </div>
</div>
<script>
const keyInput = document.getElementById('apikey');
keyInput.value = localStorage.getItem('amr_admin_key') || '';
document.getElementById('btn-refresh').addEventListener('click', loadStatus);
document.getElementById('btn-save').addEventListener('click', saveSettings);
function hdrs() {
  const k = keyInput.value.trim();
  localStorage.setItem('amr_admin_key', k);
  return { 'Authorization': 'Bearer ' + k, 'Content-Type': 'application/json' };
}
function cell(text, cls) {
  const td = document.createElement('td');
  if (cls) td.className = cls;
  td.textContent = String(text ?? '');
  return td;
}
async function loadStatus() {
  document.getElementById('err').textContent = '';
  try {
    const r = await fetch('/admin/api/status', { headers: hdrs() });
    if (!r.ok) throw new Error('HTTP ' + r.status + ': ' + await r.text());
    const d = await r.json();
    document.getElementById('ver').textContent = 'AMR v' + d.version + ' | Host ' + d.host + ':' + d.port;
    document.getElementById('reqs').textContent = d.stats.total_requests;
    document.getElementById('toks').textContent = d.stats.total_tokens;
    document.getElementById('lat').textContent = d.stats.avg_latency_ms + ' ms';
    document.getElementById('accs').textContent = d.accounts.filter(a => a.is_active).length + ' / ' + d.accounts.length;
    document.getElementById('rtmode').value = d.settings.request_type_mode;
    document.getElementById('rstrat').value = String(d.settings.routing_strategy_index);
    document.getElementById('failover429').checked = !!d.settings.failover_on_429;
    document.getElementById('rules').value = (d.settings.model_routing_rules || []).map(x => x[0] + ' => ' + x[1]).join('\n');
    const tb = document.getElementById('acctbody');
    tb.replaceChildren();
    for (const a of d.accounts) {
      const tr = document.createElement('tr');
      tr.appendChild(cell(a.name));
      const tdTier = document.createElement('td');
      const badge = document.createElement('span');
      badge.className = 'badge';
      badge.textContent = String(a.tier ?? '');
      tdTier.appendChild(badge);
      tr.appendChild(tdTier);
      tr.appendChild(cell(a.status, a.is_active ? 'ok' : 'err'));
      tr.appendChild(cell(String(a.claude_percent) + '%'));
      tr.appendChild(cell(String(a.gemini_percent) + '%'));
      const tdAct = document.createElement('td');
      const btn = document.createElement('button');
      btn.textContent = a.is_active ? 'Disable' : 'Enable';
      btn.addEventListener('click', () => toggleAcc(a.id));
      tdAct.appendChild(btn);
      tr.appendChild(tdAct);
      tb.appendChild(tr);
    }
  } catch (e) {
    document.getElementById('err').textContent = e.message;
  }
}
async function toggleAcc(id) {
  document.getElementById('err').textContent = '';
  const r = await fetch('/admin/api/accounts/' + encodeURIComponent(id) + '/toggle', { method: 'POST', headers: hdrs() });
  if (!r.ok) {
    const d = await r.json().catch(() => ({}));
    document.getElementById('err').textContent = d.error || ('HTTP ' + r.status);
    return;
  }
  loadStatus();
}
async function saveSettings() {
  document.getElementById('err').textContent = '';
  const rawLines = document.getElementById('rules').value.split('\n').map(l => l.trim()).filter(Boolean);
  const rules = [];
  for (const l of rawLines) {
    const parts = l.split('=>');
    if (parts.length !== 2 || !parts[0].trim() || !parts[1].trim()) {
      document.getElementById('err').textContent = 'Invalid routing rule (expected "pattern => target"): ' + l;
      return;
    }
    rules.push([parts[0].trim(), parts[1].trim()]);
  }
  const r = await fetch('/admin/api/settings', {
    method: 'POST',
    headers: hdrs(),
    body: JSON.stringify({
      request_type_mode: document.getElementById('rtmode').value,
      routing_strategy_index: Number(document.getElementById('rstrat').value),
      failover_on_429: document.getElementById('failover429').checked,
      model_routing_rules: rules
    })
  });
  if (!r.ok) {
    document.getElementById('err').textContent = 'Save failed: ' + await r.text();
    return;
  }
  loadStatus();
}
loadStatus();
</script>
</body>
</html>"##;

pub(super) async fn admin_page(State(state): State<AppState>) -> Response {
    if !state.config.read().web_admin_enabled {
        return (
            StatusCode::NOT_FOUND,
            "Headless Web Admin UI is disabled. Enable web_admin_enabled or pass --web-admin.",
        )
            .into_response();
    }
    let mut resp = Html(ADMIN_HTML).into_response();
    let hdrs = resp.headers_mut();
    hdrs.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'",
        ),
    );
    hdrs.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    hdrs.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("DENY"),
    );
    resp
}

pub(super) async fn admin_status(State(state): State<AppState>) -> Response {
    let cfg = state.config.read().clone();
    if !cfg.web_admin_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (total_requests, total_tokens, avg_latency_ms) = state.stats.get_metrics();
    let accounts: Vec<Value> = cfg
        .accounts
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "provider": a.provider,
                "tier": a.tier,
                "status": a.status,
                "is_active": a.is_active,
                "claude_percent": a.claude_percent,
                "gemini_percent": a.gemini_percent,
            })
        })
        .collect();

    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "host": cfg.host,
        "port": cfg.port,
        "stats": {
            "total_requests": total_requests,
            "total_tokens": total_tokens,
            "avg_latency_ms": avg_latency_ms,
        },
        "settings": {
            "request_type_mode": cfg.request_type_mode,
            "routing_strategy_index": cfg.routing_strategy.to_index(),
            "failover_on_429": cfg.failover_on_429,
            "model_routing_rules": cfg.model_routing_rules,
        },
        "accounts": accounts,
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
pub(super) struct AdminSettingsUpdate {
    pub request_type_mode: Option<String>,
    pub routing_strategy_index: Option<i32>,
    pub failover_on_429: Option<bool>,
    pub model_routing_rules: Option<Vec<(String, String)>>,
}

pub(super) async fn admin_update_settings(
    State(state): State<AppState>,
    Json(body): Json<AdminSettingsUpdate>,
) -> Response {
    if let Some(ref rules) = body.model_routing_rules {
        if rules.len() > MAX_ROUTING_RULES {
            return (
                StatusCode::BAD_REQUEST,
                format!("Too many routing rules (max {})", MAX_ROUTING_RULES),
            )
                .into_response();
        }
        for (pat, tgt) in rules {
            if pat.len() > MAX_RULE_PATTERN_LEN || tgt.len() > MAX_RULE_PATTERN_LEN {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("Rule pattern/target exceeds {} bytes", MAX_RULE_PATTERN_LEN),
                )
                    .into_response();
            }
            if let Err(e) = crate::proxy::router::validate_routing_pattern(pat) {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("Invalid routing pattern '{}': {}", pat, e),
                )
                    .into_response();
            }
        }
    }

    {
        let mut cfg = state.config.write();
        if !cfg.web_admin_enabled {
            return StatusCode::NOT_FOUND.into_response();
        }
        if let Some(rt) = body.request_type_mode {
            let norm = match rt.trim().to_ascii_lowercase().as_str() {
                "standard" => "standard",
                "none" => "none",
                _ => "agent",
            };
            cfg.request_type_mode = norm.to_string();
            crate::proxy::antigravity::set_request_type_mode(norm);
        }
        if let Some(idx) = body.routing_strategy_index {
            cfg.routing_strategy = RoutingStrategy::from_index(idx);
        }
        if let Some(f429) = body.failover_on_429 {
            cfg.failover_on_429 = f429;
        }
        if let Some(rules) = body.model_routing_rules {
            cfg.model_routing_rules = rules;
        }
    }

    AppConfig::save_async(&state.config).await;
    state
        .cfg_version
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Json(json!({"ok": true})).into_response()
}

pub(super) async fn admin_toggle_account(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let mut found = false;
    let mut now_active = false;
    {
        let mut cfg = state.config.write();
        if !cfg.web_admin_enabled {
            return StatusCode::NOT_FOUND.into_response();
        }
        if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == id) {
            acc.is_active = !acc.is_active;
            now_active = acc.is_active;
            acc.status = if acc.is_active {
                acc.error_message = None;
                "ACTIVE".to_string()
            } else {
                "DISABLED".to_string()
            };
            found = true;
        }
        if found {
            cfg.rebuild_models_from_accounts();
        }
    }
    if found {
        if now_active {
            state.balancer.reset_health(&id);
        }
        AppConfig::save_async(&state.config).await;
        state
            .cfg_version
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Json(json!({"ok": true})).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}
