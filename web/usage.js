// The Usage tab: harness picker, pool-grouped quota, unified sessions, API-equivalent yield, and cache telemetry.
import { $, S, hooks, el, svg, clock, getJSON, home, wearShape, ICON } from './util.js';
import { nav } from './drawer.js';

const page = $('usage');
const FIVE_H = 5 * 3600;
const SEVEN_D = 7 * 86400;
const STALE_SEC = 15 * 60;
const SESSION_LIMIT = 5;
const PICK_KEY = 'seimei.usage-harness';

const PATH_EXPAND = 'M6 9l6 6 6-6';
const PATH_TERM = 'M4 5h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM7.5 10l3 2.5-3 2.5M12.5 15h4';
const PATH_THREAD = 'M5 6h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9l-4 3V8a2 2 0 0 1 2-2z';
const PATH_SPARK = 'M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z';
const PATH_OPEN = 'M5 12h14M13 6l6 6-6 6';

// Usage stays neutral until 80% warn and 90% error.
export const tone = (u) => (u >= 0.9 ? 'bad' : u >= 0.8 ? 'warn' : 'ok');

// Whole percentages at >=10% and 0%, one decimal below 10%.
export const fmtPct = (u) => {
  const p = Math.max(0, Number(u || 0) * 100);
  if (p < 0.05) return '0%';
  return p < 10 ? `${p.toFixed(1)}%` : `${Math.round(p)}%`;
};

const usd = (n) => {
  const v = Number(n || 0);
  return `$${v >= 100 ? Math.round(v).toLocaleString('en-US') : v.toFixed(2)}`;
};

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
  const hrs = Math.floor(mins / 60);
  const remM = mins % 60;
  if (hrs < 48) return remM && hrs < 12 ? `${hrs}h ${remM}m` : `${hrs}h`;
  const days = Math.floor(hrs / 24);
  const remH = hrs % 24;
  return remH ? `${days}d ${remH}h` : `${days}d`;
}

function fmtModel(raw) {
  if (!raw) return '';
  let s = String(raw).trim();
  s = s.replace(/^[a-z]+-(?=opus|sonnet|haiku|fable|mythos)/i, '');
  s = s.replace(/-(high|medium|low|minimal)$/i, '');
  s = s.replace(/-(\d+)-(\d+)$/, ' $1.$2').replace(/-(\d+)$/, ' $1');
  if (/^gpt-/i.test(s)) {
    return s.replace(/^gpt-/i, 'GPT-').replace(/-oss-/i, '-OSS-').replace(/-/g, ' ')
      .replace(/\b(codex|mini|nano|luna)\b/gi, (m) => m[0].toUpperCase() + m.slice(1).toLowerCase())
      .replace(/\b(\d+)b\b/gi, (m) => m.toUpperCase());
  }
  return s.replace(/-/g, ' ').replace(/\b[a-z]/g, (c) => c.toUpperCase());
}

function shortModel(raw) {
  const full = fmtModel(raw);
  return full.replace(/\s+\d+(?:\.\d+)?$/, (m) => (/^(Opus|Gemini|GPT)/i.test(full) ? m : ''))
    .replace(/^Gemini \d+(?:\.\d+)? Flash$/i, 'Flash')
    .replace(/^GPT-[\d.]+ Codex Mini$/i, 'Mini');
}

function sinceDayLabel(ts) {
  if (!ts) return 'Since midnight';
  const d = new Date(ts * 1000);
  if (d.toDateString() === new Date().toDateString()) return `Since ${clock(ts)}`;
  return `Since ${d.toLocaleDateString([], { weekday: 'short' })} ${clock(ts)}`;
}

function sinceDateLabel(ts) {
  if (!ts) return '';
  const d = new Date(ts * 1000);
  return `Since ${d.toLocaleDateString([], { month: 'short', day: 'numeric' })}`;
}

function resetClock(t) {
  const d = new Date(t * 1000);
  if (d.toDateString() === new Date().toDateString()) return clock(t);
  return `${d.toLocaleDateString([], { weekday: 'short' })} ${clock(t)}`;
}

function cacheCardTone(pct) {
  if (pct < 60) return 'bad';
  if (pct < 80) return 'warn';
  return 'ok';
}

function sessionCacheTone(pct) {
  if (pct < 55) return 'bad';
  if (pct < 75) return 'warn';
  return 'ok';
}

function burnProjection(w, spanSec) {
  const used = Number(w.utilization || 0);
  const resets = Number(w.resets_at || 0);
  const nowSec = Date.now() / 1000;
  if (!resets || resets <= nowSec || !spanSec) return { text: '', cls: '' };
  const remSec = resets - nowSec;
  const elapsed = Math.min(1, Math.max(0, 1 - remSec / spanSec));
  if (used < 0.02 || elapsed < 0.08) return { text: '', cls: '' };
  const atReset = used / elapsed;
  if (atReset >= 1.0) {
    const rem = Math.max(0, 1 - used);
    const rate = used / (elapsed * spanSec);
    const eta = rate > 0 ? rem / rate : 0;
    const cls = used >= 0.9 || eta < 3600 ? 'bad' : 'warn';
    return { text: `Hits limit in ~${fmtDur(eta)}`, cls };
  }
  return { text: `~${Math.round(atReset * 100)}% by reset`, cls: '' };
}

function expandChevron() {
  const s = svg(PATH_EXPAND, 20);
  s.classList.add('uchev');
  return s;
}

function jumpChevron() {
  const s = svg(ICON.chev, 18);
  s.classList.add('ujump-chev');
  return s;
}

function seimeiGlyph() {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('width', '20');
  s.setAttribute('height', '20');
  s.setAttribute('viewBox', '24 24 60 60');
  s.setAttribute('fill', 'currentColor');
  s.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  p.setAttribute('fill-rule', 'evenodd');
  p.setAttribute('d', 'M52.54,26.98L51.22,28.61 47.00,41.61 54.00,41.61 47.00,41.61 46.74,42.41 47.98,44.11 53.97,42.78 57.88,54.67 63.84,50.34 56.78,28.61 54.00,26.59ZM26.77,45.77L25.04,48.43 26.24,50.79 38.70,59.57 41.48,53.90 40.32,52.45 55.22,51.19 53.73,46.41 52.49,45.51 27.96,45.51ZM35.13,79.95L37.91,81.96 51.90,71.76 47.62,68.05 45.55,68.53 49.87,55.23 48.57,53.91 42.71,54.81 35.00,78.74ZM81.76,46.07L80.04,45.51 64.23,46.83 65.72,51.62 67.68,52.45 82.82,47.53ZM82.40,50.15L82.82,47.53 67.48,52.51 56.10,61.51 61.21,65.46 81.76,50.79ZM69.49,81.90L73.01,79.05 68.39,64.34 66.39,63.69 62.11,67.49 62.45,68.53 51.49,60.48 48.00,66.03 68.38,81.41Z');
  s.append(p);
  return s;
}

// ---------- state and data loading ----------

let todayData = null;
let costData = null;
let usageAt = 0;
let todayAt = 0;
let costAt = 0;
let refreshing = false;

const ui = {
  harness: '',
  scope: 'day',
  cacheScope: 'day',
  openSession: null,
  openPeriod: null,
  showAllSessions: false,
  openPools: new Set(),
  cacheInvOpen: false,
  cacheFlagOpen: false,
};

try {
  const saved = localStorage.getItem(PICK_KEY);
  if (saved && saved !== 'all') ui.harness = saved;
} catch {}

function harnessMap() {
  const out = new Map();
  for (const [k, h] of Object.entries(S.usage?.by_harness || {})) out.set(k, h.title || k);
  for (const [k, h] of Object.entries(todayData?.by_harness || {})) if (!out.has(k)) out.set(k, h.title || k);
  for (const [k, h] of Object.entries(costData?.by_harness || {})) if (!out.has(k)) out.set(k, h.title || k);
  for (const [k, h] of Object.entries(todayData?.harnesses || {})) if (!out.has(k)) out.set(k, h.title || k);
  if (costData?.harness && costData.all?.messages && !out.has(costData.harness)) {
    out.set(costData.harness, costData.harness);
  }
  return out;
}

function activeHarness(list = harnessMap()) {
  if (ui.harness && list.has(ui.harness)) return ui.harness;
  if (S.usage?.harness && list.has(S.usage.harness)) return S.usage.harness;
  return list.keys().next().value || '';
}

async function loadUsage(force = false) {
  if (!force && Date.now() - usageAt < 15000) return;
  usageAt = Date.now();
  const r = await getJSON('api/usage');
  if (r?.type === 'usage') setUsage(r);
}

async function loadToday(force = false) {
  if (!force && Date.now() - todayAt < 15000) return;
  todayAt = Date.now();
  const r = await getJSON('api/usage/today');
  if (r?.type !== 'usage_today') return;
  todayData = r;
  if (S.tab === 'usage') patchAll();
}

async function loadCost(force = false) {
  if (!force && Date.now() - costAt < 15000) return;
  costAt = Date.now();
  const r = await getJSON('api/cost');
  if (!r?.all) return;
  costData = r;
  if (S.tab === 'usage') patchAll();
}

async function refreshAll() {
  if (refreshing) return;
  refreshing = true;
  patchQuota(activeHarness());
  await Promise.all([loadUsage(true), loadToday(true), loadCost(true)]);
  refreshing = false;
  if (S.tab === 'usage') patchAll();
}

export function setUsage(u) {
  S.usage = u;
  hooks.chrome();
  if (S.tab === 'usage') patchAll();
}

// ---------- mount-once DOM skeleton ----------

let dom = null;

function makeScopeToggle(ariaLabel, getScope, onPick) {
  const wrap = el('div', 'uscope');
  wrap.setAttribute('role', 'radiogroup');
  wrap.setAttribute('aria-label', ariaLabel);
  const bDay = el('button', 'sl', 'Today');
  const bWeek = el('button', 'sl', 'Quota week');
  bDay.type = bWeek.type = 'button';
  bDay.setAttribute('role', 'radio');
  bWeek.setAttribute('role', 'radio');
  bDay.addEventListener('click', () => onPick('day'));
  bWeek.addEventListener('click', () => onPick('week'));
  wrap.append(bDay, bWeek);
  return {
    wrap,
    sync(weekLabel) {
      const cur = getScope();
      bDay.classList.toggle('on', cur === 'day');
      bDay.setAttribute('aria-checked', String(cur === 'day'));
      bWeek.textContent = weekLabel;
      bWeek.classList.toggle('on', cur === 'week');
      bWeek.setAttribute('aria-checked', String(cur === 'week'));
    },
  };
}

function ensureMounted() {
  if (dom && dom.picker.isConnected) return dom;

  const picker = el('div', 'hsel');
  picker.setAttribute('role', 'radiogroup');
  picker.setAttribute('aria-label', 'Harness');
  picker.hidden = true;

  // 1. Quota section
  const quotaSec = el('section', 'usec');
  quotaSec.setAttribute('aria-label', 'Quota');
  const poolHead = el('div', 'upool-head');
  poolHead.hidden = true;
  const quotaGrp = el('div', 'ugrp');
  const quotaFoot = el('div', 'ufoot');
  const quotaUpdated = el('span');
  const quotaRight = el('span');
  const refreshBtn = el('button', 'urefresh sl', 'Refresh');
  refreshBtn.type = 'button';
  refreshBtn.addEventListener('click', refreshAll);
  quotaFoot.append(quotaUpdated, quotaRight, refreshBtn);
  quotaSec.append(poolHead, quotaGrp, quotaFoot);

  // 2. Agents & sessions section
  const sessSec = el('section', 'usec');
  sessSec.setAttribute('aria-label', 'Agents and sessions');
  const sessBar = el('div', 'usec-bar');
  const sessH2 = el('h2');
  const sessTitle = document.createTextNode('Agents & sessions ');
  const sessCount = el('small');
  sessH2.append(sessTitle, sessCount);
  const sessScope = makeScopeToggle('Timeframe', () => ui.scope, (s) => {
    if (ui.scope === s) return;
    ui.scope = s;
    ui.openSession = null;
    ui.showAllSessions = false;
    patchSessions(activeHarness());
  });
  sessBar.append(sessH2, sessScope.wrap);
  const splitLine = el('div', 'usplit');
  const splitLeft = el('span');
  const splitRight = el('span');
  splitLine.append(splitLeft, splitRight);
  const sessList = el('div', 'ugrp');
  sessSec.append(sessBar, splitLine, sessList);

  // 3. API-equivalent section
  const apiSec = el('section', 'usec');
  apiSec.setAttribute('aria-label', 'API-equivalent');
  const apiHead = el('div', 'usec-head');
  const apiSince = el('span', 'umeta');
  apiHead.append(el('h2', null, 'API-equivalent'), apiSince);
  const apiList = el('div', 'ugrp');
  const apiFoot = el('div', 'ufoot');
  const apiFootLeft = el('span');
  const apiFootRight = el('span', null, 'This server only');
  apiFoot.append(apiFootLeft, apiFootRight);
  apiSec.append(apiHead, apiList, apiFoot);

  // 4. Cache section
  const cacheSec = el('section', 'usec');
  cacheSec.setAttribute('aria-label', 'Cache');
  const cacheBar = el('div', 'usec-bar');
  const cacheH2 = el('h2', null, 'Cache');
  const cacheScope = makeScopeToggle('Cache timeframe', () => ui.cacheScope, (s) => {
    if (ui.cacheScope === s) return;
    ui.cacheScope = s;
    patchCache(activeHarness());
  });
  cacheBar.append(cacheH2, cacheScope.wrap);
  const cacheGrp = el('div', 'ugrp');
  cacheSec.append(cacheBar, cacheGrp);

  page.replaceChildren(picker, quotaSec, sessSec, apiSec, cacheSec);

  dom = {
    picker,
    pickerBtns: new Map(),
    quotaSec,
    poolHead,
    quotaGrp,
    quotaRows: new Map(),
    poolWraps: new Map(),
    quotaUpdated,
    quotaRight,
    refreshBtn,
    sessSec,
    sessCount,
    sessScope,
    splitLine,
    splitLeft,
    splitRight,
    sessList,
    sessItems: new Map(),
    sessMore: null,
    apiSec,
    apiSince,
    apiList,
    apiItems: new Map(),
    apiFootLeft,
    apiFootRight,
    cacheSec,
    cacheScope,
    cacheGrp,
    cacheCard: null,
    invWrap: null,
    flagWrap: null,
  };
  return dom;
}

export function renderUsage() {
  ensureMounted();
  patchAll();
  loadUsage();
  loadToday();
  loadCost();
}

function patchAll() {
  if (!dom) ensureMounted();
  const list = harnessMap();
  const hkey = activeHarness(list);
  patchPicker(list, hkey);
  patchQuota(hkey);
  patchSessions(hkey);
  patchApi(hkey);
  patchCache(hkey);
}

// ---------- 0. Harness picker ----------

function patchPicker(list, active) {
  const { picker, pickerBtns } = dom;
  if (list.size <= 1) {
    picker.hidden = true;
    return;
  }
  picker.hidden = false;
  const keys = [...list.keys()];
  const stale = [...pickerBtns.keys()].filter((k) => !list.has(k));
  for (const k of stale) {
    pickerBtns.get(k).remove();
    pickerBtns.delete(k);
  }
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i];
    const title = list.get(k);
    let b = pickerBtns.get(k);
    if (!b) {
      b = el('button', 'sl');
      b.type = 'button';
      b.setAttribute('role', 'radio');
      b.append(el('span', null, title));
      b.addEventListener('click', () => {
        if (activeHarness() === k) return;
        ui.harness = k;
        ui.openSession = null;
        ui.openPeriod = null;
        ui.showAllSessions = false;
        ui.openPools.clear();
        ui.cacheInvOpen = false;
        ui.cacheFlagOpen = false;
        try { localStorage.setItem(PICK_KEY, k); } catch {}
        patchAll();
      });
      pickerBtns.set(k, b);
      picker.append(b);
    } else if (b.firstChild.textContent !== title) {
      b.firstChild.textContent = title;
    }
    const on = k === active;
    b.classList.toggle('on', on);
    b.setAttribute('aria-checked', String(on));
    if (picker.children[i] !== b) picker.insertBefore(b, picker.children[i] || null);
  }
}

// ---------- 1. Quota ----------

function shortPoolName(group) {
  return String(group || '').trim().replace(/\s+models$/i, '').replace(/\s+and\s+/i, ' & ');
}

function cardWindowLabel(key, w, poolName) {
  const win = w.window || '';
  if (key === 'five_hour' || win === '5h') return '5-hour';
  if (key === 'seven_day' || win === 'weekly') return 'Weekly';
  const raw = w.label || key;
  if (poolName && raw.toLowerCase().startsWith(`${poolName.toLowerCase()} `)) {
    return raw.slice(poolName.length + 1);
  }
  return raw;
}

function windowSpanSec(key, w) {
  if (key === 'five_hour' || w.window === '5h') return FIVE_H;
  if (key === 'seven_day' || w.window === 'weekly') return SEVEN_D;
  return 0;
}

function groupQuotaPools(h) {
  const win = h?.windows;
  if (!win) return { primaryLabel: null, primary: [], extras: [] };
  const entries = Object.entries(win).filter(([, w]) => w && typeof w.utilization === 'number');
  if (!entries.length) return { primaryLabel: null, primary: [], extras: [] };
  const byGroup = new Map();
  for (const [k, w] of entries) {
    const g = shortPoolName(w.group);
    if (!byGroup.has(g)) byGroup.set(g, []);
    byGroup.get(g).push([k, w]);
  }
  const multi = byGroup.size > 1;
  let primaryKey = null;
  for (const [g, list] of byGroup) {
    if (list.some(([k]) => k === 'five_hour')) {
      primaryKey = g;
      break;
    }
  }
  if (primaryKey === null) primaryKey = byGroup.keys().next().value;
  const orderWin = ([k, w]) => (k === 'five_hour' || w.window === '5h' ? 0 : k === 'seven_day' || w.window === 'weekly' ? 1 : 2);
  const sortList = (list) => [...list].sort((a, b) => orderWin(a) - orderWin(b));
  const primary = sortList(byGroup.get(primaryKey) || []);
  const extras = [];
  for (const [g, list] of byGroup) {
    if (g === primaryKey) continue;
    extras.push({ name: g || 'Other', windows: sortList(list) });
  }
  return { primaryLabel: multi && primaryKey ? primaryKey : null, primary, extras };
}

function createQuotaRow(compact, insideSeg = true) {
  const row = el('div', `${insideSeg ? 'useg ' : ''}uqrow${compact ? ' compact' : ''}`);
  const top = el('div', 'uqtop');
  const title = el('span', 'uqtitle');
  const proj = el('span', 'uqproj');
  top.append(title, proj);
  const pctRow = el('div', 'uqpct');
  const pctVal = el('strong');
  const pctUnit = el('span', null, 'used');
  pctRow.append(pctVal, pctUnit);
  const bar = el('div', 'ubar');
  bar.setAttribute('role', 'progressbar');
  bar.setAttribute('aria-valuemin', '0');
  bar.setAttribute('aria-valuemax', '100');
  const fill = el('span', 'ufill');
  const rest = el('span', 'urest');
  bar.append(fill, rest);
  const sub = el('div', 'uqsub');
  const subLeft = el('span');
  const subRight = el('span');
  sub.append(subLeft, subRight);
  row.append(top, pctRow, bar, sub);
  return {
    el: row,
    update(label, w, spanSec, isCompact) {
      const used = Number(w.utilization || 0);
      const t = tone(used);
      row.className = `${insideSeg ? 'useg ' : ''}uqrow ${t}${isCompact ? ' compact' : ''}`;
      title.textContent = label;
      const p = burnProjection(w, spanSec);
      proj.textContent = p.text;
      proj.className = `uqproj${p.cls ? ` ${p.cls}` : ''}`;
      proj.hidden = !p.text;
      const pct = Math.min(Math.max(used * 100, 0), 100);
      pctVal.textContent = fmtPct(used);
      bar.setAttribute('aria-valuenow', String(Math.round(pct)));
      bar.setAttribute('aria-label', label);
      fill.className = pct <= 0 ? 'ufill zero' : pct >= 99.5 ? 'ufill full' : 'ufill';
      fill.style.width = `${pct.toFixed(1)}%`;
      const resets = Number(w.resets_at || 0);
      const rem = resets - Date.now() / 1000;
      if (resets > 0 && rem > 0) {
        subLeft.textContent = `Resets in ${fmtDur(rem)}`;
        subRight.textContent = resetClock(resets);
      } else if (w.stale) {
        subLeft.textContent = 'Window reset, awaiting update';
        subRight.textContent = '';
      } else {
        subLeft.textContent = 'No active window';
        subRight.textContent = '';
      }
    },
  };
}

function patchQuota(hkey) {
  const usage = S.usage;
  const by = usage?.by_harness || (usage?.windows ? { [usage.harness || '']: usage } : {});
  const h = by[hkey];
  const { primaryLabel, primary, extras } = groupQuotaPools(h);

  dom.poolHead.hidden = !primaryLabel;
  if (primaryLabel) dom.poolHead.textContent = primaryLabel;

  const nodes = [];
  const usedRowKeys = new Set();
  const usedPoolKeys = new Set();

  if (!primary.length) {
    let empty = dom.quotaRows.get('__empty');
    if (!empty) {
      const box = el('div', 'useg uempty');
      box.append(el('span', null, usage ? 'No quota readings for this harness yet' : 'Loading quota...'));
      empty = { el: box };
      dom.quotaRows.set('__empty', empty);
    } else {
      empty.el.firstChild.textContent = usage ? 'No quota readings for this harness yet' : 'Loading quota...';
    }
    usedRowKeys.add('__empty');
    nodes.push(empty.el);
  } else {
    primary.forEach(([k, w], idx) => {
      const rkey = `${hkey}:${k}`;
      let row = dom.quotaRows.get(rkey);
      if (!row) {
        row = createQuotaRow(idx > 0, true);
        dom.quotaRows.set(rkey, row);
      }
      row.update(cardWindowLabel(k, w, primaryLabel), w, windowSpanSec(k, w), idx > 0);
      usedRowKeys.add(rkey);
      nodes.push(row.el);
    });

    for (const pool of extras) {
      const pkey = `${hkey}:pool:${pool.name}`;
      let wrap = dom.poolWraps.get(pkey);
      if (!wrap) {
        const seg = el('div', 'useg');
        const btn = el('button', 'upool-btn sl');
        btn.type = 'button';
        const tx = el('span', 'uptx');
        const nameEl = el('b');
        const sums = el('span', 'upsums');
        tx.append(nameEl, sums);
        btn.append(tx, expandChevron());
        const body = el('div', 'upool-body');
        seg.append(btn, body);
        btn.addEventListener('click', () => {
          if (ui.openPools.has(pkey)) ui.openPools.delete(pkey);
          else ui.openPools.add(pkey);
          patchQuota(activeHarness());
        });
        wrap = { el: seg, btn, nameEl, sums, body, rows: new Map() };
        dom.poolWraps.set(pkey, wrap);
      }
      const isOpen = ui.openPools.has(pkey);
      wrap.el.classList.toggle('open', isOpen);
      wrap.btn.setAttribute('aria-expanded', String(isOpen));
      wrap.nameEl.textContent = pool.name;
      wrap.sums.replaceChildren(...pool.windows.map(([k, w]) => {
        const lbl = cardWindowLabel(k, w, pool.name).toLowerCase();
        return el('span', null, `${fmtPct(w.utilization)} ${lbl}`);
      }));
      wrap.body.hidden = !isOpen;
      if (isOpen) {
        const childNodes = [];
        for (const [k, w] of pool.windows) {
          let r = wrap.rows.get(k);
          if (!r) {
            r = createQuotaRow(true, false);
            wrap.rows.set(k, r);
          }
          r.update(cardWindowLabel(k, w, pool.name), w, windowSpanSec(k, w), true);
          childNodes.push(r.el);
        }
        syncChildren(wrap.body, childNodes);
      }
      usedPoolKeys.add(pkey);
      nodes.push(wrap.el);
    }
  }

  for (const k of [...dom.quotaRows.keys()]) if (!usedRowKeys.has(k)) dom.quotaRows.delete(k);
  for (const k of [...dom.poolWraps.keys()]) if (!usedPoolKeys.has(k)) dom.poolWraps.delete(k);
  syncChildren(dom.quotaGrp, nodes);

  // Footer: updated clock, stale warning if >15m, optional source note, manual refresh.
  if (h?.updated) {
    const age = Date.now() / 1000 - Number(h.updated);
    const stale = age > STALE_SEC || primary.some(([, w]) => w.stale);
    dom.quotaUpdated.textContent = stale ? `Updated ${clock(h.updated)} (stale)` : `Updated ${clock(h.updated)}`;
    dom.quotaUpdated.classList.toggle('ustale', stale);
    dom.quotaRight.textContent = h.source ? '' : 'From session turns';
    dom.quotaRight.hidden = !dom.quotaRight.textContent;
  } else {
    dom.quotaUpdated.textContent = '';
    dom.quotaUpdated.classList.remove('ustale');
    dom.quotaRight.textContent = '';
    dom.quotaRight.hidden = true;
  }
  dom.refreshBtn.textContent = refreshing ? 'Refreshing...' : 'Refresh';
  dom.refreshBtn.disabled = refreshing;
}

// ---------- 2. Agents & sessions ----------

function harnessWeekLabel(hkey) {
  const hasWk = todayData?.by_harness?.[hkey]?.has_weekly_quota
    ?? costData?.by_harness?.[hkey]?.has_weekly_quota
    ?? Boolean(S.usage?.by_harness?.[hkey]?.windows?.seven_day?.resets_at);
  return hasWk ? 'Quota week' : '7 days';
}

function sessionsFor(hkey, scope) {
  const bh = todayData?.by_harness?.[hkey];
  if (bh) return (scope === 'week' ? bh.week : bh.day) || [];
  if (scope === 'day' && todayData?.sessions) {
    return todayData.sessions.filter((r) => r.harness === hkey);
  }
  return [];
}

function buildSessionTile(s) {
  const tile = el('span', 'ustile');
  if (s.who === 'yours') {
    tile.classList.add('yours');
    tile.append(svg(PATH_TERM, 19));
  } else if (s.who === 'seimei') {
    tile.classList.add('seimei');
    tile.append(seimeiGlyph());
  } else if (s.who === 'thread') {
    tile.append(svg(PATH_THREAD, 19));
  } else {
    tile.classList.add('sh');
    wearShape(tile, s.name || s.id);
    if (s.state === 'working') tile.classList.add('work');
    else if (s.state === 'asking') tile.classList.add('ask');
    tile.append(svg(PATH_SPARK, 19));
  }
  return tile;
}

function roleFor(s) {
  if (s.state === 'working') return { text: 'working', cls: 'st-work' };
  if (s.state === 'asking') return { text: 'needs you', cls: 'st-ask' };
  if (s.who === 'seimei') return null;
  if (s.who === 'yours') return { text: 'yours', cls: '' };
  if (s.who === 'thread') return { text: 'side thread', cls: '' };
  return { text: 'shikigami', cls: '' };
}

function reopenedText(s) {
  if (s.who !== 'shikigami') return '';
  const f = Number(s.followups || 0);
  const asks = Number(s.asks || 0);
  const by = s.followups_by || {};
  const from = [by.seimei && `${by.seimei} seimei`, by.user && `${by.user} you`].filter(Boolean).join(', ');
  const parts = [];
  if (f > 0) parts.push(`${f === 1 ? 'Once' : `${f} times`}${from ? ` (${from})` : ''}`);
  else parts.push('Never');
  if (asks > 0) parts.push(`${asks} ${asks === 1 ? 'question' : 'questions'}`);
  return parts.join(', ');
}

function sessionCachePct(s) {
  if (typeof s.cache_hit_pct === 'number') return Math.round(s.cache_hit_pct);
  const totalIn = Number(s.input || 0) + Number(s.cache_read || 0) + Number(s.cache_write || 0);
  return totalIn > 0 ? Math.round((Number(s.cache_read || 0) / totalIn) * 100) : 100;
}

function createSessionNode(s) {
  const seg = el('div', 'useg');
  seg.id = `sess-${s.id}`;
  const btn = el('button', 'usbtn sl');
  btn.type = 'button';
  const tileSlot = el('span');
  const main = el('span', 'usmain');
  const nameEl = el('span', 'usname');
  const sub = el('span', 'ussub');
  const modelEl = el('span', 'usmodel');
  const roleEl = el('span', 'usrole');
  const cacheEl = el('span', 'uscache');
  sub.append(modelEl, roleEl, cacheEl);
  main.append(nameEl, sub);
  const trail = el('span', 'ustrail');
  const usdEl = el('b');
  const tokEl = el('small');
  trail.append(usdEl, tokEl);
  btn.append(tileSlot, main, trail, expandChevron());

  const detail = el('div', 'usdetail');
  detail.hidden = true;
  const cacheRow = el('div', 'ucache-row');
  const cacheVal = el('span', 'ucval');
  cacheRow.append(el('span', 'uclbl', 'Cache hit'), cacheVal);

  const tokGrid = el('div', 'utok-grid');
  const mkCell = (lbl) => {
    const c = el('div', 'utok-cell');
    const b = el('b');
    c.append(el('span', null, lbl), b);
    return { c, b };
  };
  const cIn = mkCell('Input');
  const cCr = mkCell('Cache read');
  const cCw = mkCell('Cache write');
  const cOut = mkCell('Output');
  tokGrid.append(cIn.c, cCr.c, cCw.c, cOut.c);

  const kv = el('dl', 'ukv');
  const actions = el('div', 'usactions');
  detail.append(cacheRow, tokGrid, kv, actions);

  seg.append(btn, detail);
  btn.addEventListener('click', () => {
    ui.openSession = ui.openSession === s.id ? null : s.id;
    patchSessions(activeHarness());
  });

  let tileNode = tileSlot;
  let lastTileKey = '';
  return {
    el: seg,
    update(item, totalUsd, weekLabel, isOpen) {
      seg.id = `sess-${item.id}`;
      seg.classList.toggle('open', isOpen);
      btn.setAttribute('aria-expanded', String(isOpen));

      const tileKey = `${item.who}:${item.state}:${item.name}`;
      if (tileKey !== lastTileKey) {
        lastTileKey = tileKey;
        const t = buildSessionTile(item);
        tileNode.replaceWith(t);
        tileNode = t;
      }

      nameEl.textContent = item.name || item.id;
      const modelTxt = fmtModel(item.model);
      modelEl.textContent = modelTxt;
      modelEl.hidden = !modelTxt;

      const cpct = sessionCachePct(item);
      const cTone = sessionCacheTone(cpct);
      const role = roleFor(item);
      const showRole = role && !(cTone !== 'ok' && role.text === 'shikigami');
      if (showRole) {
        roleEl.textContent = role.text;
        roleEl.className = `usrole${role.cls ? ` ${role.cls}` : ''}`;
        roleEl.hidden = false;
      } else {
        roleEl.hidden = true;
      }

      if (cTone !== 'ok') {
        cacheEl.textContent = `${cpct}% cache`;
        cacheEl.className = `uscache ${cTone}`;
        cacheEl.hidden = false;
      } else {
        cacheEl.hidden = true;
      }

      const tIn = Number(item.input || 0);
      const tCr = Number(item.cache_read || 0);
      const tCw = Number(item.cache_write || 0);
      const tOut = Number(item.output || 0);
      const totalTok = tIn + tCr + tCw + tOut;
      usdEl.textContent = item.usd != null ? usd(item.usd) : `${item.calls || 0} calls`;
      tokEl.textContent = `${tok(totalTok)} tok`;

      detail.hidden = !isOpen;
      if (isOpen) {
        cacheRow.className = `ucache-row${cTone !== 'ok' ? ` ${cTone}` : ''}`;
        cacheVal.replaceChildren(document.createTextNode(`${cpct}%`));
        if (cTone !== 'ok') cacheVal.append(el('small', null, 'low caching'));

        cIn.b.textContent = tok(tIn);
        cCr.b.textContent = tok(tCr);
        cCw.b.textContent = tCw ? tok(tCw) : '0';
        cOut.b.textContent = tok(tOut);

        const facts = [];
        const cfg = [item.effort && item.effort !== 'default' ? item.effort : '', item.context ? `${item.context} ctx` : ''].filter(Boolean).join(', ');
        if (cfg) facts.push(['Config', cfg, false]);
        const shareParts = [];
        if (typeof item.weekly_quota_share_pct === 'number' && item.weekly_quota_share_pct > 0) {
          const w = item.weekly_quota_share_pct;
          shareParts.push(`~${w < 10 ? w.toFixed(1) : Math.round(w)}% weekly`);
        }
        if (totalUsd > 0 && item.usd != null) {
          const sh = Math.max(1, Math.round((Number(item.usd) / totalUsd) * 100));
          shareParts.push(`${sh}% ${ui.scope === 'day' ? 'today' : weekLabel.toLowerCase()}`);
        }
        if (shareParts.length) facts.push(['Share', shareParts.join(', '), false]);
        if (item.wall_sec > 0 || item.busy_sec > 0) {
          const timeStr = item.busy_sec > 0 ? `${fmtDur(item.wall_sec)}, busy ${fmtDur(item.busy_sec)}` : fmtDur(item.wall_sec);
          facts.push(['Time', timeStr, false]);
        }
        const reo = reopenedText(item);
        if (reo) facts.push(['Reopened', reo, false]);
        if (item.source) facts.push(['Source', item.source, false]);
        if (item.cwd) facts.push(['Folder', home(item.cwd), true]);

        kv.replaceChildren(...facts.flatMap(([k, v, mono]) => [el('dt', null, k), el('dd', mono ? 'mono' : null, v)]));

        const canJump = (item.who === 'seimei')
          || (item.who === 'shikigami' && item.worker_id)
          || (item.who === 'thread' && item.thread_id);
        actions.hidden = !canJump;
        if (canJump) {
          const label = item.who === 'seimei' ? 'Open chat' : item.who === 'thread' ? 'Open thread' : 'Open agent';
          const jumpBtn = el('button', 'ubtn-tonal sl');
          jumpBtn.type = 'button';
          jumpBtn.append(document.createTextNode(`${label} `), svg(PATH_OPEN, 16));
          jumpBtn.addEventListener('click', (e) => {
            e.stopPropagation();
            if (item.who === 'seimei') nav.go('chat');
            else if (item.who === 'thread') nav.thread(item.thread_id);
            else nav.agent('worker', item.worker_id);
          });
          actions.replaceChildren(jumpBtn);
        }
      }
    },
  };
}

function patchSessions(hkey) {
  const weekLabel = harnessWeekLabel(hkey);
  dom.sessScope.sync(weekLabel);

  if (!todayData) {
    dom.sessCount.textContent = '';
    dom.splitLine.hidden = true;
    syncChildren(dom.sessList, [el('div', 'useg uempty', 'Adding up...')]);
    return;
  }

  const rows = sessionsFor(hkey, ui.scope);
  dom.sessCount.textContent = rows.length ? String(rows.length) : '';

  if (!rows.length) {
    dom.splitLine.hidden = true;
    const msg = ui.scope === 'day' ? 'No sessions today' : `No sessions in ${weekLabel.toLowerCase()}`;
    syncChildren(dom.sessList, [el('div', 'useg uempty', msg)]);
    return;
  }

  const totalUsd = rows.reduce((a, r) => a + Number(r.usd || 0), 0);
  const yoursUsd = rows.filter((r) => r.who === 'yours').reduce((a, r) => a + Number(r.usd || 0), 0);
  const agentsUsd = Math.max(0, totalUsd - yoursUsd);
  dom.splitLine.hidden = false;
  dom.splitLeft.replaceChildren(el('b', null, usd(yoursUsd)), document.createTextNode(' yours'));
  dom.splitRight.replaceChildren(el('b', null, usd(agentsUsd)), document.createTextNode(' agents'));

  // Only collapse behind a Show all button when more than 1 row would be hidden.
  const shouldCollapse = !ui.showAllSessions && rows.length > SESSION_LIMIT + 1;
  const visible = shouldCollapse ? rows.slice(0, SESSION_LIMIT) : rows;
  const nodes = [];
  const activeIds = new Set();

  for (const s of visible) {
    const key = `${hkey}:${ui.scope}:${s.id || s.name}`;
    let item = dom.sessItems.get(key);
    if (!item) {
      item = createSessionNode(s);
      dom.sessItems.set(key, item);
    }
    item.update(s, totalUsd, weekLabel, ui.openSession === s.id);
    activeIds.add(key);
    nodes.push(item.el);
  }
  for (const k of [...dom.sessItems.keys()]) if (!activeIds.has(k)) dom.sessItems.delete(k);

  if (shouldCollapse) {
    if (!dom.sessMore) {
      const seg = el('div', 'useg');
      const btn = el('button', 'usmore sl');
      btn.type = 'button';
      btn.addEventListener('click', () => {
        ui.showAllSessions = true;
        patchSessions(activeHarness());
      });
      seg.append(btn);
      dom.sessMore = { el: seg, btn };
    }
    dom.sessMore.btn.textContent = `Show all ${rows.length} sessions`;
    nodes.push(dom.sessMore.el);
  }

  syncChildren(dom.sessList, nodes);
}

// ---------- 3. API-equivalent ----------

function periodTotals(p) {
  const models = Object.entries(p?.models || {})
    .map(([id, m]) => ({
      id,
      name: fmtModel(id),
      short: shortModel(id),
      usd: Number(m.usd || 0),
      inp: Number(m.input || 0),
      cr: Number(m.cache_read || 0),
      cw: Number(m.cache_write || 0),
      out: Number(m.output || 0),
    }))
    .sort((a, b) => b.usd - a.usd || (b.out + b.inp + b.cr) - (a.out + a.inp + a.cr));
  let out = 0, inp = 0, cr = 0, cw = 0;
  for (const m of models) {
    out += m.out;
    inp += m.inp;
    cr += m.cr;
    cw += m.cw;
  }
  return { models, out, inp, cr, cw, totalTok: out + inp + cr + cw };
}

function fillModelBreakdown(box, p, unpriced) {
  const total = Number(p.usd || 0) || 1;
  const rows = p.models.map((m) => {
    const share = Math.round((m.usd / total) * 100);
    const mTok = m.inp + m.cr + m.cw + m.out;
    const row = el('div', 'upmrow');
    const top = el('div', 'upmrow-top');
    const nm = el('span', 'upmrow-name');
    nm.append(el('b', null, m.name), el('small', null, `${share}%`));
    top.append(nm, el('span', null, usd(m.usd)));
    const sub = el('div', 'upmrow-sub');
    sub.append(
      el('span', null, `${tok(mTok)} tok`),
      el('span', null, `${tok(m.out)} out`),
      el('span', null, `${tok(m.inp)} in`),
    );
    if (m.cr > 0) sub.append(el('span', null, `${tok(m.cr)} read`));
    if (m.cw > 0) sub.append(el('span', null, `${tok(m.cw)} write`));
    row.append(top, sub);
    return row;
  });
  if (unpriced?.length) {
    rows.push(el('div', 'upmrow-sub', `Unpriced models counted as $0: ${unpriced.join(', ')}`));
  }
  box.replaceChildren(...rows);
}

function getCostFor(hkey) {
  if (!costData) return null;
  if (costData.by_harness?.[hkey]) return costData.by_harness[hkey];
  if (costData.harness === hkey) return costData;
  return null;
}

function createWeekHeroNode() {
  const seg = el('div', 'useg');
  const btn = el('button', 'uybtn sl');
  btn.type = 'button';
  const top = el('span', 'uytop');
  const main = el('span', 'uymain');
  const lbl = el('span', 'uylbl');
  const val = el('span', 'uyval');
  main.append(lbl, val);
  const right = el('span', 'uyright');
  const proj = el('span', 'uyproj');
  const pLbl = el('span', 'uyplbl');
  const pVal = el('span', 'uypval');
  proj.append(pLbl, pVal);
  const chev = expandChevron();
  right.append(proj, chev);
  top.append(main, right);
  const foot = el('span', 'uyield-foot');
  const footLeft = el('span');
  const footModels = el('span', 'uymodels');
  foot.append(footLeft, footModels);
  btn.append(top, foot);
  const modelsBox = el('div', 'upmodels');
  modelsBox.hidden = true;
  seg.append(btn, modelsBox);

  let expandable = false;
  btn.addEventListener('click', () => {
    if (!expandable) return;
    ui.openPeriod = ui.openPeriod === 'week' ? null : 'week';
    patchApi(activeHarness());
  });

  return {
    el: seg,
    update(hc, weekLabel) {
      const wk = hc.week || { usd: 0, models: {}, unpriced: [] };
      const stats = periodTotals(wk);
      expandable = stats.models.length > 1;
      const isOpen = expandable && ui.openPeriod === 'week';
      seg.classList.toggle('open', isOpen);
      btn.classList.toggle('static', !expandable);
      btn.tabIndex = expandable ? 0 : -1;
      if (expandable) btn.setAttribute('aria-expanded', String(isOpen));
      else btn.removeAttribute('aria-expanded');
      chev.toggleAttribute('hidden', !expandable);

      lbl.textContent = weekLabel;
      val.textContent = usd(wk.usd);

      const y = hc.yield || {};
      const wkUtil = typeof y.weekly_utilization === 'number' ? y.weekly_utilization : null;
      const canProj = wkUtil !== null && wkUtil >= 0.05 && typeof y.at_100_pct === 'number';

      if (wkUtil === null) {
        pLbl.textContent = 'Volume';
        pVal.textContent = `${tok(stats.totalTok)} tok`;
        pVal.className = 'uypval muted';
        footLeft.textContent = `${tok(stats.out)} out, ${tok(stats.inp + stats.cr + stats.cw)} in`;
      } else if (canProj) {
        pLbl.textContent = 'At 100%';
        pVal.textContent = `~${usd(y.at_100_pct)}`;
        pVal.className = 'uypval';
        footLeft.textContent = `~${usd(y.per_pct)} per 1%`;
      } else {
        pLbl.textContent = 'Full-week estimate';
        pVal.textContent = 'After 5% used';
        pVal.className = 'uypval muted';
        footLeft.textContent = `${fmtPct(wkUtil)} of weekly`;
      }

      if (expandable && !isOpen) {
        const tot = Number(wk.usd || 0) || 1;
        footModels.textContent = stats.models.map((m) => `${Math.round((m.usd / tot) * 100)}% ${m.short}`).join(', ');
        footModels.hidden = false;
      } else {
        footModels.textContent = '';
        footModels.hidden = true;
      }

      modelsBox.hidden = !isOpen;
      if (isOpen) fillModelBreakdown(modelsBox, { usd: wk.usd, models: stats.models }, wk.unpriced);
    },
  };
}

function createPeriodNode(periodKey) {
  const seg = el('div', 'useg');
  const btn = el('button', 'upbtn sl');
  btn.type = 'button';
  const left = el('span', 'upleft');
  const titleEl = el('b');
  const sinceEl = el('small');
  left.append(titleEl, sinceEl);
  const right = el('span', 'upright');
  const amtEl = el('span', 'upamt');
  const tokEl = el('small');
  right.append(amtEl, tokEl);
  const chev = expandChevron();
  btn.append(left, right, chev);
  const modelsBox = el('div', 'upmodels');
  modelsBox.hidden = true;
  seg.append(btn, modelsBox);

  let expandable = false;
  btn.addEventListener('click', () => {
    if (!expandable) return;
    ui.openPeriod = ui.openPeriod === periodKey ? null : periodKey;
    patchApi(activeHarness());
  });

  return {
    el: seg,
    update(label, since, p) {
      const stats = periodTotals(p);
      expandable = stats.models.length > 1;
      const isOpen = expandable && ui.openPeriod === periodKey;
      seg.classList.toggle('open', isOpen);
      btn.classList.toggle('static', !expandable);
      btn.tabIndex = expandable ? 0 : -1;
      if (expandable) btn.setAttribute('aria-expanded', String(isOpen));
      else btn.removeAttribute('aria-expanded');
      chev.toggleAttribute('hidden', !expandable);

      titleEl.textContent = label;
      sinceEl.textContent = since;
      sinceEl.hidden = !since;
      amtEl.textContent = usd(p?.usd || 0);
      tokEl.textContent = `${tok(stats.totalTok)} tok`;

      modelsBox.hidden = !isOpen;
      if (isOpen) fillModelBreakdown(modelsBox, { usd: p?.usd || 0, models: stats.models }, p?.unpriced);
    },
  };
}

function patchApi(hkey) {
  const hc = getCostFor(hkey);
  if (!costData) {
    dom.apiSec.hidden = false;
    dom.apiSince.textContent = '';
    dom.apiFootLeft.textContent = '';
    syncChildren(dom.apiList, [el('div', 'useg uempty', 'Adding up...')]);
    return;
  }
  if (!hc || !hc.all?.messages) {
    dom.apiSec.hidden = true;
    return;
  }
  dom.apiSec.hidden = false;
  const weekLabel = hc.has_weekly_quota ? 'Quota week' : '7 days';
  dom.apiSince.textContent = hc.has_weekly_quota ? sinceDayLabel(hc.week_start) : sinceDateLabel(hc.week_start);

  let wHero = dom.apiItems.get('week');
  if (!wHero) {
    wHero = createWeekHeroNode();
    dom.apiItems.set('week', wHero);
  }
  let dRow = dom.apiItems.get('day');
  if (!dRow) {
    dRow = createPeriodNode('day');
    dom.apiItems.set('day', dRow);
  }
  let aRow = dom.apiItems.get('all');
  if (!aRow) {
    aRow = createPeriodNode('all');
    dom.apiItems.set('all', aRow);
  }

  wHero.update(hc, weekLabel);
  dRow.update('Today', sinceDayLabel(hc.day_start), hc.day);
  aRow.update('All time', sinceDateLabel(hc.first_ts), hc.all);

  syncChildren(dom.apiList, [wHero.el, dRow.el, aRow.el]);
  dom.apiFootLeft.textContent = hc.estimated
    ? 'Estimated at published API rates'
    : `Prices of ${hc.prices_checked || costData.prices_checked}`;
}

// ---------- 4. Cache ----------

function ttlDisplay(c) {
  if (c.ttl_kind === 'explicit') {
    const sec = Number(c.explicit_ttl_sec || 0);
    if (sec >= 3600) return { label: 'TTL', val: '1h', note: 'From 1h cache writes' };
    if (sec > 0) return { label: 'TTL', val: '5m', note: 'From 5m cache writes' };
    return { label: 'TTL', val: 'None', note: 'No cache writes yet' };
  }
  const med = c.observed_median_sec;
  const minM = c.min_miss_sec;
  const maxH = c.max_hit_sec;
  const val = med != null ? `~${fmtDur(med)} median` : maxH != null ? `>${fmtDur(maxH)}` : 'Measuring';
  let note = 'Not enough gaps yet';
  if (minM != null && maxH != null) {
    const lo = Math.min(minM, maxH);
    const hi = Math.max(minM, maxH);
    note = lo === hi ? `${fmtDur(lo)} observed` : `${fmtDur(lo)} to ${fmtDur(hi)} range`;
  } else if (maxH != null) {
    note = `Survived up to ${fmtDur(maxH)}`;
  } else if (minM != null) {
    note = `Missed after ${fmtDur(minM)}`;
  }
  return { label: 'TTL (LRU)', val, note };
}

function ensureCacheNodes() {
  if (dom.cacheCard) return;

  // Hero card
  const card = el('div', 'useg uccard');
  const top = el('div', 'uccard-top');
  const hit = el('div', 'uchit');
  const hitValWrap = el('div', 'uchit-val');
  const hitStrong = el('strong');
  hitValWrap.append(hitStrong);
  hit.append(el('span', 'uclbl', 'Hit rate'), hitValWrap);
  const save = el('div', 'ucsave');
  const saveStrong = el('strong');
  save.append(el('span', null, 'Saved'), saveStrong);
  top.append(hit, save);
  const ttlRow = el('div', 'ucttl-row');
  const ttlLeft = el('span', 'ucttl-l');
  const ttlLbl = el('span');
  const ttlVal = el('b');
  ttlLeft.append(ttlLbl, ttlVal);
  const ttlNote = el('small');
  ttlRow.append(ttlLeft, ttlNote);
  card.append(top, ttlRow);
  dom.cacheCard = { el: card, hitStrong, saveStrong, ttlLbl, ttlVal, ttlNote };

  // Invalidations row
  const invSeg = el('div', 'useg');
  const invBtn = el('button', 'ucwin-btn sl');
  invBtn.type = 'button';
  const invLeft = el('span', 'ucwin-l');
  const invSub = el('small');
  invLeft.append(el('b', null, 'Invalidations'), invSub);
  const invSum = el('span', 'ucwin-sum');
  invBtn.append(invLeft, invSum, expandChevron());
  const invBody = el('div', 'ucinv-body');
  invBody.hidden = true;
  const causeGrid = el('div', 'ucause-grid');
  causeGrid.setAttribute('aria-label', 'Invalidation causes');
  invBody.append(causeGrid);
  invSeg.append(invBtn, invBody);
  invBtn.addEventListener('click', () => {
    ui.cacheInvOpen = !ui.cacheInvOpen;
    patchCache(activeHarness());
  });
  dom.invWrap = { el: invSeg, btn: invBtn, invSub, invSum, invBody, causeGrid };

  // Low-cache sessions row
  const flagSeg = el('div', 'useg');
  const flagBtn = el('button', 'ucwin-btn sl');
  flagBtn.type = 'button';
  const flagTitle = el('b');
  const flagSum = el('span', 'ucwin-sum');
  flagBtn.append(flagTitle, flagSum, expandChevron());
  const flagBody = el('div', 'ucwin-body');
  flagBody.hidden = true;
  flagSeg.append(flagBtn, flagBody);
  flagBtn.addEventListener('click', () => {
    ui.cacheFlagOpen = !ui.cacheFlagOpen;
    patchCache(activeHarness());
  });
  dom.flagWrap = { el: flagSeg, btn: flagBtn, flagTitle, flagSum, flagBody };
}

function patchCache(hkey) {
  const hc = getCostFor(hkey);
  const cacheObj = hc?.cache?.[ui.cacheScope];
  if (!costData || !hc?.cache) {
    dom.cacheSec.hidden = true;
    return;
  }
  dom.cacheSec.hidden = false;
  dom.cacheScope.sync(harnessWeekLabel(hkey));
  ensureCacheNodes();

  const c = cacheObj || {
    ttl_kind: hc.cache.ttl_kind || 'lru',
    hit_rate: 0,
    saved_usd: 0,
    continuing_turns: 0,
    rebuilds: 0,
    invalidation_rate: 0,
    causes: { ttl: 0, idle: 0, mid_context: 0, compact: 0, eviction: 0 },
    flagged_sessions: [],
  };

  const hitPct = Math.round(Number(c.hit_rate || 0) * 100);
  const heroTone = c.continuing_turns > 0 || hitPct > 0 ? cacheCardTone(hitPct) : 'ok';
  const invPct = Math.round(Number(c.invalidation_rate || 0) * 100);
  const invTone = invPct >= 20 ? 'bad' : invPct >= 10 ? 'warn' : 'ok';

  dom.cacheCard.hitStrong.textContent = `${hitPct}%`;
  dom.cacheCard.hitStrong.className = heroTone !== 'ok' ? heroTone : '';
  dom.cacheCard.saveStrong.textContent = `~${usd(Math.round(Number(c.saved_usd || 0)))}`;
  const ttl = ttlDisplay(c);
  dom.cacheCard.ttlLbl.textContent = ttl.label;
  dom.cacheCard.ttlVal.textContent = ttl.val;
  dom.cacheCard.ttlNote.textContent = ttl.note;

  // Invalidations row
  dom.invWrap.el.classList.toggle('open', ui.cacheInvOpen);
  dom.invWrap.btn.setAttribute('aria-expanded', String(ui.cacheInvOpen));
  dom.invWrap.invSub.textContent = `${invPct}% of turns`;
  dom.invWrap.invSub.className = invTone !== 'ok' ? invTone : '';

  const causes = c.causes || {};
  const firstCause = c.ttl_kind === 'explicit'
    ? { k: 'ttl', label: 'TTL', n: Number(causes.ttl || 0) }
    : { k: 'idle', label: 'idle', n: Number(causes.idle || 0) };
  const causeList = [
    firstCause,
    { k: 'mid', label: 'mid-context', n: Number(causes.mid_context || 0) },
    { k: 'compact', label: 'compact', n: Number(causes.compact || 0) },
    { k: 'evict', label: 'eviction', n: Number(causes.eviction || 0) },
  ];

  const hotMid = invTone !== 'ok' && causeList[1].n >= 10;
  if (hotMid) {
    dom.invWrap.invSum.replaceChildren(el('span', invTone, `${causeList[1].n} mid-context`));
  } else {
    const rb = Number(c.rebuilds || 0);
    dom.invWrap.invSum.textContent = `${rb} ${rb === 1 ? 'rebuild' : 'rebuilds'}`;
  }
  dom.invWrap.invBody.hidden = !ui.cacheInvOpen;
  if (ui.cacheInvOpen) {
    dom.invWrap.causeGrid.replaceChildren(...causeList.map((item) => {
      const ct = item.k === 'mid' && item.n >= 10 ? (heroTone === 'bad' ? 'bad' : 'warn') : '';
      const cell = el('div', `ucause-cell${ct ? ` ${ct}` : ''}`);
      cell.append(el('b', null, String(item.n)), el('span', null, item.label));
      return cell;
    }));
  }

  const nodes = [dom.cacheCard.el, dom.invWrap.el];

  // Low-cache sessions row (shown only when > 0 flagged sessions in active Cache scope)
  const flagged = (c.flagged_sessions || []).map((f) => {
    const pct = Math.round(Number(f.hit_rate || 0) * 100);
    return { ...f, pct, tone: sessionCacheTone(pct) };
  });
  if (flagged.length) {
    dom.flagWrap.el.classList.toggle('open', ui.cacheFlagOpen);
    dom.flagWrap.btn.setAttribute('aria-expanded', String(ui.cacheFlagOpen));
    dom.flagWrap.flagTitle.textContent = `${flagged.length} low-cache ${flagged.length === 1 ? 'session' : 'sessions'}`;
    dom.flagWrap.flagTitle.className = flagged[0].tone;
    dom.flagWrap.flagSum.textContent = `${flagged[0].name} ${flagged[0].pct}%`;
    dom.flagWrap.flagBody.hidden = !ui.cacheFlagOpen;
    if (ui.cacheFlagOpen) {
      dom.flagWrap.flagBody.replaceChildren(...flagged.map((f) => {
        const b = el('button', 'ucflag-btn sl');
        b.type = 'button';
        const fl = el('span', 'ufl');
        fl.append(el('b', null, f.name), el('small', null, fmtModel(f.model)));
        const fr = el('span', 'ufr');
        fr.append(el('strong', f.tone, `${f.pct}%`), jumpChevron());
        b.append(fl, fr);
        b.addEventListener('click', () => {
          const inSame = sessionsFor(hkey, ui.cacheScope).some((s) => s.id === f.id);
          ui.scope = inSame ? ui.cacheScope : (ui.cacheScope === 'day' ? 'week' : 'day');
          ui.showAllSessions = true;
          ui.openSession = f.id;
          patchSessions(hkey);
          document.getElementById(`sess-${f.id}`)?.scrollIntoView({ behavior: 'smooth', block: 'center' });
        });
        return b;
      }));
    }
    nodes.push(dom.flagWrap.el);
  }

  syncChildren(dom.cacheGrp, nodes);
}

// Reconcile a container's children in place without detaching already-mounted nodes.
function syncChildren(parent, next) {
  const nextSet = new Set(next);
  for (const child of [...parent.children]) {
    if (!nextSet.has(child)) child.remove();
  }
  for (let i = 0; i < next.length; i++) {
    if (parent.children[i] !== next[i]) {
      parent.insertBefore(next[i], parent.children[i] || null);
    }
  }
}

// ---------- shared export for agents.js details sheet ----------

export function metricFacts(m) {
  const t = m.tokens || {};
  const by = m.followups_by || {};
  const from = [by.seimei && `${by.seimei} from seimei`, by.user && `${by.user} from you`].filter(Boolean);
  const times = m.followups === 1 ? 'Once' : `${m.followups} times`;
  const rounds = [
    m.followups ? `${times} (${from.join(', ')})` : 'Never',
    m.asks && `${m.asks} ${m.asks === 1 ? 'question' : 'questions'}`,
  ].filter(Boolean).join(', ');
  const tokParts = [
    `${tok(t.input || 0)} in`,
    `${tok(t.cache_read || 0)} cache read`,
    t.cache_write ? `${tok(t.cache_write)} cache write` : null,
    `${tok(t.output || 0)} out`,
  ].filter(Boolean).join(', ');
  return [
    ['Cost', `${usd(m.usd || 0)}${m.adopted ? ', with its time as your session' : ''}`],
    ['Tokens', tokParts],
    ['Time', `${fmtDur(m.wall || 0)}, busy ${fmtDur(m.busy || 0)}`],
    ['Reopened', rounds],
    ...(m.tunes?.length ? [['Changes', m.tunes.map((x) => `${x.what} at ${clock(x.t)}`).join(', ')]] : []),
  ];
}
