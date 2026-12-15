let DATA = null;
let CURRENT_TAB = 'dashboard';
let STAT_RANGE = 0;
let DIRTY = false;
const SEG = {
  pStrat: 0, pCache: 1, pProt: 5, pConc: 0, pRt: 'agent',
  sRtMode: 'agent', sClaudeMax: 64000, sPlatform: 'AUTO',
  gActRef: 2, gPoolRef: 15, gJitter: 15, gLang: 'en', gQView: 'both',
  gNotifyThr: 20, gNotifyScope: 'active'
};

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
}

function setDirty(flag) {
  DIRTY = !!flag;
  for (const id of ['btnSaveProxy', 'btnSaveSpoofing', 'btnSaveSettings']) {
    const b = document.getElementById(id);
    if (b) b.style.outline = DIRTY ? '2px solid var(--amber)' : '';
  }
}

window.addEventListener('beforeunload', e => {
  if (DIRTY) {
    e.preventDefault();
    e.returnValue = '';
  }
});

document.addEventListener('input', e => {
  const sec = e.target.closest('#tab-proxy, #tab-spoofing, #tab-settings');
  if (sec && e.target.id !== 'modelSearch') setDirty(true);
});
document.addEventListener('change', e => {
  const sec = e.target.closest('#tab-proxy, #tab-spoofing, #tab-settings');
  if (!sec) return;
  if (e.target.closest('[onchange*="quickSaveToggle"]')) return;
  setDirty(true);
});

async function runBtn(btn, busyText, fn) {
  const orig = btn.textContent;
  btn.disabled = true;
  btn.textContent = busyText;
  try { await fn(); } finally { btn.disabled = false; btn.textContent = orig; }
}
async function copyText(txt) {
  try {
    if (navigator.clipboard) await navigator.clipboard.writeText(txt);
  } catch (_) {}
}
function closeModal(id) { document.getElementById(id).classList.add('hidden'); }

function setSeg(key, val, mark = true) {
  SEG[key] = val;
  const grp = document.getElementById(key + 'Group');
  if (grp) grp.querySelectorAll('.seg-btn').forEach(b => b.classList.toggle('active', b.dataset.val === String(val)));
  if (mark) setDirty(true);
}
async function setLang(code) {
  if (DIRTY && !confirm('You have unsaved changes. Save language and reload page anyway?')) return;
  SEG.gLang = code;
  document.querySelectorAll('#langGrid .lang-btn').forEach(b => b.classList.toggle('active', b.dataset.lang === code));
  try {
    await apiPost('admin/api/settings', { language: code });
    setDirty(false);
    location.reload();
  } catch (e) {
    alert(e.message);
  }
}
function setStatRange(r) {
  STAT_RANGE = r;
  document.querySelectorAll('#statRangeGroup .seg-btn').forEach(b => b.classList.toggle('active', b.dataset.val === String(r)));
  loadStatus();
}

document.querySelectorAll('.nav-btn').forEach(btn => {
  btn.addEventListener('click', () => {
    const nextTab = btn.dataset.tab;
    if (nextTab === CURRENT_TAB) return;
    if (DIRTY) {
      if (!confirm('You have unsaved changes on this page. Leave without saving?')) return;
      setDirty(false);
      renderAll();
    }
    CURRENT_TAB = nextTab;
    document.querySelectorAll('.nav-btn').forEach(b => b.classList.toggle('active', b === btn));
    document.querySelectorAll('.tab-sec').forEach(s => s.classList.toggle('hidden', s.id !== 'tab-' + CURRENT_TAB));
  });
});

document.getElementById('loginForm').addEventListener('submit', async e => {
  e.preventDefault();
  const error = document.getElementById('loginErr');
  const submit = e.currentTarget.querySelector('button[type="submit"]');
  error.textContent = '';
  if (submit) submit.disabled = true;
  try {
    const r = await fetch('admin/api/login', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ password: document.getElementById('loginPass').value })
    });
    if (!r.ok) {
      const d = await r.json().catch(() => ({}));
      error.textContent = d.error || 'Authentication failed';
      return;
    }
    document.getElementById('loginPass').value = '';
    await loadStatus();
  } catch (_) {
    error.textContent = 'Could not reach the server. Check your connection and try again.';
  } finally {
    if (submit) submit.disabled = false;
  }
});

async function logout() {
  if (DIRTY && !confirm('You have unsaved changes. Sign out anyway?')) return;
  setDirty(false);
  await fetch('admin/api/logout', { method: 'POST' });
  document.getElementById('appView').classList.add('hidden');
  document.getElementById('loginView').classList.remove('hidden');
}

async function apiPost(url, body = null) {
  const opts = { method: 'POST', headers: {} };
  if (body !== null) {
    opts.headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }
  const r = await fetch(url, opts);
  const d = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(d.error || ('HTTP ' + r.status));
  return d;
}

async function loadStatus() {
  let r;
  try {
    r = await fetch('admin/api/status?range=' + encodeURIComponent(STAT_RANGE));
  } catch (_) {
    if (!DATA) {
      document.getElementById('loginView').classList.remove('hidden');
      document.getElementById('loginErr').textContent = 'Could not reach the server. Check your connection and try again.';
    }
    return;
  }
  if (r.status === 401) {
    document.getElementById('appView').classList.add('hidden');
    document.getElementById('loginView').classList.remove('hidden');
    return;
  }
  if (!r.ok) return;
  DATA = await r.json();
  document.getElementById('loginView').classList.add('hidden');
  document.getElementById('appView').classList.remove('hidden');
  renderAll();
}

function pctClass(p) { return p > 50 ? 'ok' : p > 15 ? 'warn' : 'err'; }

function renderAll() {
  if (!DATA) return;
  const s = DATA.stats;
  const cfg = DATA.settings;
  document.getElementById('verBadge').textContent = 'v' + DATA.version;
  document.getElementById('sidebarBrand').classList.toggle('hidden', !!cfg.hide_sidebar_brand);
  document.getElementById('navLogs').classList.toggle('hidden', cfg.show_logs_tab === false);
  document.getElementById('navStats').classList.toggle('hidden', cfg.show_stats_tab === false);
  document.getElementById('dashMetricsGrid').classList.toggle('hidden', cfg.dash_show_metrics === false);
  document.getElementById('dashClaudeCard').classList.toggle('hidden', cfg.dash_show_claude_quota === false);
  document.getElementById('dashGeminiCard').classList.toggle('hidden', cfg.dash_show_gemini_quota === false);
  document.getElementById('dashNearestCard').classList.toggle('hidden', cfg.dash_show_nearest_reset === false);

  // Dashboard
  document.getElementById('dReqs').textContent = s.all_requests.toLocaleString();
  document.getElementById('dMem').textContent = DATA.memory;
  document.getElementById('dPort').textContent = 'ONLINE (' + DATA.port + ')';
  document.getElementById('dBaseSub').textContent = DATA.effective_base_url;

  const quotaMode = cfg.quota_view_mode || 'both';
  const quotaFormat = n => cfg.quota_show_hundredths ? Number(n).toFixed(2) : String(Math.round(Number(n)));
  const activeAccs = DATA.accounts.filter(a => a.is_active);
  const clAvg = activeAccs.length ? Math.round(activeAccs.reduce((x, a) => x + a.claude_percent, 0) / activeAccs.length) : 0;
  const gmAvg = activeAccs.length ? Math.round(activeAccs.reduce((x, a) => x + a.gemini_percent, 0) / activeAccs.length) : 0;
  const clReset = DATA.nearest_resets.claude;
  const gmReset = DATA.nearest_resets.gemini;

  document.getElementById('dCl5hReset').textContent = '5h Reset: ' + clReset;
  document.getElementById('dCl5hLbl').textContent = `5-Hour Rolling: ${quotaFormat(clAvg)}% Available`;
  document.getElementById('dCl5hLbl').className = 'q-lbl-' + pctClass(clAvg);
  document.getElementById('dCl5hBar').className = 'prog ' + pctClass(clAvg);
  document.getElementById('dCl5hBar').firstElementChild.style.width = clAvg + '%';

  document.getElementById('dGm5hReset').textContent = '5h Reset: ' + gmReset;
  document.getElementById('dGm5hLbl').textContent = `5-Hour Rolling: ${quotaFormat(gmAvg)}% Available`;
  document.getElementById('dGm5hLbl').className = 'q-lbl-' + pctClass(gmAvg);
  document.getElementById('dGm5hBar').className = 'prog ' + pctClass(gmAvg);
  document.getElementById('dGm5hBar').firstElementChild.style.width = gmAvg + '%';

  for (const [prefix, field] of [['Cl', 'claude'], ['Gm', 'gemini']]) {
    const weekly = activeAccs.length ? Math.round(activeAccs.reduce((sum, a) => sum + a[field + '_weekly_percent'], 0) / activeAccs.length) : 0;
    document.getElementById('d' + prefix + '5hWindow').classList.toggle('hidden', quotaMode === 'weekly');
    document.getElementById('d' + prefix + '5hReset').classList.toggle('hidden', quotaMode === 'weekly');
    document.getElementById('d' + prefix + 'WeekWindow').classList.toggle('hidden', quotaMode === '5hour');
    document.getElementById('d' + prefix + 'WeekLbl').textContent = `Weekly: ${quotaFormat(weekly)}% Available`;
    document.getElementById('d' + prefix + 'WeekLbl').className = 'q-lbl-' + pctClass(weekly);
    const bar = document.getElementById('d' + prefix + 'WeekBar');
    bar.className = 'prog ' + pctClass(weekly);
    bar.firstElementChild.style.width = weekly + '%';
    document.getElementById('d' + prefix + 'WeekReset').textContent = 'Resets ' + DATA.nearest_resets[field + '_weekly'];
  }

  document.getElementById('dPoolBadge').textContent = `Account Pool: ${activeAccs.length} active`;
  document.getElementById('dNearCl').textContent = clReset;
  document.getElementById('dNearGm').textContent = gmReset;

  // Accounts
  document.getElementById('accPoolHeader').textContent = `CONNECTED ACCOUNTS (POOL) — ${activeAccs.length} ACTIVE`;
  document.getElementById('accList').innerHTML = DATA.accounts.length === 0
    ? '<div class="card" style="color:var(--dim)">No accounts connected yet. Click "Browser Login (OAuth)" above.</div>'
    : DATA.accounts.map(a => `
      <div class="card">
        <div class="between" style="margin-bottom:10px">
          <div class="row">
            <strong style="font-size:13px;color:#ffffff">${esc(a.name)}</strong>
            <span class="badge ${a.tier==='PRO PROMO'?'warn':(a.tier==='PRO'||a.tier==='PLUS'?'ok':'')}">${esc(a.tier)}</span>
            <span class="badge ${a.status==='ACTIVE'?'ok':a.status==='ERROR'?'err':'warn'}">${esc(a.status)}</span>
            ${a.error_message ? `<span style="color:var(--red);font-size:11px">${esc(a.error_message)}</span>` : ''}
          </div>
          <div class="row">
            <button class="btn sm primary" data-id="${encodeURIComponent(a.id)}" onclick="runBtn(this, '...', () => refreshAccount(decodeURIComponent(this.dataset.id)))">Update</button>
            <button class="btn sm" data-id="${encodeURIComponent(a.id)}" onclick="toggleAccount(decodeURIComponent(this.dataset.id))">${a.is_active?'Disable':'Enable'}</button>
            <button class="btn sm danger" data-id="${encodeURIComponent(a.id)}" onclick="deleteAccount(decodeURIComponent(this.dataset.id))">Delete</button>
          </div>
        </div>
        ${[['Claude', 'claude'], ['Gemini', 'gemini']].map(([label, field]) =>
          [['5h', '', quotaMode !== 'weekly'], ['Weekly', '_weekly', quotaMode !== '5hour']].filter(([, , visible]) => visible).map(([window, suffix]) => {
            const pct = a[field + suffix + '_percent'];
            const reset = a[field + suffix + '_reset'];
            return `<div style="margin-bottom:8px"><div class="between"><span class="q-lbl-${pctClass(pct)}">${label} ${window}: ${quotaFormat(pct)}% Available</span><span style="font-size:10px;color:var(--dim)">Resets ${esc(reset)}</span></div><div class="prog ${pctClass(pct)}"><div style="width:${pct}%"></div></div></div>`;
          }).join('')).join('')}
      </div>`).join('');

  // Models & Proxy catalog toggles
  document.getElementById('mcpUrlDesc').textContent = 'URL: ' + DATA.effective_base_url + '/mcp';
  document.getElementById('mMcpEn').checked = !!cfg.mcp_enabled;
  document.getElementById('mGroupThink').checked = !!cfg.group_reasoning_clones;
  document.getElementById('mShowExp').checked = !!cfg.show_experimental_models;
  document.getElementById('mHideUnavail').checked = !!cfg.hide_unavailable_models;
  renderModels();

  // Proxy
  document.getElementById('pPort').value = DATA.port;
  document.getElementById('pHost').value = DATA.host;
  document.getElementById('pTimeout').value = cfg.request_timeout_secs;
  document.getElementById('pHeartbeat').value = cfg.heartbeat_interval_secs;
  document.getElementById('pBaseUrl').value = cfg.base_url || '';
  document.getElementById('pMasterKey').value = DATA.master_api_key || '';
  document.getElementById('pMasterKeyEnvBadge').classList.toggle('hidden', !DATA.master_key_from_env);
  document.getElementById('pRegenMasterBtn').classList.toggle('hidden', !!DATA.master_key_from_env);
  setSeg('pStrat', cfg.routing_strategy_index, false);
  setSeg('pCache', cfg.cache_affinity_mode_index, false);
  setSeg('pProt', cfg.quota_protection_threshold, false);
  setSeg('pConc', cfg.max_concurrent_per_account || 0, false);
  setSeg('pRt', cfg.request_type_mode || 'agent', false);
  document.getElementById('pFail429').checked = !!cfg.failover_on_429;
  document.getElementById('pStdErr').checked = !!cfg.standardized_error_handling;
  document.getElementById('pBilling').checked = !!cfg.enable_billing_emulation;

  // Spoofing
  setSeg('sRtMode', cfg.request_type_mode || 'agent', false);
  setSeg('sClaudeMax', cfg.spoof_claude_max_tokens || 64000, false);
  setSeg('sPlatform', cfg.spoof_platform || 'AUTO', false);
  document.getElementById('sIdeVer').value = cfg.spoof_ide_version || '2.38.0';
  document.getElementById('sTls').value = cfg.spoof_tls_profile || 'AUTO';
  document.getElementById('sArch').value = cfg.spoof_arch || 'AUTO';
  document.getElementById('sConc').value = cfg.max_concurrent_per_account;
  document.getElementById('sPacing').value = cfg.request_pacing_ms;
  document.getElementById('sCdSecs').value = cfg.cooldown_duration_secs;
  document.getElementById('sLockProd').checked = !!cfg.lock_production_endpoints;
  document.getElementById('sCd429').checked = !!cfg.cooldown_on_429;
  document.getElementById('sRotFp').checked = !!cfg.auto_rotate_fp_on_limit;
  document.getElementById('sWafFold').checked = !!cfg.waf_429_fold_retry;
  document.getElementById('sSanitize').checked = !!cfg.spoof_sanitize_client_markers;
  document.getElementById('sFnv').checked = !!cfg.spoof_session_id_fnv;
  document.getElementById('sThinkSig').checked = !!cfg.spoof_thinking_signature;
  document.getElementById('sBeta').checked = !!cfg.spoof_anthropic_beta;
  document.getElementById('sThinkOff').checked = !!cfg.thinking_off_to_low;

  // Logs
  document.getElementById('logList').innerHTML = DATA.logs.map((l, idx) => `
    <div class="log-row" onclick="openLog(${idx})">
      <div class="mono" style="color:var(--dim)">${esc(l.time)}</div>
      <div><strong>${esc(l.method)}</strong></div>
      <div class="mono ellip" style="color:var(--text-soft)">${esc(l.path)}</div>
      <div class="mono ellip" style="color:var(--muted)">${esc(l.model)}</div>
      <div style="font-weight:700;color:${l.status===200?'var(--green)':'var(--red)'}">${l.status===200?'200 OK':l.status}</div>
      <div style="color:var(--muted)">${l.tokens}</div>
      <div style="color:var(--dim)">${l.latency_ms}ms</div>
    </div>`).join('') || '<div style="color:var(--dim);padding:8px 0">No logs recorded yet</div>';

  // Stats
  document.getElementById('stPrompt').textContent = s.prompt_tokens.toLocaleString();
  document.getElementById('stComp').textContent = s.completion_tokens.toLocaleString();
  document.getElementById('stThink').textContent = s.thinking_tokens.toLocaleString();
  document.getElementById('stTotTok').textContent = s.total_tokens.toLocaleString();
  document.getElementById('stAvgLat').textContent = s.avg_latency_ms + ' ms';
  const succRate = s.total_requests > 0 ? (s.successful_requests / s.total_requests) * 100 : 0;
  const errRate = s.total_requests > 0 ? (s.error_requests / s.total_requests) * 100 : 0;
  document.getElementById('stSucc').textContent = succRate.toFixed(1) + '%';
  document.getElementById('stSuccTop').textContent = succRate.toFixed(1) + '%';
  document.getElementById('stSucc2').textContent = succRate.toFixed(1) + '%';
  document.getElementById('stSuccBar').style.width = succRate.toFixed(1) + '%';
  document.getElementById('stErr').textContent = s.error_requests.toLocaleString();
  document.getElementById('stErrPct').textContent = `${errRate.toFixed(1)}% (${s.error_requests})`;
  document.getElementById('stErrBar').style.width = errRate.toFixed(1) + '%';
  document.getElementById('stMax').textContent = s.max_latency_ms + ' ms';

  const tokSum = s.prompt_tokens + s.completion_tokens + s.thinking_tokens;
  const pPct = tokSum > 0 ? Math.round((s.prompt_tokens / tokSum) * 100) : 0;
  const cPct = tokSum > 0 ? Math.round((s.completion_tokens / tokSum) * 100) : 0;
  const tPct = tokSum > 0 ? Math.max(0, 100 - pPct - cPct) : 0;
  document.getElementById('stTokBadge').textContent = s.total_tokens.toLocaleString() + ' TOKENS';
  document.getElementById('stPromptPct').textContent = `${pPct}% (${s.prompt_tokens.toLocaleString()})`;
  document.getElementById('stPromptBar').style.width = pPct + '%';
  document.getElementById('stCompPct').textContent = `${cPct}% (${s.completion_tokens.toLocaleString()})`;
  document.getElementById('stCompBar').style.width = cPct + '%';
  document.getElementById('stThinkPct').textContent = `${tPct}% (${s.thinking_tokens.toLocaleString()})`;
  document.getElementById('stThinkBar').style.width = tPct + '%';

  document.getElementById('stMcpSummary').textContent = `${s.mcp_total} (${s.mcp_search} / ${s.mcp_fetch})`;
  document.getElementById('stClPct').textContent = s.claude_pct + '%';
  document.getElementById('stClBar').style.width = s.claude_pct + '%';
  document.getElementById('stGmPct').textContent = s.gemini_pct + '%';
  document.getElementById('stGmBar').style.width = s.gemini_pct + '%';
  document.getElementById('stCache').textContent = Number(s.cache_hit_rate).toFixed(1) + '%';
  document.getElementById('stP50').textContent = s.p50_latency_ms + ' ms';
  document.getElementById('stP95').textContent = s.p95_latency_ms + ' ms';
  document.getElementById('stP99').textContent = s.p99_latency_ms + ' ms';

  // Docs & API examples
  const b = DATA.effective_base_url;
  const k = DATA.master_api_key || 'sk-amr-...';
  document.getElementById('docBaseUrl').textContent = b;
  document.getElementById('docCurlOai').textContent =
`curl ${b}/v1/chat/completions \\
  -H "Authorization: Bearer ${k}" -H "Content-Type: application/json" \\
  -d '{"model":"claude-sonnet-4-6","stream":true,"messages":[{"role":"user","content":"Hello"}]}'

# Codex CLI Responses API:
curl ${b}/v1/responses -H "Authorization: Bearer ${k}" -H "Content-Type: application/json" \\
  -d '{"model":"claude-sonnet-4-6","input":"Explain this diff"}'`;
  document.getElementById('docCurlImg').textContent =
`curl ${b}/v1/images/generations \\
  -H "Authorization: Bearer ${k}" -H "Content-Type: application/json" \\
  -d '{"model":"gemini-3.1-flash-image","prompt":"minimalist dark server rack","size":"1024x1024","response_format":"b64_json"}'`;
  document.getElementById('docCurlCl').textContent =
`curl ${b}/v1/messages \\
  -H "x-api-key: ${k}" -H "anthropic-version: 2023-06-01" -H "Content-Type: application/json" \\
  -d '{"model":"claude-sonnet-4-6","max_tokens":1024,"messages":[{"role":"user","content":"Hello"}]}'`;
  document.getElementById('docCurlGm').textContent =
`# Gemini Native:
curl "${b}/v1beta/models/gemini-2.5-pro:generateContent" -H "x-goog-api-key: ${k}" -H "Content-Type: application/json" \\
  -d '{"contents":[{"parts":[{"text":"Hello"}]}]}'

# Audio STT:
curl ${b}/v1/audio/transcriptions -H "Authorization: Bearer ${k}" -F file=@audio.mp3 -F model=gemini-3.5-transcribe

# MCP Server (google_web_search, fetch_web_page):
curl ${b}/mcp -H "Authorization: Bearer ${k}" -H "Content-Type: application/json" \\
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'`;
  document.getElementById('docCurlMgmt').textContent =
`curl ${b}/api/v1/stats?range=0 -H "Authorization: Bearer ${k}"

GET    ${b}/api/v1/health                  # Public health probe
GET    ${b}/api/v1/stats?range=0           # Range stats (0=Today, 1=7D, 2=30D, 3=All)
GET    ${b}/api/v1/accounts                # List accounts, tiers & quotas
POST   ${b}/api/v1/accounts/{id}/toggle    # Enable / disable account
POST   ${b}/api/v1/accounts/{id}/refresh   # Sync quota & models
DELETE ${b}/api/v1/accounts/{id}           # Delete account
GET    ${b}/api/v1/models                  # Model catalog
POST   ${b}/api/v1/models/{id}/toggle      # Enable / disable model
POST   ${b}/api/v1/models/{id}/diagnose    # Live model diagnostic
GET    ${b}/api/v1/logs                    # Recent traffic logs
DELETE ${b}/api/v1/logs                    # Clear logs
GET    ${b}/api/v1/settings                # Read settings
PATCH  ${b}/api/v1/settings                # Update settings JSON`;

  // Settings
  setSeg('gActRef', cfg.active_account_refresh_mins || 2, false);
  setSeg('gPoolRef', cfg.pool_account_refresh_mins || 15, false);
  setSeg('gJitter', cfg.cadence_jitter_percent ?? 15, false);
  SEG.gLang = cfg.language || 'en';
  document.querySelectorAll('#langGrid .lang-btn').forEach(btn => btn.classList.toggle('active', btn.dataset.lang === SEG.gLang));
  setSeg('gQView', cfg.quota_view_mode || 'both', false);
  document.getElementById('gHundredths').checked = !!cfg.quota_show_hundredths;
  document.getElementById('gHideBrand').checked = !!cfg.hide_sidebar_brand;
  document.getElementById('gShowLogs').checked = cfg.show_logs_tab !== false;
  document.getElementById('gShowStats').checked = cfg.show_stats_tab !== false;
  document.getElementById('gNotifyUpd').checked = cfg.notify_on_updates !== false;
  document.getElementById('gNotifyErr').checked = cfg.notify_on_errors !== false;
  document.getElementById('gNotifyLowQ').checked = !!cfg.notify_on_low_quota;
  setSeg('gNotifyThr', cfg.notify_quota_threshold || 20, false);
  setSeg('gNotifyScope', cfg.notify_quota_scope || 'active', false);
  document.getElementById('gDashMetrics').checked = cfg.dash_show_metrics !== false;
  document.getElementById('gDashClaude').checked = cfg.dash_show_claude_quota !== false;
  document.getElementById('gDashGemini').checked = cfg.dash_show_gemini_quota !== false;
  document.getElementById('gDashNearest').checked = cfg.dash_show_nearest_reset !== false;
  document.getElementById('gLogWebAdmin').checked = !!cfg.log_web_admin_requests;
}

function renderModels() {
  if (!DATA) return;
  const q = (document.getElementById('modelSearch').value || '').toLowerCase();
  const list = DATA.models.filter(m => !q || m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q));
  document.getElementById('modelList').innerHTML = list.map(m => `
    <div class="model-row">
      <div class="row" style="min-width:0;flex:1">
        <strong style="color:#ffffff;font-size:13px">${esc(m.display_name)}</strong>
        <span class="mono" style="color:var(--dim);font-size:11px">— ${esc(m.id)}</span>
        ${m.supports_thinking ? '<span class="badge">Thinking</span>' : ''}
        ${m.notice && m.notice.trim() ? '<span class="badge" style="background:#1e3a8a33;border-color:#3b82f680;color:#60a5fa">Notice</span>' : ''}
        ${m.availability_status !== 'available' ? '<span class="badge err">Disabled</span>' : ''}
      </div>
      <div class="row">
        <button class="btn sm primary" data-id="${encodeURIComponent(m.id)}" onclick="openDiagModal(decodeURIComponent(this.dataset.id))">Diagnostics</button>
        <label class="switch"><input type="checkbox" ${m.is_enabled?'checked':''} data-id="${encodeURIComponent(m.id)}" onchange="toggleModel(decodeURIComponent(this.dataset.id))" /><span class="slider"></span></label>
      </div>
    </div>`).join('') || '<div class="card" style="color:var(--dim)">No matching models</div>';
}

async function quickSaveToggle(patch) {
  try { await apiPost('admin/api/settings', patch); await loadStatus(); } catch (e) { alert(e.message); }
}
async function toggleAccount(id) { try { await apiPost('admin/api/accounts/' + encodeURIComponent(id) + '/toggle'); await loadStatus(); } catch (e) { alert(e.message); } }
async function refreshAccount(id) { try { const result = await apiPost('admin/api/accounts/' + encodeURIComponent(id) + '/refresh'); await loadStatus(); if (!result.ok) throw new Error('Account refresh failed'); } catch (e) { alert(e.message); } }
async function deleteAccount(id) { if (!confirm('Delete this account?')) return; try { await apiPost('admin/api/accounts/' + encodeURIComponent(id) + '/delete'); await loadStatus(); } catch (e) { alert(e.message); } }
async function refreshAllAccounts() { try { await apiPost('admin/api/accounts/refresh-all'); await loadStatus(); } catch (e) { alert(e.message); } }

async function openOAuthModal() {
  try {
    const r = await apiPost('admin/api/oauth/start');
    document.getElementById('oauthUrlBox').value = r.auth_url;
    document.getElementById('oauthOpenLink').href = r.auth_url;
    document.getElementById('oauthCallbackInput').value = '';
    document.getElementById('oauthModal').classList.remove('hidden');
  } catch (e) { alert(e.message); }
}
async function completeOAuth() {
  const cb = document.getElementById('oauthCallbackInput').value.trim();
  if (!cb) { alert('Paste callback URL first'); return; }
  try {
    await apiPost('admin/api/oauth/complete', { callback_url: cb });
    closeModal('oauthModal');
    await loadStatus();
  } catch (e) { alert(e.message); }
}

async function toggleModel(id) { try { await apiPost('admin/api/models/' + encodeURIComponent(id) + '/toggle'); await loadStatus(); } catch (e) { alert(e.message); } }
let CURRENT_DIAG_ID = '';
function openDiagModal(id) {
  CURRENT_DIAG_ID = id;
  const m = (DATA && DATA.models || []).find(x => x.id === id);
  document.getElementById('diagTitle').textContent = 'Diagnostics: ' + (m ? m.display_name : id);
  document.getElementById('diagModelId').textContent = id;
  document.getElementById('diagThinkBadge').classList.toggle('hidden', !(m && m.supports_thinking));
  const st = document.getElementById('diagStatusBadge');
  if (m && m.availability_status !== 'available') {
    st.textContent = 'Disabled';
    st.className = 'badge err';
  } else {
    st.textContent = 'Available';
    st.className = 'badge ok';
  }
  const nb = document.getElementById('diagNoticeBox');
  if (m && m.notice && m.notice.trim()) {
    nb.innerHTML = '<div style="font-weight:700;color:#60a5fa;margin-bottom:2px">Notice</div><div>' + esc(m.notice) + '</div>';
    nb.classList.remove('hidden');
  } else {
    nb.classList.add('hidden');
  }
  document.getElementById('diagBreakdown').textContent =
    (m && m.accounts_breakdown && m.accounts_breakdown.trim()) ? m.accounts_breakdown : 'No accounts currently provide this model.';
  document.getElementById('diagLatency').textContent = '—';
  document.getElementById('diagResultText').textContent = 'Ready for diagnostics';
  document.getElementById('diagResultText').style.color = '#ffffff';
  document.getElementById('diagModal').classList.remove('hidden');
}
async function runModalDiag() {
  if (!CURRENT_DIAG_ID) return;
  const btn = document.getElementById('diagRunBtn');
  btn.disabled = true;
  btn.textContent = 'Testing...';
  document.getElementById('diagResultText').textContent = 'Running live diagnostic check...';
  try {
    const r = await apiPost('admin/api/models/' + encodeURIComponent(CURRENT_DIAG_ID) + '/diagnose');
    document.getElementById('diagLatency').textContent = r.latency_ms + ' ms';
    const resEl = document.getElementById('diagResultText');
    resEl.textContent = `HTTP ${r.status}: ${r.message}`;
    resEl.style.color = r.status === 200 ? 'var(--green)' : 'var(--red)';
  } catch (e) {
    const resEl = document.getElementById('diagResultText');
    resEl.textContent = e.message;
    resEl.style.color = 'var(--red)';
  } finally {
    btn.disabled = false;
    btn.textContent = 'Run Diagnostic Check';
  }
}

function toggleMasterKey() {
  const el = document.getElementById('pMasterKey');
  el.type = el.type === 'password' ? 'text' : 'password';
}
async function regenMasterKey() {
  if (!confirm('Regenerate Master API Key? Existing clients will need the new key.')) return;
  try { await apiPost('admin/api/settings', { regenerate_master_key: true }); await loadStatus(); } catch (e) { alert(e.message); }
}

async function saveProxySettings() {
  try {
    await apiPost('admin/api/settings', {
      base_url: document.getElementById('pBaseUrl').value.trim(),
      routing_strategy_index: Number(SEG.pStrat),
      cache_affinity_mode_index: Number(SEG.pCache),
      request_timeout_secs: Number(document.getElementById('pTimeout').value),
      heartbeat_interval_secs: Number(document.getElementById('pHeartbeat').value),
      quota_protection_threshold: Number(SEG.pProt),
      max_concurrent_per_account: Number(SEG.pConc ?? 0),
      request_type_mode: String(SEG.pRt || 'agent'),
      failover_on_429: document.getElementById('pFail429').checked,
      standardized_error_handling: document.getElementById('pStdErr').checked,
      enable_billing_emulation: document.getElementById('pBilling').checked
    });
    setDirty(false);
    await loadStatus();
  } catch (e) { alert(e.message); }
}

async function saveSpoofingSettings() {
  try {
    await apiPost('admin/api/settings', {
      request_type_mode: String(SEG.sRtMode),
      spoof_platform: String(SEG.sPlatform),
      spoof_ide_version: document.getElementById('sIdeVer').value.trim(),
      spoof_tls_profile: document.getElementById('sTls').value,
      spoof_arch: document.getElementById('sArch').value,
      max_concurrent_per_account: Number(document.getElementById('sConc').value),
      request_pacing_ms: Number(document.getElementById('sPacing').value),
      cooldown_duration_secs: Number(document.getElementById('sCdSecs').value),
      spoof_claude_max_tokens: Number(SEG.sClaudeMax),
      lock_production_endpoints: document.getElementById('sLockProd').checked,
      cooldown_on_429: document.getElementById('sCd429').checked,
      auto_rotate_fp_on_limit: document.getElementById('sRotFp').checked,
      waf_429_fold_retry: document.getElementById('sWafFold').checked,
      spoof_sanitize_client_markers: document.getElementById('sSanitize').checked,
      spoof_session_id_fnv: document.getElementById('sFnv').checked,
      spoof_thinking_signature: document.getElementById('sThinkSig').checked,
      spoof_anthropic_beta: document.getElementById('sBeta').checked,
      thinking_off_to_low: document.getElementById('sThinkOff').checked
    });
    setDirty(false);
    await loadStatus();
  } catch (e) { alert(e.message); }
}
async function resetSpoofing() {
  try { await apiPost('admin/api/settings', { reset_spoofing_defaults: true }); setDirty(false); await loadStatus(); } catch (e) { alert(e.message); }
}

async function saveGeneralSettings() {
  try {
    await apiPost('admin/api/settings', {
      language: SEG.gLang,
      quota_view_mode: SEG.gQView,
      active_account_refresh_mins: Number(SEG.gActRef || 2),
      pool_account_refresh_mins: Number(SEG.gPoolRef || 15),
      cadence_jitter_percent: Number(SEG.gJitter ?? 15),
      quota_show_hundredths: document.getElementById('gHundredths').checked,
      hide_sidebar_brand: document.getElementById('gHideBrand').checked,
      show_logs_tab: document.getElementById('gShowLogs').checked,
      show_stats_tab: document.getElementById('gShowStats').checked,
      notify_on_updates: document.getElementById('gNotifyUpd').checked,
      notify_on_errors: document.getElementById('gNotifyErr').checked,
      notify_on_low_quota: document.getElementById('gNotifyLowQ').checked,
      notify_quota_threshold: Number(SEG.gNotifyThr || 20),
      notify_quota_scope: String(SEG.gNotifyScope || 'active'),
      dash_show_metrics: document.getElementById('gDashMetrics').checked,
      dash_show_claude_quota: document.getElementById('gDashClaude').checked,
      dash_show_gemini_quota: document.getElementById('gDashGemini').checked,
      dash_show_nearest_reset: document.getElementById('gDashNearest').checked,
      log_web_admin_requests: document.getElementById('gLogWebAdmin').checked
    });
    setDirty(false);
    await loadStatus();
  } catch (e) { alert(e.message); }
}

function openLog(idx) {
  const l = DATA?.logs?.[idx];
  if (!l) return;
  document.getElementById('logModalTitle').textContent = `${l.method} ${l.path} (${l.status})`;
  document.getElementById('logModalMeta').textContent = `Model: ${l.model} | Account: ${l.account} | Tokens: ${l.tokens} | Latency: ${l.latency_ms} ms`;
  const errWrap = document.getElementById('logModalErrWrap');
  if (l.error_message) {
    errWrap.classList.remove('hidden');
    document.getElementById('logModalErr').textContent = l.error_message;
  } else {
    errWrap.classList.add('hidden');
  }
  document.getElementById('logModalReq').textContent = l.request_body || '(empty)';
  document.getElementById('logModalResp').textContent = l.response_body || '(empty)';
  document.getElementById('logModal').classList.remove('hidden');
}

async function clearLogs() { try { await apiPost('admin/api/logs/clear'); await loadStatus(); } catch (e) { alert(e.message); } }
async function resetStats() { try { await apiPost('admin/api/stats/reset'); await loadStatus(); } catch (e) { alert(e.message); } }
async function checkUpdates() {
  const btn = document.getElementById('btnCheckUpdates');
  btn.disabled = true;
  btn.textContent = 'Checking...';
  try {
    const r = await apiPost('admin/api/check-updates');
    if (r.has_update) {
      btn.textContent = 'Update available: ' + r.latest;
    } else {
      btn.textContent = r.current + ' (Latest)';
      setTimeout(() => { btn.textContent = 'Check for Updates'; }, 3000);
    }
  } catch (e) {
    btn.textContent = 'Check for Updates';
    alert(e.message);
  } finally {
    btn.disabled = false;
  }
}

loadStatus();
