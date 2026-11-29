// The Usage tab: the agent's rate-limit windows, today's tokens, and the API-price equivalent; its ring is the tab's icon.
import { $, S, hooks, el, svg, clock, getJSON, home, ICON } from './util.js';

const page = $('usage');
const WINDOWS = [['five_hour', '5-hour'], ['seven_day', 'Weekly']];
const WINDOW_NAMES = Object.fromEntries(WINDOWS);

// Usage is neutral; the error tone only near the limit
export const tone = (u) => (u >= 0.9 ? 'bad' : u >= 0.8 ? 'warn' : 'ok');
export const fmtPct = (u) => `${(Number(u || 0) * 100).toFixed(2)}%`;
const tokens = (n) => (n >= 1e9 ? `${(n / 1e9).toFixed(1)}B` : n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${Math.round(n / 1e3)}k` : `${n}`);

function windowList(h) {
  const win = h?.windows;
  if (!win) return [];
  if (h.source) {
    return Object.entries(win).filter(([, w]) => w && typeof w.utilization === 'number')
      .map(([key, w]) => [key, w.label || WINDOW_NAMES[key] || key, w]);
  }
  const out = [];
  const seen = new Set();
  for (const [key, label] of WINDOWS) {
    const w = win[key];
    if (!w) continue;
    seen.add(key);
    out.push([key, w.label || label, w]);
  }
  for (const [key, w] of Object.entries(win)) {
    if (!seen.has(key) && w?.label && typeof w.utilization === 'number') out.push([key, w.label, w]);
  }
  return out;
}

// ---------- the harness picker: All, or one harness's quota, sessions and spend ----------

const PICK = 'seimei.usage-harness';
let pick = 'all';
try { pick = localStorage.getItem(PICK) || 'all'; } catch {}

// Every harness with a reading or tokens today, the dispatcher's first, with its name.
function harnesses() {
  const out = new Map();
  for (const [k, h] of Object.entries(S.usage?.by_harness || {})) out.set(k, h.title || k);
  for (const [k, h] of Object.entries(today?.harnesses || {})) if (!out.has(k)) out.set(k, h.title || k);
  if (cost?.harness && cost.all?.messages && !out.has(cost.harness)) out.set(cost.harness, cost.harness);
  return out;
}

function picker(list, active) {
  const box = el('div', 'hsel');
  box.setAttribute('role', 'radiogroup');
  box.setAttribute('aria-label', 'Harness');
  for (const [k, title] of [['all', 'All'], ...list]) {
    const b = el('button', `sl${active === k ? ' on' : ''}`, title);
    b.type = 'button';
    b.setAttribute('role', 'radio');
    b.setAttribute('aria-checked', String(active === k));
    b.addEventListener('click', () => {
      pick = k;
      try { localStorage.setItem(PICK, k); } catch {}
      renderUsage();
    });
    box.append(b);
  }
  return box;
}

const activePick = (list = harnesses()) => (pick !== 'all' && list.has(pick) ? pick : 'all');
const shows = (k, active = activePick()) => active === 'all' || active === k;

let usageAt = 0;
async function loadUsage() {
  if (Date.now() - usageAt < 15000) return;
  usageAt = Date.now();
  const r = await getJSON('api/usage');
  if (r?.type === 'usage') setUsage(r);
}

function resetText(t) {
  const d = new Date(t * 1000);
  const mins = Math.max(0, Math.round((t * 1000 - Date.now()) / 60000));
  const left = mins < 60 ? `${mins} min` : mins < 2880 ? `${Math.floor(mins / 60)} h ${mins % 60} min` : `${Math.round(mins / 1440)} days`;
  const at = d.toDateString() === new Date().toDateString() ? clock(t)
    : d.toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' });
  return `Resets ${at}, in ${left}`;
}

export function setUsage(u) {
  S.usage = u;
  hooks.chrome();
  if (S.tab === 'usage') renderUsage();
}

function meter(label, w) {
  const pct = Math.max(0, Number(w.utilization || 0) * 100);
  const m = el('div', `meter ${tone(w.utilization)}`);
  const top = el('div', 'top');
  top.append(el('b', null, label), el('span', 'pct', fmtPct(w.utilization)));
  const bar = el('div', 'bar-track');
  const fill = el('i');
  fill.style.width = `${Math.min(pct, 100).toFixed(2)}%`;
  bar.append(fill);
  m.append(top, bar, el('span', 'sub', w.resets_at > 0 ? resetText(w.resets_at) : ''));
  return m;
}

export function renderUsage() {
  const usage = S.usage;
  const list = harnesses();
  const active = activePick(list);
  const body = [];
  if (list.size > 1) body.push(picker(list, active));
  // A server without by_harness has one set of windows.
  const by = usage?.by_harness || (usage?.windows ? { [usage.harness || '']: usage } : {});
  const shown = Object.entries(by).filter(([k]) => shows(k, active));
  for (const [k, h] of shown) {
    const windows = windowList(h);
    if (!windows.length) continue;
    const group = el('div', 'quota');
    if (shown.length > 1) group.append(el('h3', 'usage-h', h.title || k));
    for (const [, label, w] of windows) group.append(meter(label, w));
    if (h.updated) group.append(el('p', 'usage-note', h.source ? `Updated ${clock(h.updated)} · ${h.title || k}` : `Updated ${clock(h.updated)}`));
    body.push(group);
  }
  if (!body.some((b) => b.classList.contains('quota'))) body.push(el('p', 'usage-note', 'No usage yet'));
  body.push(todaySection());
  // Hidden once loaded empty: a server whose sessions all run on harnesses without prices.
  if (shows(cost?.harness ?? '', active) && (!cost || cost.all.messages)) body.push(costSection());
  body.push(metricsSection());
  page.replaceChildren(...body);
  loadUsage();
  loadToday();
  loadCost();
  loadMetrics();
}

// ---------- today: every session on this server, seimei's and the user's own ----------

let today = null;
let todayAt = 0;
let todayAll = false;
const WHO = { yours: 'yours', seimei: 'seimei', shikigami: 'shikigami', thread: 'side thread' };

async function loadToday() {
  if (Date.now() - todayAt < 15000) return;
  todayAt = Date.now();
  const r = await getJSON('api/usage/today');
  if (r?.type !== 'usage_today') return;
  const grew = Object.keys(r.harnesses || {}).some((k) => !today?.harnesses?.[k]);
  today = r;
  if (S.tab !== 'usage') return;
  if (grew) renderUsage();
  else page.querySelector('.today')?.replaceWith(todaySection());
}

function todaySection() {
  const box = el('div', 'today');
  box.append(el('h3', 'usage-h', 'Today'));
  if (!today) {
    box.append(el('p', 'usage-note', 'Adding up…'));
    return box;
  }
  const hs = Object.entries(today.harnesses || {}).filter(([k]) => shows(k));
  const rows = (today.sessions || []).filter((r) => shows(r.harness));
  if (!rows.length) {
    box.append(el('p', 'usage-note', 'No sessions today'));
    return box;
  }
  for (const [, h] of hs) {
    const n = `${h.sessions} ${h.sessions === 1 ? 'session' : 'sessions'}`;
    const spend = h.usd != null ? ` · ${usd(h.usd)}` : '';
    box.append(el('p', 'usage-note', `${hs.length > 1 ? `${h.title} · ` : ''}${n} · ${tokens(h.output)} out · ${tokens(h.input + h.cache_read + h.cache_write)} in${spend}`));
  }
  const list = el('div', 'ulist');
  const several = hs.length > 1;
  for (const r of rows.slice(0, todayAll ? rows.length : SHOWN)) {
    const row = el('div', 'urow');
    const name = el('b', null, r.name);
    const tags = el('small', 'tags');
    tags.append(el('i', `tag ${r.who}`, WHO[r.who] || r.who));
    if (several) tags.append(el('i', 'tag', today.harnesses[r.harness]?.title || r.harness));
    name.append(tags);
    const amount = r.usd != null ? usd(r.usd) : `${r.calls} ${r.calls === 1 ? 'call' : 'calls'}`;
    row.append(name, el('time', null, amount),
      el('span', null, `${tokens(r.output)} out · ${tokens(r.input + r.cache_read + r.cache_write)} in`));
    list.append(row);
  }
  box.append(list);
  if (rows.length > SHOWN && !todayAll) {
    const more = el('button', 'btn text sl', `Show all ${rows.length}`);
    more.type = 'button';
    more.addEventListener('click', () => { todayAll = true; box.replaceWith(todaySection()); });
    box.append(more);
  }
  return box;
}

// ---------- each shikigami: what it was given, what it cost, how it went ----------

let metrics = null;
let metricsAt = 0;
let allShown = false;
const mopen = new Set();
const SHOWN = 8;

async function loadMetrics() {
  if (Date.now() - metricsAt < 15000) return;
  metricsAt = Date.now();
  const r = await getJSON('api/metrics');
  if (!r?.workers) return;
  metrics = r.workers;
  if (S.tab === 'usage') page.querySelector('.metrics')?.replaceWith(metricsSection());
}

const span = (sec) => {
  const m = Math.round(sec / 60);
  return sec < 60 ? `${Math.round(sec)} s` : m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, '0')} min`;
};

// The facts of one shikigami's run, for this list and its details sheet.
export function metricFacts(m) {
  const t = m.tokens;
  const by = [m.followups_by.seimei && `${m.followups_by.seimei} from seimei`, m.followups_by.user && `${m.followups_by.user} from you`];
  const times = m.followups === 1 ? 'Once' : `${m.followups} times`;
  const rounds = [m.followups ? `${times} (${by.filter(Boolean).join(', ')})` : 'Never', m.asks && `${m.asks} ${m.asks === 1 ? 'question' : 'questions'}`]
    .filter(Boolean).join(' · ');
  return [
    ['Cost', `${usd(m.usd)}${m.adopted ? ', with its time as your session' : ''}`],
    ['Tokens', `${tokens(t.input)} in · ${tokens(t.cache_read)} cache read · ${tokens(t.cache_write)} cache write · ${tokens(t.output)} out`],
    ['Time', `${span(m.wall)}, busy ${span(m.busy)}`],
    // Asks while it worked, messages after its first done, and whether one asked for more work.
    ['Reopened', rounds],
    // Effort, model or permissions changed on the way, oldest first.
    ...(m.tunes?.length ? [['Changes', m.tunes.map((x) => `${x.what} at ${new Date(x.t * 1000).toTimeString().slice(0, 5)}`).join(' · ')]] : []),
  ];
}

function metricsSection() {
  const box = el('div', 'metrics');
  box.append(el('h3', 'usage-h', 'Shikigami'));
  if (!metrics) {
    box.append(el('p', 'usage-note', 'Adding up…'));
    return box;
  }
  // A server without harness keys shows every shikigami.
  const mine = metrics.filter((m) => !m.harness || shows(m.harness));
  if (!mine.length) {
    box.append(el('p', 'usage-note', 'No shikigami yet'));
    return box;
  }
  const finished = mine.filter((m) => m.first_done);
  const total = mine.reduce((a, m) => a + m.usd, 0);
  box.append(el('p', 'usage-note', `${usd(total)} in all · ${finished.filter((m) => m.reopened).length} of ${finished.length} reopened`));
  const list = el('div', 'ulist');
  for (const m of allShown ? mine : mine.slice(0, SHOWN)) {
    const row = el('button', `crow sl${mopen.has(m.id) ? ' open' : ''}`);
    row.type = 'button';
    const chev = svg(ICON.chev, 18);
    chev.classList.add('chev');
    const how = [MODEL(m.model || ''), m.effort, m.context, span(m.wall), m.state === 'asking' ? 'question' : m.state, m.reopened ? 'reopened' : '']
      .filter(Boolean).join(' · ');
    row.append(el('b', null, m.name), el('span', 'amt', usd(m.usd)), chev, el('small', null, how));
    const facts = el('dl', 'kv mfacts');
    facts.hidden = !mopen.has(m.id);
    for (const [k, v] of [['Folder', home(m.cwd)], ...metricFacts(m).slice(1)]) facts.append(el('dt', null, k), el('dd', null, v));
    row.addEventListener('click', () => {
      if (mopen.has(m.id)) mopen.delete(m.id);
      else mopen.add(m.id);
      row.classList.toggle('open');
      facts.hidden = !facts.hidden;
    });
    list.append(row, facts);
  }
  box.append(list);
  if (mine.length > SHOWN && !allShown) {
    const more = el('button', 'btn text sl', `Show all ${mine.length}`);
    more.type = 'button';
    more.addEventListener('click', () => { allShown = true; box.replaceWith(metricsSection()); });
    box.append(more);
  }
  return box;
}

// ---------- what the tokens would cost at API prices ----------

let cost = null;
let costAt = 0;
const open = new Set();
// Cents only below $100: past that they are noise.
const usd = (n) => `$${n >= 100 ? Math.round(n).toLocaleString('en-US') : n.toFixed(2)}`;
const MODEL = (k) => k.replace(/^claude-/, '').replace(/-(\d+)-(\d+)$/, ' $1.$2').replace(/-(\d+)$/, ' $1')
  .replace(/^./, (c) => c.toUpperCase());

async function loadCost() {
  if (Date.now() - costAt < 15000) return;
  costAt = Date.now();
  const r = await getJSON('api/cost');
  if (!r?.all) return;
  const had = harnesses().has(r.harness);
  cost = r;
  if (S.tab !== 'usage') return;
  const old = page.querySelector('.cost');
  if (!had && r.harness && r.all.messages) renderUsage();
  else if (old) old.replaceWith(costSection());
  else if (shows(cost.harness)) renderUsage();
}

function costSection() {
  const box = el('div', 'cost');
  const list0 = harnesses();
  box.append(el('h3', 'usage-h', list0.size > 1 && cost?.harness ? `At API prices · ${list0.get(cost.harness) || cost.harness}` : 'At API prices'));
  if (!cost) {
    box.append(el('p', 'usage-note', 'Adding up…'));
    return box;
  }
  const since = new Date(cost.week_start * 1000).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' });
  const list = el('div', 'ulist');
  for (const [key, label, sub] of [['day', 'Today', ''], ['week', 'This week', `Since ${since}`], ['all', 'All time', '']]) {
    const p = cost[key];
    const row = el('button', `crow sl${open.has(key) ? ' open' : ''}`);
    row.type = 'button';
    const chev = svg(ICON.chev, 18);
    chev.classList.add('chev');
    row.append(el('b', null, label), el('span', 'amt', usd(p.usd)), chev,
      el('small', null, [sub, `${p.messages.toLocaleString('en-US')} API calls`].filter(Boolean).join(' · ')));
    const models = el('div', 'cmodels');
    models.hidden = !open.has(key);
    for (const [m, v] of Object.entries(p.models).sort((a, b) => b[1].usd - a[1].usd)) {
      const r = el('div', 'cmodel');
      r.append(el('span', null, MODEL(m)), el('span', 'amt', usd(v.usd)),
        el('small', null, `${tokens(v.output)} out · ${tokens(v.input)} in · ${tokens(v.cache_read)} cache read · ${tokens(v.cache_write)} cache write`));
      models.append(r);
    }
    if (p.unpriced.length) models.append(el('p', 'usage-note', `No price for ${p.unpriced.join(', ')}, counted as $0`));
    row.addEventListener('click', () => {
      if (open.has(key)) open.delete(key);
      else open.add(key);
      row.classList.toggle('open');
      models.hidden = !models.hidden;
    });
    list.append(row, models);
  }
  box.append(list, el('p', 'usage-note',
    `Prices of ${cost.prices_checked}. This server only.`));
  return box;
}
