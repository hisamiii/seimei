// The Usage tab: harness picker, pool-grouped quota, unified sessions, API-equivalent yield, and cache telemetry.
import { $, h, svg, svgEl, ICON } from './dom.js';
import { S, hooks, brand, clock, fmtPct, fmtUsd as usd, harnessItems, harnessLabel, getJSON, home, wearShape } from './core.js';
import { segmented } from './ui.js';
import { nav } from './drawer.js';

const page = $('usage');
const STALE_SEC = 15 * 60, SESSION_LIMIT = 5, PICK_KEY = 'seimei.usage-harness';
export const tone = (u) => (u >= 0.9 ? 'bad' : u >= 0.8 ? 'warn' : 'ok');

const tok = (n) => {
  const v = Number(n || 0);
  if (v >= 1e9) return `${(v / 1e9).toFixed(v >= 1e10 ? 1 : 2).replace(/\.?0+$/, '')}B`;
  if (v >= 1e6) return `${(v / 1e6).toFixed(v >= 1e8 ? 0 : 1).replace(/\.0$/, '')}M`;
  if (v >= 1e3) return `${Math.round(v / 1e3)}k`;
  return `${Math.round(v)}`;
};
function fmtDur(sec) {
  const s = Math.max(0, Number(sec || 0));
  if (s < 60) return `${Math.max(1, Math.round(s))}s`;
  const mins = Math.round(s / 60);
  if (mins < 60) return `${mins}m`;
  const hrs = Math.floor(mins / 60), remM = mins % 60;
  if (hrs < 48) return remM && hrs < 12 ? `${hrs}h ${remM}m` : `${hrs}h`;
  const days = Math.floor(hrs / 24), remH = hrs % 24;
  return remH ? `${days}d ${remH}h` : `${days}d`;
}
function resetClock(t) {
  const d = new Date(t * 1000), now = new Date();
  if (d.toDateString() === now.toDateString()) return clock(t);
  const days = Math.abs((d.getTime() - now.getTime()) / 86400000);
  if (days > 6) return `${d.toLocaleDateString([], { month: 'short', day: 'numeric' })}, ${clock(t)}`;
  return `${d.toLocaleDateString([], { weekday: 'short' })} ${clock(t)}`;
}
export function primaryUsageWindow(u) {
  if (!u) return null;
  if (u.windows?.five_hour) return u.windows.five_hour;
  const pools = u.pools || [];
  const p = pools.find((x) => x.primary) || pools[0];
  if (p?.windows?.length) return p.windows[0];
  const vals = Object.values(u.windows || {}).filter((w) => w && typeof w.utilization === 'number');
  if (vals.length) return vals.sort((a, b) => b.utilization - a.utilization)[0];
  return (u.accounts || []).flatMap((a) => a.windows || []).find((w) => w && typeof w.utilization === 'number') || null;
}
const sinceDayLabel = (ts) => (ts ? `Since ${resetClock(ts)}` : 'Since midnight');
const sinceDateLabel = (ts) => (ts ? `Since ${new Date(ts * 1000).toLocaleDateString([], { month: 'short', day: 'numeric' })}` : '');
const iconSvg = (path, size, cls) => { const s = svg(path, size); if (cls) s.classList.add(cls); return s; };
function seimeiGlyph() {
  return svgEl('svg', { width: 20, height: 20, viewBox: '24 24 60 60', fill: 'currentColor', 'aria-hidden': 'true' },
    svgEl('path', { 'fill-rule': 'evenodd', d: 'M52.54,26.98L51.22,28.61 47.00,41.61 54.00,41.61 47.00,41.61 46.74,42.41 47.98,44.11 53.97,42.78 57.88,54.67 63.84,50.34 56.78,28.61 54.00,26.59ZM26.77,45.77L25.04,48.43 26.24,50.79 38.70,59.57 41.48,53.90 40.32,52.45 55.22,51.19 53.73,46.41 52.49,45.51 27.96,45.51ZM35.13,79.95L37.91,81.96 51.90,71.76 47.62,68.05 45.55,68.53 49.87,55.23 48.57,53.91 42.71,54.81 35.00,78.74ZM81.76,46.07L80.04,45.51 64.23,46.83 65.72,51.62 67.68,52.45 82.82,47.53ZM82.40,50.15L82.82,47.53 67.48,52.51 56.10,61.51 61.21,65.46 81.76,50.79ZM69.49,81.90L73.01,79.05 68.39,64.34 66.39,63.69 62.11,67.49 62.45,68.53 51.49,60.48 48.00,66.03 68.38,81.41Z' }));
}

let todayData = null, costData = null, refreshing = false;
const loadedAt = { usage: 0, today: 0, cost: 0 };
const ui = { harness: '', scope: 'day', cacheScope: 'day', openSession: null, openPeriods: new Set(), openPools: new Set(), openCache: new Set(), showAllSessions: false };
try { const saved = localStorage.getItem(PICK_KEY); if (saved && saved !== 'all') ui.harness = saved; } catch {}

function harnessMap() {
  const out = new Map();
  const sources = [S.usage?.by_harness, todayData?.by_harness, costData?.by_harness, todayData?.harnesses];
  const titleFor = (k) => {
    const clean = String(k).replace(/^acp:/, '');
    if (S.harnesses?.[clean]?.label) return S.harnesses[clean].label;
    for (const src of sources) if (src?.[k]?.title) return src[k].title;
    return harnessLabel(clean);
  };
  const present = (k) => sources.some((src) => src && Object.prototype.hasOwnProperty.call(src, k));
  for (const item of harnessItems()) if (present(item.id) && !out.has(item.id)) out.set(item.id, item.label || titleFor(item.id));
  for (const ord of [S.usage?.order, todayData?.order, costData?.order]) {
    for (const k of ord || []) {
      const clean = String(k).replace(/^acp:/, '');
      if ((present(k) || present(clean)) && !out.has(clean)) out.set(clean, titleFor(k));
    }
  }
  for (const src of sources) for (const [k, v] of Object.entries(src || {})) {
    const clean = String(k).replace(/^acp:/, '');
    if (!out.has(clean)) out.set(clean, v.title || titleFor(clean));
  }
  if (costData?.harness && costData.all?.messages) {
    const clean = String(costData.harness).replace(/^acp:/, '');
    if (!out.has(clean)) out.set(clean, titleFor(clean));
  }
  return out;
}
function activeHarness(list = harnessMap()) {
  if (ui.harness && list.has(ui.harness)) return ui.harness;
  if (S.usage?.harness && list.has(S.usage.harness)) return S.usage.harness;
  return list.keys().next().value || '';
}
const weekLabelFor = (k) => todayData?.by_harness?.[k]?.week_label || costData?.by_harness?.[k]?.week_label || S.usage?.by_harness?.[k]?.week_label || '7 days';
const getCostFor = (k) => (costData ? (costData.by_harness?.[k] || (costData.harness === k ? costData : null)) : null);
function sessionsFor(hkey, scope) {
  const bh = todayData?.by_harness?.[hkey];
  if (bh) return (scope === 'week' ? bh.week : bh.day) || [];
  return scope === 'day' && todayData?.sessions ? todayData.sessions.filter((r) => r.harness === hkey) : [];
}
async function fetchCached(key, url, force, accept) {
  if (!force && Date.now() - loadedAt[key] < 15000) return;
  loadedAt[key] = Date.now();
  const r = await getJSON(url);
  if (r) accept(r);
}
const loadUsage = (f = false) => fetchCached('usage', f ? 'api/usage?refresh=1' : 'api/usage', f, (r) => { if (r.type === 'usage') setUsage(r); });
const loadToday = (f = false) => fetchCached('today', 'api/usage/today', f, (r) => { if (r.type !== 'usage_today') return; todayData = r; if (S.tab === 'usage') renderAll(); });
const loadCost = (f = false) => fetchCached('cost', 'api/cost', f, (r) => { if (!r.all) return; costData = r; if (S.tab === 'usage') renderAll(); });
async function refreshAll() {
  if (refreshing) return;
  refreshing = true;
  renderQuota(activeHarness());
  await Promise.all([loadUsage(true), loadToday(true), loadCost(true)]);
  refreshing = false;
  if (S.tab === 'usage') renderAll();
}
export function setUsage(u) {
  S.usage = u;
  hooks.chrome();
  if (S.tab === 'usage') renderAll();
}

let secs = null;
function ensureSections() {
  if (secs && secs.picker.isConnected) return secs;
  const sec = (label) => h('section', { class: 'usec', 'aria-label': label });
  const picker = h('div', { class: 'hsel', role: 'radiogroup', 'aria-label': 'Harness' });
  secs = { picker, quota: sec('Quota'), sessions: sec('Agents and sessions'), api: sec('API-equivalent'), cache: sec('Cache') };
  page.replaceChildren(secs.picker, secs.quota, secs.sessions, secs.api, secs.cache);
  return secs;
}
export function renderUsage() {
  ensureSections();
  renderAll();
  loadUsage();
  loadToday();
  loadCost();
}
function renderAll() {
  ensureSections();
  const list = harnessMap();
  const hkey = activeHarness(list);
  renderPicker(list, hkey);
  renderQuota(hkey);
  renderSessions(hkey);
  renderApi(hkey);
  renderCache(hkey);
}
function scopeToggleEl(ariaLabel, cur, weekLabel, onPick) {
  return segmented({
    values: ['day', 'week'], value: cur, labelOf: (v) => (v === 'day' ? 'Today' : weekLabel), ariaLabel, cls: 'uscope',
    onChange: (v) => { if (cur !== v) onPick(v); },
  });
}
function toggleSeg({ key, openSet, btnCls, bodyCls, head, buildBody, expandable = true, appendChev = true }) {
  const isOpen = expandable && openSet.has(key);
  const btn = h('button', { class: `${btnCls}${expandable ? ' sl' : ' static'}`, type: 'button', tabIndex: expandable ? 0 : -1, 'aria-expanded': expandable ? String(isOpen) : null },
    ...head, expandable && appendChev ? iconSvg(ICON.down, 20, 'uchev') : null);
  const body = h('div', { class: bodyCls, hidden: !isOpen });
  if (isOpen) buildBody(body);
  const seg = h('div', { class: isOpen ? 'useg open' : 'useg' }, btn, body);
  if (expandable) {
    btn.addEventListener('click', () => {
      const next = !openSet.has(key);
      if (next) openSet.add(key); else openSet.delete(key);
      seg.classList.toggle('open', next);
      btn.setAttribute('aria-expanded', String(next));
      body.hidden = !next;
      if (next && !body.childElementCount) buildBody(body);
    });
  }
  return seg;
}

function renderPicker(list, active) {
  const { picker } = secs;
  picker.hidden = list.size <= 1;
  if (picker.hidden) return;
  picker.replaceChildren(...[...list.entries()].map(([k, title]) => {
    const on = k === active;
    const b = h('button', { class: `sl${on ? ' on' : ''}`, type: 'button', role: 'radio', 'aria-checked': String(on) }, h('span', null, title));
    b.addEventListener('click', () => {
      if (activeHarness() === k) return;
      ui.harness = k;
      ui.openSession = null;
      ui.openPeriods.clear();
      ui.openPools.clear();
      ui.openCache.clear();
      ui.showAllSessions = false;
      try { localStorage.setItem(PICK_KEY, k); } catch {}
      renderAll();
    });
    return b;
  }));
}

function quotaRowEl(w, compact, insideSeg) {
  const used = Number(w.utilization || 0);
  const pct = Math.min(Math.max(used * 100, 0), 100);
  const fill = h('span', { class: pct <= 0 ? 'ufill zero' : pct >= 99.5 ? 'ufill full' : 'ufill', style: { width: `${pct.toFixed(1)}%` } });
  const bar = h('div', { class: 'ubar', role: 'progressbar', 'aria-valuemin': '0', 'aria-valuemax': '100', 'aria-valuenow': String(Math.round(pct)), 'aria-label': w.label }, fill, h('span', { class: 'urest' }));
  const resets = Number(w.resets_at || 0), rem = resets - Date.now() / 1000;
  const detail = typeof w.detail === 'string' ? w.detail.trim() : '';
  let sub;
  if (resets > 0 && rem > 0) sub = h('div', { class: 'uqsub' }, h('span', null, `Resets in ${fmtDur(rem)}`), h('span', null, detail || resetClock(resets)));
  else if (resets > 0 || w.stale) sub = h('div', { class: 'uqsub' }, h('span', null, 'Window reset, awaiting update'), h('span', null, detail));
  else if (detail) sub = h('div', { class: 'uqsub' }, h('span', null, detail), h('span'));
  else sub = h('div', { class: 'uqsub' }, h('span', null, 'No active window'), h('span'));
  const extraDetail = resets > 0 && rem > 0 && detail ? h('div', { class: 'uqdetail' }, resetClock(resets)) : null;
  const pTone = w.projection?.tone && w.projection.tone !== 'ok' ? ` ${w.projection.tone}` : '';
  return h('div', { class: `${insideSeg ? 'useg ' : ''}uqrow ${w.tone || tone(used)}${compact ? ' compact' : ''}` },
    h('div', { class: 'uqtop' }, h('span', { class: 'uqtitle' }, w.label), w.projection?.text ? h('span', { class: `uqproj${pTone}` }, w.projection.text) : null),
    h('div', { class: 'uqpct' }, h('strong', null, fmtPct(used)), h('span', null, 'used')),
    bar, sub, extraDetail);
}

function renderQuota(hkey) {
  const usage = S.usage;
  const by = usage?.by_harness || (usage?.windows ? { [usage.harness || '']: usage } : {});
  const info = by[hkey];
  const pools = info?.pools || [];
  const accounts = Array.isArray(info?.accounts) ? info.accounts : [];
  const errMsg = typeof info?.error === 'string' ? info.error.trim() : '';
  const primaryPool = pools.find((p) => p.primary) || pools[0];
  const primary = primaryPool?.windows || [];
  const extras = pools.filter((p) => p !== primaryPool);
  const grp = h('div', { class: 'ugrp' });
  if (errMsg) grp.append(h('div', { class: 'useg uqerr' }, h('b', null, 'Usage hook failed'), h('span', null, errMsg)));
  if (!primary.length && !accounts.length && !errMsg) {
    grp.append(h('div', { class: 'useg uempty' }, h('span', null, usage ? 'No quota readings for this harness yet' : 'Loading quota…')));
  } else {
    primary.forEach((w, idx) => grp.append(quotaRowEl(w, idx > 0, true)));
    for (const pool of extras) {
      const tx = h('span', { class: 'uptx' }, h('b', null, pool.name),
        h('span', { class: 'upsums' }, ...pool.windows.map((w) => {
          const wt = w.tone && w.tone !== 'ok' ? w.tone : null;
          return h('span', { class: wt }, `${fmtPct(w.utilization)} ${w.label.toLowerCase()}`);
        })));
      grp.append(toggleSeg({
        key: `${hkey}:pool:${pool.name}`, openSet: ui.openPools, btnCls: 'upool-btn', bodyCls: 'upool-body', head: [tx],
        buildBody: (body) => body.replaceChildren(...pool.windows.map((w) => quotaRowEl(w, true, false))),
      }));
    }
    for (const acct of accounts) {
      const awins = Array.isArray(acct.windows) ? acct.windows : [];
      const summaries = awins.map((w) => {
        const wt = w.tone && w.tone !== 'ok' ? w.tone : null;
        return h('span', { class: wt }, `${fmtPct(w.utilization)} ${(w.label || w.name || '').toLowerCase()}`);
      });
      if (acct.detail) summaries.push(h('span', null, acct.detail));
      const tx = h('span', { class: 'uptx' }, h('b', null, acct.name || 'Account'), h('span', { class: 'upsums' }, ...summaries));
      grp.append(toggleSeg({
        key: `${hkey}:acct:${acct.name}`, openSet: ui.openPools, btnCls: 'upool-btn', bodyCls: 'upool-body', head: [tx],
        expandable: awins.length > 0, buildBody: (body) => body.replaceChildren(...awins.map((w) => quotaRowEl(w, true, false))),
      }));
    }
  }
  const stale = Boolean(info?.updated && (Date.now() / 1000 - Number(info.updated) > STALE_SEC || primary.some((w) => w.stale)));
  const updated = info?.updated
    ? h('span', { class: stale ? 'ustale' : null }, stale ? `Updated ${clock(info.updated)} (stale)` : `Updated ${clock(info.updated)}`)
    : h('span');
  const right = h('span', { hidden: !(info?.updated && !info.source) }, info?.updated && !info.source ? 'From session turns' : '');
  const btn = h('button', { class: 'urefresh sl', type: 'button', disabled: refreshing }, refreshing ? 'Refreshing…' : 'Refresh');
  btn.addEventListener('click', refreshAll);
  secs.quota.replaceChildren(...[primaryPool?.name && h('div', { class: 'upool-head' }, primaryPool.name), grp, h('div', { class: 'ufoot' }, updated, right, btn)].filter(Boolean));
}

function sessionTileEl(s) {
  if (s.who === 'yours') return h('span', { class: 'ustile yours' }, svg(ICON.term, 19));
  if (s.who === 'seimei') return h('span', { class: 'ustile seimei' }, seimeiGlyph());
  if (s.who === 'thread') return h('span', { class: 'ustile' }, svg(ICON.thread, 19));
  const st = s.state === 'working' ? ' work' : s.state === 'asking' ? ' ask' : '';
  const tile = h('span', { class: `ustile sh${st}` }, svg(ICON.spark, 19));
  wearShape(tile, s.name || s.id);
  return tile;
}
function fillSessionDetail(detail, s) {
  const cTone = s.cache_tone || 'ok';
  const cacheRow = h('div', { class: `ucache-row${cTone !== 'ok' ? ` ${cTone}` : ''}` },
    h('span', { class: 'uclbl' }, 'Cache hit'),
    h('span', { class: 'ucval' }, s.cache_pct || '100%', cTone !== 'ok' ? h('small', null, 'low caching') : null));
  const tCw = Number(s.cache_write || 0);
  const tokGrid = h('div', { class: 'utok-grid' }, ...[
    ['Input', tok(s.input)], ['Cache read', tok(s.cache_read)], ['Cache write', tCw ? tok(tCw) : '0'], ['Output', tok(s.output)],
  ].map(([lbl, val]) => h('div', { class: 'utok-cell' }, h('span', null, lbl), h('b', null, val))));
  const cfg = [s.effort && s.effort !== 'default' ? s.effort : '', s.context ? `${s.context} ctx` : ''].filter(Boolean).join(', ');
  const facts = [
    cfg && ['Config', cfg, false], s.share_text && ['Share', s.share_text, false], s.time_text && ['Time', s.time_text, false],
    s.reopened_text && ['Reopened', s.reopened_text.replace(' seimei', ` ${brand()}`), false], s.source && ['Source', s.source, false],
    s.cwd && ['Folder', home(s.cwd), true],
  ].filter(Boolean);
  const kv = h('dl', { class: 'ukv' }, ...facts.flatMap(([k, v, mono]) => [h('dt', null, k), h('dd', { class: mono ? 'mono' : null }, v)]));
  let acts = null;
  if (s.who === 'seimei' || (s.who === 'shikigami' && s.worker_id) || (s.who === 'thread' && s.thread_id)) {
    const label = s.who === 'seimei' ? 'Open chat' : s.who === 'thread' ? 'Open thread' : 'Open agent';
    const jumpBtn = h('button', { class: 'ubtn-tonal sl', type: 'button' }, `${label} `, svg(ICON.open, 16));
    jumpBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      if (s.who === 'seimei') nav.go('chat');
      else if (s.who === 'thread') nav.thread(s.thread_id);
      else nav.agent('worker', s.worker_id);
    });
    acts = h('div', { class: 'usactions' }, jumpBtn);
  }
  detail.replaceChildren(...[cacheRow, tokGrid, kv, acts].filter(Boolean));
}
function sessionSegEl(s, listEl) {
  const isOpen = ui.openSession === s.id;
  const title = s.who === 'seimei' && (!s.name || s.name === 'seimei') ? brand() : (s.name || s.id);
  const rCls = s.state === 'working' ? ' st-work' : s.state === 'asking' ? ' st-ask' : '';
  const cTone = s.cache_tone || 'ok';
  const totalTok = Number(s.input || 0) + Number(s.cache_read || 0) + Number(s.cache_write || 0) + Number(s.output || 0);
  const btn = h('button', { class: 'usbtn sl', type: 'button', 'aria-expanded': String(isOpen) },
    sessionTileEl(s),
    h('span', { class: 'usmain' }, h('span', { class: 'usname' }, title),
      h('span', { class: 'ussub' }, s.display_model ? h('span', { class: 'usmodel' }, s.display_model) : null,
        s.role_label ? h('span', { class: `usrole${rCls}` }, s.role_label) : null,
        cTone !== 'ok' ? h('span', { class: `uscache ${cTone}` }, `${s.cache_pct} cache`) : null)),
    h('span', { class: 'ustrail' }, h('b', null, s.usd != null ? usd(s.usd) : `${s.calls || 0} calls`), h('small', null, `${tok(totalTok)} tok`)),
    iconSvg(ICON.down, 20, 'uchev'));
  const detail = h('div', { class: 'usdetail', hidden: !isOpen });
  if (isOpen) fillSessionDetail(detail, s);
  const seg = h('div', { class: isOpen ? 'useg open' : 'useg' }, btn, detail);
  seg.id = `sess-${s.id}`;
  btn.addEventListener('click', () => {
    const opening = ui.openSession !== s.id;
    for (const other of listEl.querySelectorAll('.useg.open')) {
      if (other === seg) continue;
      other.classList.remove('open');
      other.querySelector('.usbtn')?.setAttribute('aria-expanded', 'false');
      const d = other.querySelector('.usdetail');
      if (d) d.hidden = true;
    }
    ui.openSession = opening ? s.id : null;
    seg.classList.toggle('open', opening);
    btn.setAttribute('aria-expanded', String(opening));
    detail.hidden = !opening;
    if (opening && !detail.childElementCount) fillSessionDetail(detail, s);
  });
  return seg;
}
function renderSessions(hkey) {
  const weekLabel = weekLabelFor(hkey);
  const rows = todayData ? sessionsFor(hkey, ui.scope) : [];
  const bar = h('div', { class: 'usec-bar' },
    h('h2', null, 'Agents & sessions ', h('small', null, rows.length ? String(rows.length) : '')),
    scopeToggleEl('Timeframe', ui.scope, weekLabel, (s) => { ui.scope = s; ui.openSession = null; ui.showAllSessions = false; renderSessions(activeHarness()); }));
  const grp = h('div', { class: 'ugrp' });
  if (!todayData || !rows.length) {
    const msg = !todayData ? 'Calculating usage…' : ui.scope === 'day' ? 'No sessions today' : `No sessions in ${weekLabel.toLowerCase()}`;
    grp.append(h('div', { class: 'useg uempty' }, msg));
    secs.sessions.replaceChildren(bar, grp);
    return;
  }
  const bh = todayData?.by_harness?.[hkey];
  const split = ui.scope === 'week' ? bh?.week_split : bh?.day_split;
  const yoursUsd = split ? split.yours_usd : rows.filter((r) => r.who === 'yours').reduce((a, r) => a + Number(r.usd || 0), 0);
  const agentsUsd = split ? split.agents_usd : Math.max(0, rows.reduce((a, r) => a + Number(r.usd || 0), 0) - yoursUsd);
  const splitLine = h('div', { class: 'usplit' }, h('span', null, h('b', null, usd(yoursUsd)), ' yours'), h('span', null, h('b', null, usd(agentsUsd)), ' agents'));
  const shouldCollapse = !ui.showAllSessions && rows.length > SESSION_LIMIT + 1;
  for (const s of shouldCollapse ? rows.slice(0, SESSION_LIMIT) : rows) grp.append(sessionSegEl(s, grp));
  if (shouldCollapse) {
    const more = h('button', { class: 'usmore sl', type: 'button' }, `Show all ${rows.length} sessions`);
    more.addEventListener('click', () => { ui.showAllSessions = true; renderSessions(activeHarness()); });
    grp.append(h('div', { class: 'useg' }, more));
  }
  secs.sessions.replaceChildren(bar, splitLine, grp);
}

function fillModelBreakdown(box, p) {
  const rows = (p?.model_list || []).map((m) => h('div', { class: 'upmrow' },
    h('div', { class: 'upmrow-top' }, h('span', { class: 'upmrow-name' }, h('b', null, m.display_model), h('small', null, `${m.share_pct}%`)), h('span', null, usd(m.usd))),
    h('div', { class: 'upmrow-sub' }, h('span', null, `${tok(m.total_tokens)} tok`), h('span', null, `${tok(m.output)} out`), h('span', null, `${tok(m.input)} in`),
      m.cache_read > 0 ? h('span', null, `${tok(m.cache_read)} read`) : null, m.cache_write > 0 ? h('span', null, `${tok(m.cache_write)} write`) : null)));
  if (p?.unpriced?.length) rows.push(h('div', { class: 'upmrow-sub' }, `Unpriced models counted as $0: ${p.unpriced.join(', ')}`));
  box.replaceChildren(...rows);
}
function weekHeroEl(hc, weekLabel) {
  const wk = hc.week || { usd: 0, model_list: [], unpriced: [] };
  const expandable = (wk.model_list?.length || 0) > 1;
  const y = hc.yield || {};
  const wkUtil = typeof y.weekly_utilization === 'number' ? y.weekly_utilization : null;
  const canProj = wkUtil !== null && wkUtil >= 0.05 && typeof y.at_100_pct === 'number';
  const [pLbl, pVal, pCls, footLeft] = wkUtil === null
    ? ['Volume', `${tok(wk.total_tokens)} tok`, 'uypval muted', `${tok(wk.output_tokens)} out, ${tok(wk.input_tokens)} in`]
    : canProj ? ['At 100%', `~${usd(y.at_100_pct)}`, 'uypval', `~${usd(y.per_pct)} per 1%`]
    : ['Full-week estimate', 'After 5% used', 'uypval muted', `${fmtPct(wkUtil)} of weekly`];
  return toggleSeg({
    key: 'week', openSet: ui.openPeriods, btnCls: 'uybtn', bodyCls: 'upmodels', expandable, appendChev: false,
    head: [
      h('span', { class: 'uytop' },
        h('span', { class: 'uymain' }, h('span', { class: 'uylbl' }, weekLabel), h('span', { class: 'uyval' }, usd(wk.usd))),
        h('span', { class: 'uyright' }, h('span', { class: 'uyproj' }, h('span', { class: 'uyplbl' }, pLbl), h('span', { class: pCls }, pVal)), expandable ? iconSvg(ICON.down, 20, 'uchev') : null)),
      h('span', { class: 'uyield-foot' }, h('span', null, footLeft), wk.model_split ? h('span', { class: 'uymodels' }, wk.model_split) : null),
    ],
    buildBody: (box) => fillModelBreakdown(box, wk),
  });
}
function periodSegEl(key, label, since, p) {
  return toggleSeg({
    key, openSet: ui.openPeriods, btnCls: 'upbtn', bodyCls: 'upmodels', expandable: (p?.model_list?.length || 0) > 1,
    head: [
      h('span', { class: 'upleft' }, h('b', null, label), since ? h('small', null, since) : null),
      h('span', { class: 'upright' }, h('span', { class: 'upamt' }, usd(p?.usd)), h('small', null, `${tok(p?.total_tokens)} tok`)),
    ],
    buildBody: (box) => fillModelBreakdown(box, p),
  });
}
function renderApi(hkey) {
  const hc = getCostFor(hkey);
  if (!costData) {
    secs.api.hidden = false;
    secs.api.replaceChildren(h('div', { class: 'usec-head' }, h('h2', null, 'API-equivalent')), h('div', { class: 'ugrp' }, h('div', { class: 'useg uempty' }, 'Calculating usage…')));
    return;
  }
  if (!hc || !hc.all?.messages) { secs.api.hidden = true; return; }
  secs.api.hidden = false;
  const weekLabel = hc.week_label || (hc.has_weekly_quota ? 'Quota week' : '7 days');
  const since = hc.has_weekly_quota ? sinceDayLabel(hc.week_start) : sinceDateLabel(hc.week_start);
  const left = hc.estimated ? 'Estimated at published API rates' : `Prices as of ${hc.prices_checked || costData.prices_checked}`;
  secs.api.replaceChildren(
    h('div', { class: 'usec-head' }, h('h2', null, 'API-equivalent'), h('span', { class: 'umeta' }, since)),
    h('div', { class: 'ugrp' }, weekHeroEl(hc, weekLabel), periodSegEl('day', 'Today', sinceDayLabel(hc.day_start), hc.day), periodSegEl('all', 'All time', sinceDateLabel(hc.first_ts), hc.all)),
    h('div', { class: 'ufoot' }, h('span', null, left), h('span', null, 'This server only')));
}

function renderCache(hkey) {
  const hc = getCostFor(hkey);
  if (!costData || !hc?.cache) { secs.cache.hidden = true; return; }
  secs.cache.hidden = false;
  const bar = h('div', { class: 'usec-bar' }, h('h2', null, 'Cache'),
    scopeToggleEl('Cache timeframe', ui.cacheScope, weekLabelFor(hkey), (s) => { ui.cacheScope = s; renderCache(activeHarness()); }));
  const c = hc.cache[ui.cacheScope] || {
    hit_pct: '0%', cache_tone: 'ok', saved_usd: 0, invalidation_pct: '0%', invalidation_tone: 'ok',
    ttl_display: { label: hc.cache.ttl_kind === 'explicit' ? 'TTL' : 'TTL (LRU)', val: 'Measuring', note: 'Not enough gaps yet' },
    cause_list: [], invalidation_summary: { text: '0 rebuilds', hot: false }, flagged_sessions: [],
  };
  const saved = Number(c.saved_usd || 0);
  const saveTxt = saved > 0 && saved < 1 ? `~${usd(saved)}` : `~$${Math.round(saved).toLocaleString('en-US')}`;
  const ttl = c.ttl_display || { label: 'TTL', val: 'None', note: '' };
  const card = h('div', { class: 'useg uccard' },
    h('div', { class: 'uccard-top' },
      h('div', { class: 'uchit' }, h('span', { class: 'uclbl' }, 'Hit rate'), h('div', { class: 'uchit-val' }, h('strong', { class: c.cache_tone !== 'ok' ? c.cache_tone : null }, c.hit_pct))),
      h('div', { class: 'ucsave' }, h('span', null, 'Saved'), h('strong', null, saveTxt))),
    h('div', { class: 'ucttl-row' }, h('span', { class: 'ucttl-l' }, h('span', null, ttl.label), h('b', null, ttl.val)), h('small', null, ttl.note)));
  const sum = c.invalidation_summary || { text: '0 rebuilds', hot: false };
  const invSeg = toggleSeg({
    key: 'inv', openSet: ui.openCache, btnCls: 'ucwin-btn', bodyCls: 'ucinv-body',
    head: [
      h('span', { class: 'ucwin-l' }, h('b', null, 'Invalidations'), h('small', { class: c.invalidation_tone !== 'ok' ? c.invalidation_tone : null }, `${c.invalidation_pct} of turns`)),
      sum.hot ? h('span', { class: 'ucwin-sum' }, h('span', { class: c.invalidation_tone }, sum.text)) : h('span', { class: 'ucwin-sum' }, sum.text),
    ],
    buildBody: (body) => {
      const grid = h('div', { class: 'ucause-grid', 'aria-label': 'Invalidation causes' },
        ...(c.cause_list || []).map((item) => h('div', { class: `ucause-cell${item.tone ? ` ${item.tone}` : ''}` }, h('b', null, String(item.count)), h('span', null, item.label))));
      body.replaceChildren(grid);
    },
  });
  const flagged = c.flagged_sessions || [];
  const flagSeg = flagged.length ? toggleSeg({
    key: 'flag', openSet: ui.openCache, btnCls: 'ucwin-btn', bodyCls: 'ucwin-body',
    head: [h('b', { class: flagged[0].cache_tone }, `${flagged.length} low-cache ${flagged.length === 1 ? 'session' : 'sessions'}`), h('span', { class: 'ucwin-sum' }, `${flagged[0].name} ${flagged[0].cache_pct}`)],
    buildBody: (body) => body.replaceChildren(...flagged.map((f) => {
      const b = h('button', { class: 'ucflag-btn sl', type: 'button' },
        h('span', { class: 'ufl' }, h('b', null, f.name), h('small', null, f.display_model)),
        h('span', { class: 'ufr' }, h('strong', { class: f.cache_tone }, f.cache_pct), iconSvg(ICON.chev, 18, 'ujump-chev')));
      b.addEventListener('click', () => {
        const inSame = sessionsFor(hkey, ui.cacheScope).some((s) => s.id === f.id);
        ui.scope = inSame ? ui.cacheScope : (ui.cacheScope === 'day' ? 'week' : 'day');
        ui.showAllSessions = true;
        ui.openSession = f.id;
        renderSessions(hkey);
        $(`sess-${f.id}`)?.scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth', block: 'center' });
      });
      return b;
    })),
  }) : null;
  secs.cache.replaceChildren(bar, h('div', { class: 'ugrp' }, card, invSeg, flagSeg));
}
