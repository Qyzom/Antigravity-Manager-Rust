let DATA = null;
let CURRENT_TAB = 'dashboard';
let STAT_RANGE = 0;
let DIRTY = false;
let LAST_LOGS_VER = null;
let LAST_ACC_SIG = '';
let LAST_MODELS_SIG = '';
let STATUS_SEQ = 0;
let STATUS_ABORT = null;
let ADDING_ACCOUNT = false;
let ADD_FAIL_TIMER = null;
const ANIM_CACHE = new Map();
const SEG = {
  pStrat: 0, pCache: 1, pProt: 5, pConc: 0, pRt: 'agent', pMcpMax: 5, pReason: 'off',
  sRtMode: 'agent', sClaudeMax: 64000, sPlatform: 'AUTO',
  gActRef: 2, gPoolRef: 15, gJitter: 15, gLang: 'en', gQView: 'both',
  gNotifyThr: 20, gNotifyScope: 'active'
};

function animEnabled() {
  return !DATA || !DATA.settings || DATA.settings.animate_ui_numbers !== false;
}

function animateNumber(key, el, target, formatter) {
  if (!el) return;
  const numTarget = Number(target) || 0;
  const prev = ANIM_CACHE.get(key);
  if (prev === undefined || !animEnabled()) {
    if (prev && prev.timer) clearInterval(prev.timer);
    ANIM_CACHE.set(key, { val: numTarget, target: numTarget, timer: null });
    el.textContent = formatter(numTarget);
    return;
  }
  if (Math.abs(prev.target - numTarget) < 1e-6) {
    if (!prev.timer) el.textContent = formatter(numTarget);
    return;
  }
  if (prev.timer) clearInterval(prev.timer);
  const startVal = prev.val;
  let step = 0;
  const totalSteps = 7;
  const state = { val: startVal, target: numTarget, timer: null };
  state.timer = setInterval(() => {
    step += 1;
    if (step >= totalSteps) {
      clearInterval(state.timer);
      state.timer = null;
      state.val = numTarget;
      el.textContent = formatter(numTarget);
      return;
    }
    const t = step / totalSteps;
    const eased = 1 - (1 - t) * (1 - t);
    state.val = startVal + (numTarget - startVal) * eased;
    el.textContent = formatter(state.val);
  }, 55);
  ANIM_CACHE.set(key, state);
}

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
  if (DIRTY && !confirm('You have unsaved changes. Save language anyway?')) return;
  SEG.gLang = code;
  document.querySelectorAll('#langGrid .lang-btn').forEach(b => b.classList.toggle('active', b.dataset.lang === code));
  try {
    await apiPost('admin/api/settings', { language: code });
    setDirty(false);
    await loadStatus();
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

function showLoginView(expired) {
  document.getElementById('appView').classList.add('hidden');
  document.getElementById('loginView').classList.remove('hidden');
  document.getElementById('loginErr').textContent = expired ? 'Session expired. Please sign in again.' : '';
}

async function loadStatus() {
  const seq = ++STATUS_SEQ;
  if (STATUS_ABORT) STATUS_ABORT.abort();
  const ctl = new AbortController();
  STATUS_ABORT = ctl;
  let r;
  try {
    r = await fetch('admin/api/status?range=' + encodeURIComponent(STAT_RANGE), { signal: ctl.signal });
  } catch (err) {
    if (err && err.name === 'AbortError') return;
    if (!DATA) {
      document.getElementById('loginView').classList.remove('hidden');
      document.getElementById('loginErr').textContent = 'Could not reach the server. Check your connection and try again.';
    }
    return;
  } finally {
    if (STATUS_ABORT === ctl) STATUS_ABORT = null;
  }
  if (seq !== STATUS_SEQ) return;
  if (r.status === 401) {
    showLoginView(!!DATA);
    return;
  }
  if (!r.ok) return;
  const next = await r.json();
  if (seq !== STATUS_SEQ) return;
  // Never clobber unsaved edits when a poll response lands mid-edit.
  if (DIRTY && DATA) return;
  DATA = next;
  document.getElementById('loginErr').textContent = '';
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
  document.getElementById('dMem').textContent = DATA.memory;
  document.getElementById('dPort').textContent = 'ONLINE (' + DATA.port + ')';
  document.getElementById('dBaseSub').textContent = DATA.effective_base_url;

  const quotaMode = cfg.quota_view_mode || 'both';
  const quotaFormat = n => cfg.quota_show_hundredths ? Number(n).toFixed(2) : String(Math.round(Number(n)));
  const activeAccs = DATA.accounts.filter(a => a.is_active && a.raw_status !== 'ERROR');
  const clAvg = activeAccs.length ? (activeAccs.reduce((x, a) => x + a.claude_percent, 0) / activeAccs.length) : 0;
  const gmAvg = activeAccs.length ? (activeAccs.reduce((x, a) => x + a.gemini_percent, 0) / activeAccs.length) : 0;
  const clReset = DATA.nearest_resets.claude;
  const gmReset = DATA.nearest_resets.gemini;

  document.getElementById('dCl5hReset').textContent = '5h Reset: ' + clReset;
  document.getElementById('dCl5hLbl').className = 'q-lbl-' + pctClass(clAvg);
  animateNumber('dCl5hLbl', document.getElementById('dCl5hLbl'), clAvg, v => `5-Hour Rolling: ${quotaFormat(v)}% Available`);
  document.getElementById('dCl5hBar').className = 'prog ' + pctClass(clAvg);
  document.getElementById('dCl5hBar').firstElementChild.style.width = clAvg + '%';

  document.getElementById('dGm5hReset').textContent = '5h Reset: ' + gmReset;
  document.getElementById('dGm5hLbl').className = 'q-lbl-' + pctClass(gmAvg);
  animateNumber('dGm5hLbl', document.getElementById('dGm5hLbl'), gmAvg, v => `5-Hour Rolling: ${quotaFormat(v)}% Available`);
  document.getElementById('dGm5hBar').className = 'prog ' + pctClass(gmAvg);
  document.getElementById('dGm5hBar').firstElementChild.style.width = gmAvg + '%';

  for (const [prefix, field] of [['Cl', 'claude'], ['Gm', 'gemini']]) {
    const weekly = activeAccs.length ? (activeAccs.reduce((sum, a) => sum + a[field + '_weekly_percent'], 0) / activeAccs.length) : 0;
    document.getElementById('d' + prefix + '5hWindow').classList.toggle('hidden', quotaMode === 'weekly');
    document.getElementById('d' + prefix + '5hReset').classList.toggle('hidden', quotaMode === 'weekly');
    document.getElementById('d' + prefix + 'WeekWindow').classList.toggle('hidden', quotaMode === '5hour');
    const lblEl = document.getElementById('d' + prefix + 'WeekLbl');
    lblEl.className = 'q-lbl-' + pctClass(weekly);
    animateNumber('d' + prefix + 'WeekLbl', lblEl, weekly, v => `Weekly: ${quotaFormat(v)}% Available`);
    const bar = document.getElementById('d' + prefix + 'WeekBar');
    bar.className = 'prog ' + pctClass(weekly);
    bar.firstElementChild.style.width = weekly + '%';
    document.getElementById('d' + prefix + 'WeekReset').textContent = 'Resets ' + DATA.nearest_resets[field + '_weekly'];
  }

  animateNumber('dPoolBadge', document.getElementById('dPoolBadge'), activeAccs.length, v => `Account Pool: ${Math.round(v)} active`);
  document.getElementById('dNearCl').textContent = clReset;
  document.getElementById('dNearGm').textContent = gmReset;

  // Accounts (diffed to avoid wiping DOM needlessly and animate quota/cooldown numbers)
  animateNumber('accPoolHeader', document.getElementById('accPoolHeader'), activeAccs.length, v => `CONNECTED ACCOUNTS (POOL) — ${Math.round(v)} ACTIVE`);
  const accSig = JSON.stringify({
    qMode: quotaMode,
    hund: !!cfg.quota_show_hundredths,
    accs: DATA.accounts.map(a => [a.id, a.name, a.tier, a.status, a.is_active, a.error_message, a.proxy_url, a.claude_percent, a.claude_weekly_percent, a.gemini_percent, a.gemini_weekly_percent, a.claude_reset, a.gemini_reset])
  });
  if (accSig !== LAST_ACC_SIG) {
    LAST_ACC_SIG = accSig;
    document.getElementById('accList').innerHTML = DATA.accounts.length === 0
      ? '<div class="card" style="color:var(--dim)">No accounts connected yet. Click "Browser Login (OAuth)" or paste a token above.</div>'
      : DATA.accounts.map(a => {
        const badgeCls = a.raw_status === 'ACTIVE' && a.status === 'ACTIVE' ? 'ok' : (a.status === 'ERROR' ? 'err' : 'warn');
        return `
        <div class="card">
          <div class="between" style="margin-bottom:10px">
            <div class="row">
              <strong style="font-size:13px;color:#ffffff">${esc(a.name)}</strong>
              <span class="badge ${a.tier==='PRO PROMO'?'warn':(a.tier==='PRO'||a.tier==='PLUS'?'ok':'')}">${esc(a.tier)}</span>
              <span class="badge ${badgeCls}" id="accSt_${esc(a.id)}">${esc(a.status === 'QUOTA_RESERVE' ? 'QUOTA RESERVE' : a.status)}</span>
              ${a.proxy_url ? `<span class="badge warn">Proxy: ${esc(a.proxy_url)}</span>` : ''}
              ${a.error_message ? `<span style="color:var(--red);font-size:11px">${esc(a.error_message)}</span>` : ''}
            </div>
            <div class="row">
              <button class="btn sm primary" data-id="${encodeURIComponent(a.id)}" onclick="runBtn(this, '...', () => refreshAccount(decodeURIComponent(this.dataset.id)))">Update</button>
              <button class="btn sm" data-id="${encodeURIComponent(a.id)}" onclick="toggleAccount(decodeURIComponent(this.dataset.id))">${a.is_active?'Disable':'Enable'}</button>
              <button class="btn sm danger" data-id="${encodeURIComponent(a.id)}" onclick="deleteAccount(decodeURIComponent(this.dataset.id))">Delete</button>
            </div>
          </div>
          ${a.raw_status === 'ERROR' ? '' : [['Claude', 'claude'], ['Gemini', 'gemini']].map(([label, field]) =>
            [['5h', '', quotaMode !== 'weekly'], ['Weekly', '_weekly', quotaMode !== '5hour']].filter(([, , visible]) => visible).map(([window, suffix]) => {
              const pct = a[field + suffix + '_percent'];
              const reset = a[field + suffix + '_reset'];
              const qId = `accQ_${a.id}_${field}${suffix}`;
              return `<div style="margin-bottom:8px"><div class="between"><span id="${esc(qId)}" class="q-lbl-${pctClass(pct)}">${label} ${window}: ${quotaFormat(pct)}% Available</span><span style="font-size:10px;color:var(--dim)">Resets ${esc(reset)}</span></div><div class="prog ${pctClass(pct)}"><div style="width:${pct}%"></div></div></div>`;
            }).join('')).join('')}
        </div>`;
      }).join('');
    for (const a of DATA.accounts) {
      if (a.raw_status === 'ERROR') continue;
      if (a.cooldown_remaining_secs > 0) {
        const prefix = String(a.status).split(' ')[0];
        animateNumber('accSt_' + a.id, document.getElementById('accSt_' + a.id), a.cooldown_remaining_secs, v => `${prefix} (${Math.round(v)}s)`);
      }
      for (const [label, field] of [['Claude', 'claude'], ['Gemini', 'gemini']]) {
        for (const [window, suffix, vis] of [['5h', '', quotaMode !== 'weekly'], ['Weekly', '_weekly', quotaMode !== '5hour']]) {
          if (!vis) continue;
          const pct = a[field + suffix + '_percent'];
          const qId = `accQ_${a.id}_${field}${suffix}`;
          animateNumber(qId, document.getElementById(qId), pct, v => `${label} ${window}: ${quotaFormat(v)}% Available`);
        }
      }
    }
  }

  // Models & Proxy catalog toggles
  document.getElementById('mcpUrlDesc').textContent = 'URL: ' + DATA.effective_base_url + '/mcp';
  document.getElementById('mMcpEn').checked = !!cfg.mcp_enabled;
  document.getElementById('mGroupThink').checked = !!cfg.group_reasoning_clones;
  document.getElementById('mShowExp').checked = !!cfg.show_experimental_models;
  document.getElementById('mHideUnavail').checked = !!cfg.hide_unavailable_models;
  const modSig = JSON.stringify(DATA.models.map(m => [m.id, m.display_name, m.is_enabled, m.supports_thinking, m.availability_status, m.quota_percent, m.notice]));
  if (modSig !== LAST_MODELS_SIG) {
    LAST_MODELS_SIG = modSig;
    renderModels();
  }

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
  setSeg('pMcpMax', cfg.mcp_search_max_results || 5, false);
  setSeg('pReason', cfg.default_reasoning_mode || 'off', false);
  document.getElementById('pFail429').checked = !!cfg.failover_on_429;
  document.getElementById('pStdErr').checked = !!cfg.standardized_error_handling;
  document.getElementById('pBilling').checked = !!cfg.enable_billing_emulation;

  // Spoofing
  setSeg('sRtMode', cfg.request_type_mode || 'agent', false);
  setSeg('sClaudeMax', cfg.spoof_claude_max_tokens || 64000, false);
  setSeg('sPlatform', cfg.spoof_platform || 'AUTO', false);
  document.getElementById('sIdeVer').value = cfg.spoof_ide_version || cfg.default_hub_version || 'AUTO';
  document.getElementById('sHubCl').placeholder = cfg.default_hub_cl ? `Auto (${cfg.default_hub_cl})` : 'Auto';
  document.getElementById('sPromptPrefix').checked = cfg.spoof_prompt_prefix !== false;
  document.getElementById('sHubCl').value = cfg.spoof_hub_cl || '';
  document.getElementById('sCustomUa').value = cfg.spoof_custom_user_agent || '';
  document.getElementById('sDataOptIn').checked = !!cfg.spoof_datacollection_opt_in;
  document.getElementById('sTls').value = cfg.spoof_tls_profile || 'AUTO';
  document.getElementById('sArch').value = cfg.spoof_arch || 'AUTO';
  document.getElementById('sConc').value = cfg.max_concurrent_per_account;
  document.getElementById('sPacing').value = cfg.request_pacing_ms;
  document.getElementById('sCdSecs').value = cfg.cooldown_duration_secs;
  document.getElementById('sCdJitter').value = cfg.cooldown_jitter_percent ?? 15;
  document.getElementById('sLockProd').checked = !!cfg.lock_production_endpoints;
  document.getElementById('sCd429').checked = !!cfg.cooldown_on_429;
  document.getElementById('sRotFp').checked = !!cfg.auto_rotate_fp_on_limit;
  document.getElementById('sWafFold').checked = !!cfg.waf_429_fold_retry;
  document.getElementById('sSanitize').checked = !!cfg.spoof_sanitize_client_markers;
  document.getElementById('sStripBill').checked = cfg.spoof_strip_billing_markers !== false;
  document.getElementById('sSanContents').checked = cfg.spoof_sanitize_prompt_contents !== false;
  document.getElementById('sSanRepl').value = cfg.spoof_sanitizer_replacement || 'the IDE';
  document.getElementById('sSanCustom').value = cfg.spoof_custom_sanitizer_markers || '';
  document.getElementById('sFnv').checked = !!cfg.spoof_session_id_fnv;
  document.getElementById('sThinkSig').checked = !!cfg.spoof_thinking_signature;
  document.getElementById('sBeta').checked = !!cfg.spoof_anthropic_beta;
  document.getElementById('sThinkOff').checked = !!cfg.thinking_off_to_low;
  document.getElementById('sLabels').checked = cfg.spoof_inject_official_labels !== false;
  document.getElementById('sToolSchema').checked = cfg.spoof_sanitize_tool_schemas !== false;
  document.getElementById('sMaxImgs').value = cfg.spoof_max_images_per_request ?? 8;

  // Logs (diffed by logs_version & max_log_entries for instant rendering)
  const logCap = cfg.max_log_entries || 100;
  document.querySelectorAll('#logCapGroup .seg-btn').forEach(b => b.classList.toggle('active', b.dataset.val === String(logCap)));
  const logsVer = DATA.logs_version ?? DATA.logs.length;
  if (logsVer !== LAST_LOGS_VER) {
    LAST_LOGS_VER = logsVer;
    document.getElementById('logList').innerHTML = DATA.logs.map(l => `
      <div class="log-row" data-id="${encodeURIComponent(l.id)}" onclick="openLog(decodeURIComponent(this.dataset.id))">
        <div class="mono" style="color:var(--dim)">${esc(l.time)}</div>
        <div><strong>${esc(l.method)}</strong></div>
        <div class="mono ellip" style="color:var(--text-soft)">${esc(l.path)}</div>
        <div class="mono ellip" style="color:var(--muted)">${esc(l.model)}</div>
        <div style="font-weight:700;color:${l.status===200?'var(--green)':'var(--red)'}">${l.status===200?'200 OK':l.status}</div>
        <div style="color:var(--muted)">${l.tokens}</div>
        <div style="color:var(--dim)">${l.latency_ms}ms</div>
      </div>`).join('') || '<div style="color:var(--dim);padding:8px 0">No logs recorded yet</div>';
  }

  // Stats (stepped number animations)
  animateNumber('stReqs', document.getElementById('stReqs'), s.total_requests, v => Math.round(v).toLocaleString());
  animateNumber('stPrompt', document.getElementById('stPrompt'), s.prompt_tokens, v => Math.round(v).toLocaleString());
  animateNumber('stComp', document.getElementById('stComp'), s.completion_tokens, v => Math.round(v).toLocaleString());
  animateNumber('stThink', document.getElementById('stThink'), s.thinking_tokens, v => Math.round(v).toLocaleString());
  animateNumber('stTotTok', document.getElementById('stTotTok'), s.total_tokens, v => Math.round(v).toLocaleString());
  animateNumber('stAvgLat', document.getElementById('stAvgLat'), s.avg_latency_ms, v => Math.round(v) + ' ms');
  const succRate = s.total_requests > 0 ? (s.successful_requests / s.total_requests) * 100 : 0;
  const errRate = s.total_requests > 0 ? (s.error_requests / s.total_requests) * 100 : 0;
  animateNumber('stSucc', document.getElementById('stSucc'), succRate, v => v.toFixed(1) + '%');
  animateNumber('stSuccTop', document.getElementById('stSuccTop'), succRate, v => v.toFixed(1) + '%');
  animateNumber('stSucc2', document.getElementById('stSucc2'), succRate, v => `${v.toFixed(1)}% (${s.successful_requests.toLocaleString()})`);
  document.getElementById('stSuccBar').style.width = succRate.toFixed(1) + '%';
  animateNumber('stErr', document.getElementById('stErr'), s.error_requests, v => Math.round(v).toLocaleString());
  animateNumber('stErrPct', document.getElementById('stErrPct'), errRate, v => `${v.toFixed(1)}% (${s.error_requests})`);
  document.getElementById('stErrBar').style.width = errRate.toFixed(1) + '%';
  animateNumber('stMax', document.getElementById('stMax'), s.max_latency_ms, v => Math.round(v) + ' ms');

  const tokSum = s.prompt_tokens + s.completion_tokens + s.thinking_tokens;
  const pPct = tokSum > 0 ? Math.round((s.prompt_tokens / tokSum) * 100) : 0;
  const cPct = tokSum > 0 ? Math.round((s.completion_tokens / tokSum) * 100) : 0;
  const tPct = tokSum > 0 ? Math.max(0, 100 - pPct - cPct) : 0;
  animateNumber('stTokBadge', document.getElementById('stTokBadge'), s.total_tokens, v => Math.round(v).toLocaleString() + ' TOKENS');
  animateNumber('stPromptPct', document.getElementById('stPromptPct'), pPct, v => `${Math.round(v)}% (${s.prompt_tokens.toLocaleString()})`);
  document.getElementById('stPromptBar').style.width = pPct + '%';
  animateNumber('stCompPct', document.getElementById('stCompPct'), cPct, v => `${Math.round(v)}% (${s.completion_tokens.toLocaleString()})`);
  document.getElementById('stCompBar').style.width = cPct + '%';
  animateNumber('stThinkPct', document.getElementById('stThinkPct'), tPct, v => `${Math.round(v)}% (${s.thinking_tokens.toLocaleString()})`);
  document.getElementById('stThinkBar').style.width = tPct + '%';

  animateNumber('stMcpSummary', document.getElementById('stMcpSummary'), s.mcp_total, v => `${Math.round(v)} (${s.mcp_search} / ${s.mcp_fetch})`);
  animateNumber('stCatRef', document.getElementById('stCatRef'), s.catalog_refreshes || 0, v => String(Math.round(v)));
  animateNumber('stClPct', document.getElementById('stClPct'), s.claude_pct, v => Math.round(v) + '%');
  document.getElementById('stClBar').style.width = s.claude_pct + '%';
  animateNumber('stGmPct', document.getElementById('stGmPct'), s.gemini_pct, v => Math.round(v) + '%');
  document.getElementById('stGmBar').style.width = s.gemini_pct + '%';
  animateNumber('stCache', document.getElementById('stCache'), Number(s.cache_hit_rate), v => v.toFixed(1) + '%');
  animateNumber('stP50', document.getElementById('stP50'), s.p50_latency_ms, v => Math.round(v) + ' ms');
  animateNumber('stP95', document.getElementById('stP95'), s.p95_latency_ms, v => Math.round(v) + ' ms');
  animateNumber('stP99', document.getElementById('stP99'), s.p99_latency_ms, v => Math.round(v) + ' ms');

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
  document.getElementById('gAnimateNums').checked = cfg.animate_ui_numbers !== false;
  document.getElementById('gAutoQuotaReserve').checked = cfg.auto_quota_reserve_enabled !== false;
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
  const passEnv = !!DATA.admin_password_from_env;
  const passInput = document.getElementById('gAdminPass');
  if (passInput) {
    passInput.disabled = passEnv;
    passInput.value = '';
    passInput.placeholder = passEnv
      ? 'Set via AMR_ADMIN_PASSWORD'
      : (DATA.has_admin_password ? 'Change admin password' : 'Set admin password');
  }
  const passHint = document.getElementById('gAdminPassHint');
  if (passHint) {
    passHint.textContent = passEnv
      ? 'Managed by the AMR_ADMIN_PASSWORD environment variable'
      : 'Used to sign in to the Web Admin UI. Leave blank to keep the current password.';
  }
}

function renderModels() {
  if (!DATA) return;
  const q = (document.getElementById('modelSearch').value || '').toLowerCase();
  const list = DATA.models.filter(m => !q || m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q));
  const statusMeta = {
    disabled: ['Disabled', 'err'],
    unavailable: ['Unavailable', 'err'],
    exhausted: ['Exhausted', 'warn'],
    notice: ['Notice', 'warn']
  };
  document.getElementById('modelList').innerHTML = list.map(m => {
    const st = statusMeta[m.availability_status] || ((m.availability_status && m.availability_status !== 'available') ? [m.availability_status, 'warn'] : null);
    return `
    <div class="model-row">
      <div style="min-width:0;flex:1">
        <div class="row">
          <strong style="color:#ffffff;font-size:13px">${esc(m.display_name)}</strong>
          <span class="mono" style="color:var(--dim);font-size:11px">— ${esc(m.id)}</span>
          ${m.supports_thinking ? '<span class="badge">Thinking</span>' : ''}
          ${m.notice && m.notice.trim() ? '<span class="badge" title="' + esc(m.notice) + '" style="background:#1e3a8a33;border-color:#3b82f680;color:#60a5fa">Notice</span>' : ''}
          ${st ? `<span class="badge ${st[1]}">${esc(st[0])}</span>` : ''}
        </div>
        ${m.notice && m.notice.trim() ? `<div style="font-size:10px;color:#93c5fd;margin-top:2px">${esc(m.notice)}</div>` : ''}
      </div>
      <div class="row">
        <button class="btn sm primary" data-id="${encodeURIComponent(m.id)}" onclick="openDiagModal(decodeURIComponent(this.dataset.id))">Diagnostics</button>
        <label class="switch"><input type="checkbox" ${m.is_enabled?'checked':''} data-id="${encodeURIComponent(m.id)}" onchange="toggleModel(decodeURIComponent(this.dataset.id))" /><span class="slider"></span></label>
      </div>
    </div>`;
  }).join('') || '<div class="card" style="color:var(--dim)">No matching models</div>';
}

async function quickSaveToggle(patch) {
  try { await apiPost('admin/api/settings', patch); await loadStatus(); } catch (e) { alert(e.message); }
}
async function toggleAccount(id) { try { await apiPost('admin/api/accounts/' + encodeURIComponent(id) + '/toggle'); await loadStatus(); } catch (e) { alert(e.message); } }
async function refreshAccount(id) { try { const result = await apiPost('admin/api/accounts/' + encodeURIComponent(id) + '/refresh'); await loadStatus(); if (!result.ok) throw new Error('Account refresh failed'); } catch (e) { alert(e.message); } }
async function deleteAccount(id) { if (!confirm('Delete this account?')) return; try { await apiPost('admin/api/accounts/' + encodeURIComponent(id) + '/delete'); await loadStatus(); } catch (e) { alert(e.message); } }
async function refreshAllAccounts() { try { await apiPost('admin/api/accounts/refresh-all'); await loadStatus(); } catch (e) { alert(e.message); } }

async function openOAuthModal() {
  if (ADDING_ACCOUNT) return;
  try {
    const r = await apiPost('admin/api/oauth/start');
    document.getElementById('oauthUrlBox').value = r.auth_url;
    document.getElementById('oauthOpenLink').href = r.auth_url;
    document.getElementById('oauthCallbackInput').value = '';
    document.getElementById('oauthModal').classList.remove('hidden');
  } catch (e) { alert(e.message); }
}

function resetAddAccountBtn() {
  if (ADDING_ACCOUNT) return;
  if (ADD_FAIL_TIMER) { clearTimeout(ADD_FAIL_TIMER); ADD_FAIL_TIMER = null; }
  const btn = document.getElementById('btnAddToken');
  if (btn) {
    btn.className = 'btn primary';
    btn.textContent = 'Add Token';
    btn.disabled = false;
  }
}

async function addAccountByToken() {
  if (ADDING_ACCOUNT) return;
  const tokEl = document.getElementById('accNewToken');
  const proxEl = document.getElementById('accNewProxy');
  const oauthBtn = document.getElementById('btnBrowserOAuth');
  const addBtn = document.getElementById('btnAddToken');
  const token = (tokEl?.value || '').trim();
  if (!token) return;
  const proxyUrl = (proxEl?.value || '').trim();

  if (ADD_FAIL_TIMER) { clearTimeout(ADD_FAIL_TIMER); ADD_FAIL_TIMER = null; }
  ADDING_ACCOUNT = true;
  if (tokEl) tokEl.disabled = true;
  if (proxEl) proxEl.disabled = true;
  if (oauthBtn) oauthBtn.disabled = true;
  if (addBtn) {
    addBtn.disabled = true;
    addBtn.className = 'btn accent loading';
    addBtn.textContent = 'Adding...';
  }

  try {
    await apiPost('admin/api/accounts/add', { token, proxy_url: proxyUrl || null });
    if (tokEl) tokEl.value = '';
    if (proxEl) proxEl.value = '';
    if (addBtn) {
      addBtn.className = 'btn primary';
      addBtn.textContent = 'Add Token';
    }
    await loadStatus();
  } catch (_) {
    if (addBtn) {
      addBtn.className = 'btn danger';
      addBtn.textContent = 'Failed';
      ADD_FAIL_TIMER = setTimeout(() => {
        ADD_FAIL_TIMER = null;
        if (!ADDING_ACCOUNT) {
          addBtn.className = 'btn primary';
          addBtn.textContent = 'Add Token';
        }
      }, 3500);
    }
  } finally {
    ADDING_ACCOUNT = false;
    if (tokEl) tokEl.disabled = false;
    if (proxEl) proxEl.disabled = false;
    if (oauthBtn) oauthBtn.disabled = false;
    if (addBtn) addBtn.disabled = false;
  }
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
  const diagLabels = { available: 'Available', disabled: 'Disabled', unavailable: 'Unavailable', exhausted: 'Exhausted', notice: 'Notice' };
  const rawStatus = (m && m.availability_status) || 'available';
  st.textContent = diagLabels[rawStatus] || rawStatus;
  st.className = 'badge ' + (rawStatus === 'available' ? 'ok' : (rawStatus === 'exhausted' || rawStatus === 'notice' ? 'warn' : 'err'));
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
      mcp_search_max_results: Number(SEG.pMcpMax ?? 5),
      default_reasoning_mode: String(SEG.pReason || 'off'),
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
      spoof_hub_cl: document.getElementById('sHubCl').value.trim(),
      spoof_custom_user_agent: document.getElementById('sCustomUa').value.trim(),
      spoof_datacollection_opt_in: document.getElementById('sDataOptIn').checked,
      spoof_tls_profile: document.getElementById('sTls').value,
      spoof_arch: document.getElementById('sArch').value,
      max_concurrent_per_account: Number(document.getElementById('sConc').value),
      request_pacing_ms: Number(document.getElementById('sPacing').value),
      cooldown_duration_secs: Number(document.getElementById('sCdSecs').value),
      cooldown_jitter_percent: Number(document.getElementById('sCdJitter').value),
      spoof_claude_max_tokens: Number(SEG.sClaudeMax),
      lock_production_endpoints: document.getElementById('sLockProd').checked,
      cooldown_on_429: document.getElementById('sCd429').checked,
      auto_rotate_fp_on_limit: document.getElementById('sRotFp').checked,
      waf_429_fold_retry: document.getElementById('sWafFold').checked,
      spoof_sanitize_client_markers: document.getElementById('sSanitize').checked,
      spoof_strip_billing_markers: document.getElementById('sStripBill').checked,
      spoof_sanitize_prompt_contents: document.getElementById('sSanContents').checked,
      spoof_sanitizer_replacement: document.getElementById('sSanRepl').value.trim(),
      spoof_custom_sanitizer_markers: document.getElementById('sSanCustom').value.trim(),
      spoof_session_id_fnv: document.getElementById('sFnv').checked,
      spoof_prompt_prefix: document.getElementById('sPromptPrefix').checked,
      spoof_thinking_signature: document.getElementById('sThinkSig').checked,
      spoof_anthropic_beta: document.getElementById('sBeta').checked,
      thinking_off_to_low: document.getElementById('sThinkOff').checked,
      spoof_inject_official_labels: document.getElementById('sLabels').checked,
      spoof_sanitize_tool_schemas: document.getElementById('sToolSchema').checked,
      spoof_max_images_per_request: Number(document.getElementById('sMaxImgs').value ?? 8)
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
    const payload = {
      language: SEG.gLang,
      quota_view_mode: SEG.gQView,
      active_account_refresh_mins: Number(SEG.gActRef || 2),
      pool_account_refresh_mins: Number(SEG.gPoolRef || 15),
      cadence_jitter_percent: Number(SEG.gJitter ?? 15),
      quota_show_hundredths: document.getElementById('gHundredths').checked,
      hide_sidebar_brand: document.getElementById('gHideBrand').checked,
      animate_ui_numbers: document.getElementById('gAnimateNums').checked,
      auto_quota_reserve_enabled: document.getElementById('gAutoQuotaReserve').checked,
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
    };
    const newPassEl = document.getElementById('gAdminPass');
    const newPass = newPassEl ? newPassEl.value.trim() : '';
    if (newPass) payload.new_admin_password = newPass;
    await apiPost('admin/api/settings', payload);
    if (newPassEl) newPassEl.value = '';
    setDirty(false);
    await loadStatus();
  } catch (e) { alert(e.message); }
}

async function openLog(id) {
  const l = DATA?.logs?.find(x => x.id === id);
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
  document.getElementById('logModalReq').textContent = 'Loading...';
  document.getElementById('logModalResp').textContent = 'Loading...';
  document.getElementById('logModal').classList.remove('hidden');
  try {
    const r = await fetch('admin/api/logs/' + encodeURIComponent(id));
    if (r.status === 401) {
      closeModal('logModal');
      showLoginView(true);
      return;
    }
    if (r.ok) {
      const full = await r.json();
      document.getElementById('logModalReq').textContent = full.request_body || '(empty)';
      document.getElementById('logModalResp').textContent = full.response_body || '(empty)';
      return;
    }
  } catch (_) {}
  document.getElementById('logModalReq').textContent = '(unavailable)';
  document.getElementById('logModalResp').textContent = '(unavailable)';
}

async function setMaxLogs(n) {
  try { await apiPost('admin/api/settings', { max_log_entries: Number(n) }); await loadStatus(); } catch (e) { alert(e.message); }
}

async function clearLogs() { try { await apiPost('admin/api/logs/clear'); await loadStatus(); } catch (e) { alert(e.message); } }
async function resetStats() { try { await apiPost('admin/api/stats/reset'); await loadStatus(); } catch (e) { alert(e.message); } }
async function checkUpdates() {
  const btn = document.getElementById('btnCheckUpdates');
  const resetLabel = 'Check for Updates';
  btn.disabled = true;
  btn.textContent = 'Checking...';
  try {
    const r = await apiPost('admin/api/check-updates');
    if (r.has_update) {
      btn.textContent = 'Update available: ' + r.latest;
      setTimeout(() => { btn.textContent = resetLabel; }, 8000);
    } else {
      btn.textContent = r.current + ' (Latest)';
      setTimeout(() => { btn.textContent = resetLabel; }, 3000);
    }
  } catch (e) {
    btn.textContent = resetLabel;
    alert(e.message);
  } finally {
    btn.disabled = false;
  }
}

loadStatus();
setInterval(() => {
  if (document.visibilityState === 'visible' && DATA && !DIRTY && !document.getElementById('appView').classList.contains('hidden')) {
    loadStatus();
  }
}, 2500);
