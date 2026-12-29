// Shikigami and the user's own agent sessions: the Agents list, and the full-screen page of one of them.
import { $, h, svg, svgEl, patch, ICON } from './dom.js';
import { S, hooks, brand, clock, at as atTime, duration, home, humanEffort, humanModel, harnessModels, harnessEfforts,
  harnessLabel, short, when, getJSON, postJSON, finePointer, keep, wearShape, enter, leave, flash, fmtUsd,
  autosizeField, plural, cap, pageFocused, syncRelativeTimer, resyncRelativeTimer } from './core.js';
import { sheet, showSheet, closeSheet, sheetSeg, sheetForm, ask, createArchiveView, empty, sheetMenu,
  snack } from './ui.js';
import { Renderer, doing as doingPhrase, elapsed, unobserveClips } from './chat.js';
import { md, mdInline } from './md.js';
import { current as themeNow } from './theme.js';
import { THR, threadDetails, sendSheet, threadSeen } from './threads.js';

const page = $('agents'), sp = $('spage');
const ACTIVE = new Set(['starting', 'running', 'asking']);

function stateText(w) {
  const at = atTime(w.updated);
  const since = at.replace(/^at /, '').replace(/^on /, '');
  return {
    queued: 'Queued', blocked: `Blocked ${at}`, starting: 'Starting', running: `Working since ${since}`, asking:
      'Needs you',
    done: `Finished ${at}`, failed: `Failed ${at}`, stopped: `Stopped ${at}`, interrupted: `Interrupted ${at}`,
    laptop: `In a terminal on the server since ${since}`, released: `Your session since ${since}`,
  }[w.state] || w.state;
}
function workerLine(w) {
  const d = w.doing;
  if (!d) return w.state === 'starting' ? 'Starting' : '';
  if (d.text) return d.text;
  if (d.name === 'Bash' && d.summary) return d.summary;
  return d.summary ? `${cap(doingPhrase(d.name))}: ${d.summary}` : cap(doingPhrase(d.name));
}
function sessionLine(d) {
  if (!d) return '';
  const what = d.tool === 'Bash' ? d.what : `${doingPhrase(d.tool)}: ${d.what}`;
  return `${d.tool === 'Bash' ? what : cap(what)}${d.since ? `, ${elapsed(d.since).split(' ')[0]}` : ''}`;
}

const SEEN = 'seimei.seen';
let seen = {};
try { seen = JSON.parse(localStorage.getItem(SEEN) || '{}'); } catch {}
const saveSeen = () => { try { localStorage.setItem(SEEN, JSON.stringify(seen)); } catch {} };
export function setSessions(list) {
  let fresh = false;
  for (const s of list) {
    if (!(s.session_id in seen)) { seen[s.session_id] = s.status === 'busy' ? 0 : s.active; fresh = true; }
  }
  if (fresh) saveSeen();
  S.sessions = list;
  changed();
  if (P?.kind === 'session') {
    const s = list.find((x) => x.pid === P.id);
    if (s) { P.row = s; head(); }
  }
}
function markSeen(s) { seen[s.session_id] = s.active; saveSeen(); }

let all = null, allFetch = 0, showAll = false;
export function setWorkers(ev) {
  S.workers = ev.list;
  S.workersTotal = ev.total ?? S.workersTotal;
  if (P?.kind === 'worker') {
    const w = S.workers.find((x) => x.id === P.id);
    if (w) { P.row = { ...P.row, ...w }; head(); }
  }
  if (S.tab === 'agents') refreshAll();
  changed();
}
async function refreshAll() {
  const now = Date.now();
  if (now - allFetch < 2000) return;
  allFetch = now;
  const r = await getJSON('api/workers');
  if (r) { all = r.workers; renderAgents(); }
}

const TINTS = ['#89b4fa', '#a6e3a1', '#94e2d5', '#cba6f7', '#f5c2e7', '#b4befe', '#f9e2af', '#74c7ec', '#eba0ac',
  '#fab387'];
function tint(project) {
  if (!project) return themeNow?.['text-3'] || '#a6adc8';
  const tints = themeNow?.tints || TINTS;
  let h = 0;
  for (const c of project) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return tints[h % tints.length];
}
const RAW_SESSION_NAME = /^(?:(vibe|dsh) [0-9a-f]{6,}|pid \d+)$/i;
function sessionDisplayName(raw, project, kind) {
  const s = (raw || '').trim();
  if (!RAW_SESSION_NAME.test(s)) return { name: raw, rawFallback: false };
  const base = (kind || s.split(' ')[0] || 'session').trim().toLowerCase();
  const label = base.charAt(0).toUpperCase() + base.slice(1);
  return { name: project ? `${project} (${label})` : `Untitled ${label}`, rawFallback: true };
}
function fromWorker(w) {
  const hasCard = w.card != null && w.card !== '';
  const asking = w.state === 'asking' || hasCard;
  const failed = !asking && (w.state === 'failed' || w.state === 'blocked');
  const state = asking ? 'ask' : ACTIVE.has(w.state) ? 'work' : w.state === 'queued' ? 'idle' : 'done';
  const cardLine = hasCard ? `Approval needed: ${String(w.card).replace(/^wants to /, '')}` : '';
  return {
    kind: 'worker', id: w.id, name: w.name, project: w.project, context: w.context, state, since: w.updated,
    line: asking ? (w.question || cardLine || 'Needs you') : state === 'work' ? workerLine(w) : (w.blocked_reason ||
      w.summary || stateText(w)),
    bad: failed, card: hasCard ? w.card : null, end: w.state, archived: !!w.archived, quiet: !!w.quiet, peers:
      w.can_message || [],
    harness: w.harness || '', model: w.model || '', task: w.task || '', summary: w.summary || '',
    retryable: failed || w.state === 'stopped' || w.state === 'interrupted',
    find: [w.name, w.project, w.task, w.summary, w.lock, w.blocked_reason, w.now && `${w.now.id} ${w.now.title}`],
  };
}
function fromSession(s) {
  const asking = s.question || s.status === 'waiting';
  const state = asking ? 'ask' : s.status === 'busy' ? 'work' : 'idle';
  const { name, rawFallback } = sessionDisplayName(s.name, s.project, s.kind);
  const rawLine = s.question ? (s.ask || '') : asking ? (s.waiting_text || 'Waiting on the server') : state === 'work' ?
    sessionLine(s.doing) : (s.line || '');
  const untitled = rawFallback && state === 'idle' && !rawLine;
  return {
    kind: 'session', id: s.pid, name, project: s.project, context: s.context, state, since: s.since,
    line: untitled ? 'Idle in terminal' : rawLine, fresh: state === 'idle' && !untitled && s.active > (
      seen[s.session_id] || 0) + 1,
    untitled, archived: !!s.archived, find: [name, s.name, s.project, rawLine],
  };
}
export function fromThread(t) {
  const work = t.state === 'running' || t.state === 'starting';
  const line = work ? (t.doing ? workerLine({ doing: t.doing }) : 'Working') : t.shikigami ? 'Became a shikigami' : (
    t.last || '');
  return {
    kind: 'thread', id: t.id, name: t.name, context: t.context, state: work ? 'work' : 'idle', since: t.updated, line,
    icon: THR, archived: !!t.archived, unread: t.unread || 0, fresh: t.unread > 0, sent: t.sent, find: [t.name, t.last,
      t.quote],
  };
}
let countWorkers = null, countSessions = null, countCache = { working: 0, asks: 0 };
export function agentCounts() {
  if (countWorkers === S.workers && countSessions === S.sessions) return countCache;
  countWorkers = S.workers;
  countSessions = S.sessions;
  const items = [...S.workers.map(fromWorker), ...S.sessions.map(fromSession)].filter((x) => !x.archived);
  countCache = { working: items.filter((x) => x.state === 'work').length, asks: items.filter((x) =>
    x.state === 'ask').length, failed: items.filter((x) => x.bad).length };
  return countCache;
}
function changed() {
  hooks.chrome();
  if (S.tab === 'agents') renderAgents();
}
export const sessionOpen = () => P?.kind === 'session';

const END = { stopped: ICON.end, interrupted: ICON.interrupted };
function tile(x) {
  const live = x.state !== 'done';
  const t = h('span', { class: `tile${live ? ' sh' : ''} ${x.state}${x.bad ? ' bad' : ''}`, style: { '--c': tint(
    x.project) } });
  if (live) wearShape(t, x.name);
  const icon = x.icon || (x.state === 'work' ? ICON.spark : x.state === 'ask' ? ICON.ask : x.state === 'idle' ?
    ICON.clock : x.bad ? ICON.warn : END[x.end] || ICON.check);
  t.append(svg(icon, 20));
  return t;
}
export function marked(text, q) {
  const i = q ? text.toLowerCase().indexOf(q) : -1;
  if (i < 0) return [text];
  const from = i > 40 ? text.lastIndexOf(' ', i - 24) + 1 : 0;
  return [`${from ? '…' : ''}${text.slice(from, i)}`, h('mark', null, text.slice(i, i + q.length)), text.slice(i +
    q.length)];
}
const itemsByKey = new Map();
function row(x, q = '') {
  const key = `a:${x.kind}:${x.id}`;
  itemsByKey.set(key, x);
  const top = h('span', { class: 'top' }, h('b', null, x.name));
  if (x.quiet) top.append(h('span', { class: 'tag' }, 'Quiet'));
  const t = h('time', null, x.state === 'done' ? when(x.since) : short(x.since));
  if (x.since) { t.dataset.since = String(x.since); t.dataset.fmt = x.state === 'done' ? 'when' : 'short'; }
  top.append(t);
  const unread = x.unread || (x.fresh ? 1 : 0);
  if (unread) top.append(h('span', { class: 'dcount' }, unread > 99 ? '99+' : String(unread)));
  const sub = h('span', { class: 'sub' });
  if (x.project && x.project !== x.name) {
    sub.append(h('span', { class: 'proj', style: { color: tint(x.project) } }, x.project), x.line ? ' - ' : '');
  }
  const hit = q && !x.line.toLowerCase().includes(q) && x.find.find((f) => f && f !== x.name && f.toLowerCase(
    ).includes(q));
  const line = h('span', { class: 'line' });
  const lineText = hit || x.line || (x.sent ? 'Sent' : '');
  if (q) line.append(...marked(lineText, q));
  else line.innerHTML = mdInline(lineText);
  sub.append(line);
  return h('button', { class: `agent sl ${x.state}${x.bad ? ' bad' : ''}${x.archived ? ' arch' : ''}`, type: 'button',
    dataset: { key, kind: x.kind, id: x.id } },
    tile(x), h('span', { class: 'txt' }, top, sub));
}
export function group(title, cls, items, q = '') {
  return h('section', { class: `agroup ${cls}`.trim(), dataset: { key: `g:${title}:${cls}:${q}`, patch: '' } },
    title ? h('h2', null, title) : null, ...items.map((x) => row(x, q)));
}

export const ARCH = ICON.arch;
const arch = createArchiveView({
  stateKey: 'arch', backLabel: 'Back to agents', container: page, items: archived,
  match: (x, q) => x.find.some((f) => f && f.toLowerCase().includes(q)),
  renderBody: (hits, q) => [hits.length ? group(q ? 'Matches' : '', 'done', hits, q) : empty(q ? 'No matches' :
    'Nothing archived. Idle ones move here after 12 hours.')],
  onChange: renderAgents,
});
export const archOpen = arch.isOpen;
export const closeArch = arch.close;

export async function setArchived(x, on, undo = true) {
  const path = x.kind === 'worker' ? `api/workers/${encodeURIComponent(x.id)}/archive` : x.kind === 'thread' ?
    `api/threads/${x.id}/archive` : `api/sessions/${x.id}/archive`;
  const r = await postJSON(path, { archived: on });
  if (!r.ok) return snack(r.error);
  if (on && !(P && P.kind === x.kind && String(P.id) === String(x.id))) keep.drop(`${x.kind}-${x.id}`);
  if (x.kind === 'worker') {
    S.workers = S.workers.map((w) => (w.id === x.id ? { ...w, archived: on } : w));
    if (all) all = all.map((w) => (w.id === x.id ? { ...w, archived: on } : w));
  } else if (x.kind === 'thread') {
    S.threads = S.threads.map((t) => (t.id === x.id ? { ...t, archived: on } : t));
    if (S.threadsAll) S.threadsAll = S.threadsAll.map((t) => (t.id === x.id ? { ...t, archived: on } : t));
  } else S.sessions = S.sessions.map((s) => (s.pid === x.id ? { ...s, archived: on } : s));
  if (P && P.kind === x.kind && P.id === x.id) { P.row.archived = on; head(); }
  changed();
  hooks.threads?.();
  if (undo) snack(`${on ? 'Archived' : 'Unarchived'} ${x.name}`, { label: 'Undo', run: () => setArchived(x, !on,
    false) });
}
function rowMenu(x) {
  const hint = x.archived ? null : x.kind === 'session' ? 'Keeps running. Back when it does something.' :
    'A message brings it back';
  sheetMenu(x.name, [
    { icon: ARCH, label: x.archived ? 'Unarchive' : 'Archive', hint, run: () => setArchived(x, !x.archived) },
    { icon: ICON.open, label: 'Open', run: () => openPage(x.kind, x.id) },
  ]);
}
function archived() {
  return [...(all || S.workers).filter((w) => w.archived && !ACTIVE.has(w.state) && w.state !== 'released').map(
    fromWorker),
    ...S.sessions.filter((s) => s.archived).map(fromSession)].sort((a, b) => b.since - a.since);
}

const PROJ_OPEN_KEY = 'seimei.ag.proj';
let projOpen = {};
try { projOpen = JSON.parse(localStorage.getItem(PROJ_OPEN_KEY) || '{}'); } catch {}
const peeked = new Set();
function itemRank(x) {
  if (x.state === 'ask' || x.card != null) return 0;
  if (x.bad) return 1;
  if (x.state === 'work') return 2;
  if (x.state === 'idle') return 3;
  return 4;
}
const sortItems = (a, b) => itemRank(a) - itemRank(b) || (b.since || 0) - (a.since || 0);
function projectSummary(items) {
  const counts = { ask: 0, fail: 0, work: 0, idle: 0, done: 0 };
  for (const x of items) {
    if (x.state === 'ask' || x.card != null) counts.ask++;
    else if (x.bad) counts.fail++;
    else if (x.state === 'work') counts.work++;
    else if (x.state === 'idle') counts.idle++;
    else counts.done++;
  }
  const parts = [];
  if (counts.ask) parts.push(h('span', { class: 'ps-ask' }, `${counts.ask} needs you`));
  if (counts.fail) parts.push(h('span', { class: 'ps-bad' }, `${counts.fail} failed`));
  if (counts.work) parts.push(h('span', { class: 'ps-work' }, `${counts.work} running`));
  if (counts.idle) parts.push(`${counts.idle} idle`);
  if (counts.done && parts.length < 2) parts.push(`${counts.done} done`);
  const wrap = h('span', { class: 'pgrp-sum' });
  parts.slice(0, 3).forEach((p, i) => { if (i) wrap.append(', '); wrap.append(p); });
  return wrap;
}
function agentItemRow(x) {
  const key = `${x.kind}:${x.id}`;
  const isPeek = peeked.has(key);
  const wrap = h('div', { class: `ag-item ${x.state}${x.bad ? ' bad' : ''}${isPeek ? ' peek-open' : ''}`, dataset: {
    key: `i:${key}`, patch: '' } });
  const b = row(x, '');
  const projSpan = b.querySelector('.sub .proj');
  if (projSpan) {
    const next = projSpan.nextSibling;
    if (next && next.nodeType === Node.TEXT_NODE && next.textContent === ' - ') next.remove();
    projSpan.remove();
  }
  const acts = h('div', { class: 'ag-acts', dataset: { key: `acts:${key}` } });
  if (x.line || x.task || x.summary) {
    acts.append(h('button', { class: `ag-act sl${isPeek ? ' on' : ''}`, type: 'button', 'aria-expanded': String(isPeek),
      dataset: { act: 'peek', key: `a:${key}` } }, isPeek ? 'Hide' : 'Peek'));
  }
  if (x.kind === 'worker' && x.retryable) {
    acts.append(h('button', { class: 'ag-act retry sl', type: 'button', dataset: { act: 'retry', key: `a:${key}` } },
      'Retry'));
  }
  wrap.append(h('div', { class: 'ag-main', dataset: { key: `m:${key}` } }, b, acts));
  if (isPeek) {
    const txt = x.state === 'ask' ? x.line : (x.summary || x.line || x.task || '');
    const box = h('div', { class: 'ag-peek', dataset: { key: `peek:${key}` } }, h('div', { class: 'ag-peek-md', html:
      md(txt) }));
    const meta = [x.harness && harnessLabel(x.harness), x.model && humanModel(x.model), x.context != null &&
      `${x.context}% ctx`].filter(Boolean).join(', ');
    if (meta) box.append(h('div', { class: 'ag-peek-meta' }, meta));
    wrap.append(box);
  }
  return wrap;
}

function renderAgents() {
  if (arch.isOpen()) { arch.render(); return; }
  const activeWorkers = S.workers.filter((w) => ACTIVE.has(w.state) || w.card != null);
  const activeIds = new Set(activeWorkers.map((w) => w.id));
  const finishedWorkers = (all || S.workers).filter((w) => !activeIds.has(w.id) && !w.archived &&
    w.state !== 'released').sort((a, b) => b.updated - a.updated);
  const shownFinished = showAll ? finishedWorkers : finishedWorkers.slice(0, 15);
  const items = [...activeWorkers.map(fromWorker), ...S.sessions.map(fromSession), ...shownFinished.map(
    fromWorker)].filter((x) => !x.archived);
  const byProject = new Map();
  for (const x of items) {
    const key = x.project || 'General';
    if (!byProject.has(key)) byProject.set(key, []);
    byProject.get(key).push(x);
  }
  const projects = [...byProject.entries()].map(([name, list]) => {
    list.sort(sortItems);
    return { name, list, topRank: Math.min(...list.map(itemRank)), latest: Math.max(...list.map((x) => x.since || 0)) };
  }).sort((a, b) => a.topRank - b.topRank || b.latest - a.latest);
  const parts = [];
  for (const proj of projects) {
    const urgent = proj.topRank <= 2;
    const isOpen = proj.name in projOpen ? !!projOpen[proj.name] : (urgent || projects.length <= 2);
    const sec = h('section', { class:
      `pgrp${proj.topRank === 0 ? ' ask' : proj.topRank === 1 ? ' bad' : ''}${isOpen ? ' open' : ''}`, dataset: { key:
      `p:${proj.name}`, patch: '' } });
    const hd = h('button', { class: 'pgrp-hd sl', type: 'button', 'aria-expanded': String(isOpen), dataset: { key:
      `ph:${proj.name}`, proj: proj.name } },
      h('span', { class: 'pgrp-title' }, h('b', null, proj.name), projectSummary(proj.list)),
      h('span', { class: 'pgrp-cnt' }, String(proj.list.length)), svg(ICON.down, 18, 'chev'));
    sec.append(hd);
    if (isOpen) sec.append(h('div', { class: 'pgrp-list m3x-seg', dataset: { key: `pl:${proj.name}`, patch: '' } },
      ...proj.list.map(agentItemRow)));
    parts.push(sec);
  }
  if (finishedWorkers.length > shownFinished.length) {
    parts.push(h('button', { class: 'older sl', type: 'button', dataset: { key: 'more', more: '' } },
      `Show all ${finishedWorkers.length} finished`));
  }
  const archCount = archived().length;
  if (archCount) {
    const ar = arch.row(`${archCount} archived agent${archCount === 1 ? '' : 's'}`);
    ar.dataset.key = 'arch';
    parts.push(ar);
  }
  if (!parts.length) parts.push(h('div', { class: 'empty', dataset: { key: 'empty' } }, h('b', null,
    'No agents or sessions yet')));
  patch(page, parts, 'key');
  syncRelativeTimer(page, () => S.tab === 'agents' && !arch.isOpen() && !pageOpen());
}
export function showAgents() {
  arch.sync();
  renderAgents();
  allFetch = 0;
  refreshAll();
}

let pressTimer = 0, pressStart = null, held = false;
page.addEventListener('click', async (e) => {
  if (held) { held = false; return; }
  const act = e.target.closest('.ag-act');
  if (act) {
    e.stopPropagation();
    const x = itemsByKey.get(act.dataset.key);
    if (!x) return;
    if (act.dataset.act === 'peek') {
      const key = `${x.kind}:${x.id}`;
      if (peeked.has(key)) peeked.delete(key); else peeked.add(key);
      renderAgents();
    } else if (act.dataset.act === 'retry') {
      act.disabled = true;
      const r = await postJSON(`api/workers/${encodeURIComponent(x.id)}/send`, { text:
        'Continue where you left off.' });
      if (!r.ok) { act.disabled = false; snack(r.error || "Couldn't retry"); return; }
      snack(`Retrying ${x.name}`);
      openPage('worker', x.id);
    }
    return;
  }
  const hd = e.target.closest('.pgrp-hd');
  if (hd) {
    projOpen[hd.dataset.proj] = !(hd.getAttribute('aria-expanded') === 'true');
    try { localStorage.setItem(PROJ_OPEN_KEY, JSON.stringify(projOpen)); } catch {}
    renderAgents();
    return;
  }
  if (e.target.closest('[data-more]')) { showAll = true; renderAgents(); return; }
  const r = e.target.closest('.agent');
  if (r) {
    const x = itemsByKey.get(r.dataset.key);
    if (x) openPage(x.kind, x.id);
  }
});
page.addEventListener('contextmenu', (e) => {
  const r = e.target.closest('.agent');
  if (!r) return;
  const x = itemsByKey.get(r.dataset.key);
  if (!x || (x.state !== 'done' && x.state !== 'idle')) return;
  e.preventDefault();
  if (sheet.view !== 'rowmenu') rowMenu(x);
});
page.addEventListener('pointerdown', (e) => {
  const r = e.target.closest('.agent');
  if (!r || e.pointerType !== 'touch') return;
  const x = itemsByKey.get(r.dataset.key);
  if (!x || (x.state !== 'done' && x.state !== 'idle')) return;
  pressStart = { x: e.clientX, y: e.clientY };
  clearTimeout(pressTimer);
  pressTimer = setTimeout(() => {
    pressTimer = 0;
    if (!r.isConnected) return;
    held = true;
    rowMenu(x);
  }, 550);
});
page.addEventListener('pointermove', (e) => {
  if (pressTimer && pressStart && Math.hypot(e.clientX - pressStart.x, e.clientY - pressStart.y) > 10) { clearTimeout(
    pressTimer); pressTimer = 0; }
});
for (const ev of ['pointerup', 'pointercancel', 'pointerleave']) page.addEventListener(ev, () => { clearTimeout(
  pressTimer); pressTimer = 0; });

// ---------- the page of one agent ----------
let P = null;
function ring(pct) {
  const b = h('button', { class: 'ring sl', type: 'button' });
  if (pct == null) {
    b.classList.add('info');
    b.setAttribute('aria-label', 'Details');
    b.append(svg(ICON.info, 22));
    return b;
  }
  const n = Math.max(0, Math.min(100, pct));
  b.setAttribute('aria-label', `Context ${n}% used`);
  b.append(svgEl('svg', { width: 34, height: 34, viewBox: '0 0 36 36', 'aria-hidden': 'true' },
    svgEl('circle', { class: 't', cx: 18, cy: 18, r: 15 }),
    svgEl('circle', { class: 'f', cx: 18, cy: 18, r: 15, pathLength: 100, 'stroke-dasharray': `${n} 100`, transform:
      'rotate(-90 18 18)' })), h('span', null, String(n)));
  b.classList.toggle('hot', n >= 80);
  return b;
}
function syncRing(pct, onClick, hidden = false) {
  const mode = pct == null ? 'info' : 'pct';
  if (P.ringMode !== mode) {
    const r = ring(pct);
    r.addEventListener('click', () => P?.ringClick?.());
    P.ring.replaceWith(r);
    P.ring = r;
    P.ringMode = mode;
  } else if (mode === 'pct') {
    const n = Math.max(0, Math.min(100, pct));
    P.ring.setAttribute('aria-label', `Context ${n}% used`);
    P.ring.querySelector('.f')?.setAttribute('stroke-dasharray', `${n} 100`);
    const sp = P.ring.querySelector('span');
    if (sp && sp.textContent !== String(n)) sp.textContent = String(n);
    P.ring.classList.toggle('hot', n >= 80);
  }
  P.ringClick = onClick;
  P.ring.hidden = hidden;
}
function head() {
  if (!P) return;
  if (P.kind === 'thread') return threadHead();
  const x = P.kind === 'worker' ? fromWorker(P.row) : fromSession(P.row);
  P.title.textContent = x.name;
  const sub = P.sub;
  sub.replaceChildren(h('i', { class: x.state }));
  if (x.project && x.project !== x.name) sub.append(h('b', { style: { color: tint(x.project) } }, x.project), ', ');
  const word = { ask: 'Needs you', work: 'Working', idle: 'Idle', done: P.row.state ? stateText(P.row) :
    'Done' }[x.state];
  const age = short(x.since).replace('now', '');
  sub.append(h('span', { class: x.state }, x.state === 'done' ? word : age ? `${word} ${age}` : word));
  if (x.quiet) sub.append(', ', h('span', null, 'quiet'));
  syncRing(x.context, details);
  if (P.kind === 'worker') question(P.row.state === 'asking' ? { text: P.row.question } : null);
  const can = P.kind === 'worker' ? P.row.started !== false && !['released', 'starting'].includes(P.row.state) :
    P.row.adoptable ?? ['interactive', 'background'].includes(P.row.kind);
  P.hand.hidden = !can;
  P.hand.textContent = P.kind === 'worker' ? 'Take over' : 'Hand off';
  P.hand.setAttribute('aria-label', P.kind === 'worker' ? `Take over ${x.name}` : `Hand ${x.name} off to ${brand()}`);
  P.banner.hidden = !P.row.archived;
  if (P.row.archived) {
    const un = h('button', { class: 'sl', type: 'button' }, 'Unarchive');
    un.addEventListener('click', () => setArchived(x, false));
    P.banner.replaceChildren(svg(ARCH, 20), h('span', null, P.kind === 'worker' ?
      'Archived. A message brings it back.' : 'Archived, still running'), un);
  }
  composerState();
}
function threadHead() {
  const r = P.row, draft = !P.id;
  const x = fromThread({ ...r, id: P.id });
  P.title.textContent = draft ? 'New side thread' : r.name;
  const word = draft ? 'New' : x.state === 'work' ? 'Working' : r.shikigami ? 'Shikigami' : 'Idle';
  P.sub.replaceChildren(h('span', { class: x.state }, [r.model && humanModel(r.model), word].filter(Boolean).join(
    ', ')));
  syncRing(draft ? null : x.context, () => !draft && P && threadDetails(P.row, threadChanged), draft);
  P.hand.textContent = `Send to ${brand()}`;
  P.hand.setAttribute('aria-label', `Send summary to ${brand()}`);
  P.hand.hidden = draft || !!r.shikigami || !P.renderer.target.querySelector('.msg.assistant');
  P.banner.hidden = !r.archived && !r.shikigami;
  if (r.shikigami) {
    const open = h('button', { class: 'sl', type: 'button' }, 'Open');
    open.addEventListener('click', () => openPage('worker', r.shikigami));
    P.banner.replaceChildren(svg(ICON.check, 20), h('span', null, 'Became a shikigami'), open);
  } else if (r.archived) {
    const un = h('button', { class: 'sl', type: 'button' }, 'Unarchive');
    un.addEventListener('click', () => setArchived(x, false));
    P.banner.replaceChildren(svg(ARCH, 20), h('span', null, 'Archived. A message brings it back.'), un);
  }
  P.quote.hidden = !draft || !r.quote;
  composerState();
}
function threadChanged(row) {
  if (P?.kind !== 'thread' || !row || row.id !== P.id) return;
  P.row = { ...P.row, ...row };
  head();
}
export function threadRows(list) {
  if (P?.kind !== 'thread' || !P.id) return;
  const t = list.find((x) => x.id === P.id);
  if (t) threadChanged(t);
}
async function handoff() {
  if (!P) return;
  if (P.kind === 'thread') return sendSheet(P.row);
  const { kind, id, row } = P;
  const isWorker = kind === 'worker';
  const ok = await ask({
    headline: isWorker ? `Take over ${row.name}?` : `Hand off ${row.name}?`,
    body: isWorker ? `Moves ${row.name} to your terminal. It stops reporting to ${brand()} until handed back.` :
      `Sends an approval card to Chat to adopt ${row.name} as a shikigami.`,
    confirm: isWorker ? 'Take over' : 'Hand off',
  });
  if (!ok || !P || P.kind !== kind || P.id !== id) return;
  P.hand.disabled = true;
  const r = await postJSON(isWorker ? `api/workers/${encodeURIComponent(id)}/release` : `api/sessions/${id}/adopt`, {});
  if (P) P.hand.disabled = false;
  if (!r.ok) return snack(r.error);
  if (isWorker) { snack(`Moved ${row.name} to your terminal.`); history.back(); }
  else snack('Approve the handoff card in Chat.');
}
function question(ask) {
  const key = ask ? ask.tool_id || ask.text : null;
  if (key === P.askKey) return;
  P.askKey = key;
  P.ask = ask;
  P.qbox.replaceChildren();
  P.qbox.hidden = !ask;
  if (!ask) return composerState();
  const ic = h('span', { class: 'qic' }, svg(ICON.ask, 18));
  wearShape(ic, P.row.name);
  const q = ask.questions?.[0];
  P.qbox.append(h('div', { class: 'qhead' }, ic, h('span', { class: 'qt' }, h('b', null, q?.question || ask.text ||
    ''))));
  if (q) {
    const opts = h('div', { class: 'qopts' });
    P.qbox.append(opts);
    (q.options || []).forEach((o, i) => {
      const b = h('button', { class: 'qopt sl', type: 'button', disabled: !ask.answerable || !!P.row.reach, hidden:
        !!P.row.reach },
        h('b', null, o.label), o.description ? h('small', null, o.description) : null);
      b.addEventListener('click', () => answer({ option: i + 1 }, b));
      opts.append(b);
    });
    if (!ask.answerable || P.row.reach) P.qbox.append(h('p', { class: 'qnote' }, 'Answer on the server'));
  }
  composerState();
  stick(true);
}
async function answer(body, btn) {
  const p = P;
  if (!p) return false;
  for (const b of p.qbox.querySelectorAll('button')) b.disabled = true;
  btn?.classList.add('picked');
  const r = await postJSON(`api/sessions/${p.id}/answer`, { tool_id: p.ask.tool_id, ...body });
  if (P !== p) return false;
  if (!r.ok) {
    btn?.classList.remove('picked');
    for (const b of p.qbox.querySelectorAll('button')) b.disabled = false;
    note(r.error);
    return false;
  }
  note(null);
  poll(true);
  btn?.append(h('span', { class: 'sent' }, 'Sent'));
  const key = p.askKey;
  setTimeout(() => {
    if (P !== p || p.askKey !== key) return;
    btn?.classList.remove('picked');
    btn?.querySelector('.sent')?.remove();
    for (const b of p.qbox.querySelectorAll('button')) b.disabled = !p.ask?.answerable || !!p.row.reach;
  }, 10000);
  return true;
}
function note(text, cls = 'error') {
  if (!P) return;
  P.note.textContent = text || '';
  P.note.className = `snote ${cls}`;
  P.note.hidden = !text;
}
function blocked() {
  if (P.kind === 'thread') return P.row.shikigami ? 'Now a shikigami' : null;
  if (P.kind === 'worker') return null;
  const s = P.row;
  if (s.reach && (!['seimei', 'job'].includes(s.via) || P.ask)) return P.ask ? 'Answer on the server' : s.reach;
  if (P.ask && !P.ask.answerable) return 'Answer on the server';
  if (s.status === 'waiting' && !s.question) return `${s.waiting_text || 'Waiting on the server'}. Answer it there.`;
  return null;
}
function composerState() {
  if (!P) return;
  const why = blocked();
  P.input.disabled = !!why;
  P.attach.disabled = !!why;
  const nm = (P.row.name || '').length > 22 ? `${P.row.name.slice(0, 21).trim()}…` : P.row.name;
  P.input.placeholder = P.kind === 'thread' && !P.id ? 'Ask on the side'
    : why ? (P.kind === 'thread' ? why : "Can't reply from here right now") : P.ask ? 'Your answer' : `Message ${nm}`;
  if (P.kind === 'session') {
    if (why) note(why, 'info');
    else if (P.note.classList.contains('info')) note(null);
  }
  sendState();
}

const MAX_FILE = 50 << 20;
function addFiles(list) {
  const p = P;
  if (!p) return;
  for (const f of list) {
    if (p.files.length >= 10) break;
    if (f.size > MAX_FILE) { note(`${f.name} is larger than 50 MB.`); continue; }
    const a = { name: f.name || 'file', id: null, url: (f.type.startsWith('image/') || /\.gif$/i.test(f.name || '')) ?
      URL.createObjectURL(f) : null };
    a.upload = uploadFile(f).then((body) => { a.id = body.id; }).catch((e) => {
      if (a.url) URL.revokeObjectURL(a.url);
      const idx = p.files.indexOf(a);
      if (idx >= 0) p.files.splice(idx, 1);
      if (P === p) note(`Couldn't upload ${a.name}: ${e.message}`);
    }).finally(() => { a.upload = null; if (P === p) tray(); });
    p.files.push(a);
  }
  tray();
}
async function uploadFile(f) {
  const r = await fetch(`api/upload?name=${encodeURIComponent(f.name || 'file')}`, { method: 'POST', headers: {
    'Content-Type': 'application/octet-stream' }, body: f });
  if (r.status === 401) { location.reload(); throw new Error('401'); }
  const body = await r.json().catch(() => null);
  if (!r.ok || !body?.id) throw new Error(body?.error || 'upload failed');
  return body;
}
function tray() {
  if (!P) return;
  P.tray.replaceChildren();
  P.files.forEach((a, i) => {
    const item = h('div', { class: `att${a.url ? '' : ' file'}${a.upload ? ' busy' : ''}` });
    if (a.url) item.append(h('img', { src: a.url, alt: a.name }));
    else item.append(svg(ICON.doc, 20), h('span', { class: 'fname' }, a.name));
    const x = h('button', { class: 'remove sl', type: 'button', 'aria-label': `Remove ${a.name}` }, svg(ICON.close,
      14));
    x.addEventListener('click', () => { if (a.url) URL.revokeObjectURL(a.url); P.files.splice(i, 1); tray(); });
    item.append(x);
    P.tray.append(item);
  });
  P.tray.hidden = !P.files.length;
  sendState();
  stick();
}
const sessionStoppable = (r) => r.status === 'busy' && (r.stoppable ?? (!r.reach || r.kind === 'dsh'));
function canStop() {
  if (!P) return false;
  if (P.kind === 'thread') return ACTIVE.has(P.row.state);
  if (P.kind === 'worker') return ACTIVE.has(P.row.state) && P.row.state !== 'asking';
  return P.kind === 'session' && sessionStoppable(P.row);
}
function clearStopping(p) { p.stopping = false; clearTimeout(p.stopTimer); p.stopTimer = 0; }
function sendState() {
  if (!P) return;
  const typing = P.input.value.trim() !== '' || P.files.length > 0;
  const stop = canStop();
  if (!stop && P.stopping) clearStopping(P);
  P.send.disabled = P.input.disabled || !typing;
  P.stop.hidden = !stop || typing;
  P.send.hidden = !P.stop.hidden;
  P.stop.disabled = !!P.stopping;
  P.stop.classList.toggle('stopping', !!P.stopping);
  P.stop.setAttribute('aria-label', P.stopping ? 'Stopping' : 'Stop');
}
async function stopPage() {
  if (!P || P.stopping) return;
  const p = P;
  p.stopping = true;
  sendState();
  clearTimeout(p.stopTimer);
  p.stopTimer = setTimeout(() => { if (P === p && p.stopping) { clearStopping(p); sendState(); } }, 3000);
  const path = p.kind === 'thread' ? `api/threads/${p.id}/stop` : p.kind === 'worker' ?
    `api/workers/${encodeURIComponent(p.id)}/stop` : `api/sessions/${p.id}/stop`;
  const r = await postJSON(path, {});
  if (P !== p) return;
  if (!r.ok) { clearStopping(p); sendState(); snack(r.error || "Couldn't stop right now"); }
  else if (p.kind === 'session') poll(true);
}
async function submit(e) {
  e.preventDefault();
  const text = P.input.value.trim();
  const files = P.files.splice(0);
  if (!text && !files.length) return;
  P.input.value = '';
  autosize();
  tray();
  const answering = P.kind === 'session' && P.ask?.answerable;
  const cid = !answering && (P.kind === 'worker' || P.kind === 'thread')
    ? (crypto.randomUUID ? crypto.randomUUID().slice(0, 12) :
      `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`) : null;
  const sent = !answering ? pend(text || files.map((a) => a.name).join(', '), !text && files.length > 0, cid) : null;
  stick(true);
  await Promise.all(files.map((a) => a.upload).filter(Boolean));
  const failedUpload = files.some((a) => !a.id);
  const ids = files.filter((a) => a.id).map((a) => a.id);
  const p = P;
  if (failedUpload || (!text && !ids.length)) {
    if (sent) unpend(sent);
    if (P === p) {
      if (!P.input.value && text) P.input.value = text;
      const kept = [];
      for (const a of files) { if (a.id) kept.push(a); else if (a.url) URL.revokeObjectURL(a.url); }
      P.files.unshift(...kept);
      tray();
      autosize();
      note("Couldn't upload the attached file");
      composerState();
    } else files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
    return;
  }
  let r;
  if (p.kind === 'thread' && !p.id) r = await postJSON('api/threads', { text, files: ids, quote: p.row.quote?.id,
    cid });
  else if (p.kind === 'thread') r = await postJSON(`api/threads/${p.id}/send`, { text, files: ids, cid });
  else if (p.kind === 'worker') r = await postJSON(`api/workers/${encodeURIComponent(p.id)}/send`, { text, files: ids,
    cid });
  else if (answering) r = await postJSON(`api/sessions/${p.id}/answer`, { tool_id: p.ask.tool_id, text, files: ids });
  else r = await postJSON(`api/sessions/${p.id}/send`, { text, files: ids });
  if (!r.ok) {
    if (sent) unpend(sent);
    if (P === p) {
      if (!P.input.value) P.input.value = text;
      const kept = [];
      for (const a of files) { if (a.id) kept.push(a); else if (a.url) URL.revokeObjectURL(a.url); }
      P.files.unshift(...kept);
      tray();
      autosize();
      note(r.error);
    } else files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
    return;
  }
  files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
  if (P !== p) return;
  note(r.held ? r.note || 'Waiting for confirmation in session.' : null, 'held');
  if (r.thread && !P.id) {
    P.id = r.thread.id;
    P.row = { ...P.row, ...r.thread };
    hooks.threads?.();
    const hh = await getJSON(`api/threads/${P.id}`);
    if (hh && P === p) add(hh.events, !!hh.reset);
  } else if (P.kind === 'worker' || P.kind === 'thread') {
    if (!S.online) refreshPage();
    else if (sent) setTimeout(() => { if (P === p && P.pending.includes(sent)) refreshPage(); }, 800);
  }
  if (r.via === 'seimei') snack(r.held ? 'Waiting for confirmation in terminal' : 'Queued in inbox');
  composerState();
  stick(true);
  if (P.kind === 'session') poll(true);
}
function pend(text, filesOnly = false, cid = null) {
  const node = h('div', { class: 'msg user pending', dataset: { ...(filesOnly ? { files: '1' } : {}), ...(cid ? {
    cid } : {}) } }, text);
  P.pending.push(node);
  P.thread.append(node);
  return node;
}
function unpend(node) {
  if (P) P.pending = P.pending.filter((n) => n !== node);
  node.remove();
}
function autosize() {
  if (!P) return;
  P.inputSize ??= { base: 0, h: 0, len: 0 };
  autosizeField(P.input, P.inputSize, 160, () => stick());
}

const nearBottom = () => P.main.scrollHeight - P.main.scrollTop - P.main.clientHeight < 120;
function stick(force = false) { if (P && (force || P.pinned)) P.main.scrollTop = P.main.scrollHeight; }
const KEEP_PAGE = 400, SHAPE = 5;
function resetTimeline() {
  unobserveClips(P.thread);
  P.thread.replaceChildren();
  P.empty = h('div', { class: 'note' }, 'Nothing yet');
  P.thread.append(P.empty);
  P.renderer = new Renderer(P.thread);
  P.byId = new Map();
  P.raw = [];
  P.last = 0;
  P.thread.append(...P.pending);
  syncLiveTick();
}
function add(events, reset = false) {
  if (reset) resetTimeline();
  const fresh = [];
  let updated = false;
  for (const ev of events) {
    const key = ev.id != null ? String(ev.id) : null;
    const prev = key != null ? P.byId.get(key) : null;
    if (!prev) fresh.push(ev);
    else if (ev.text !== prev.text || ev.summary !== prev.summary || ev.command !== prev.command) {
      const i = P.raw.indexOf(prev);
      if (i >= 0) P.raw[i] = ev;
      P.byId.set(key, ev);
      P.renderer.update(ev);
      updated = true;
    }
  }
  const outOfOrder = !reset && P.kind !== 'session' && fresh.some((ev) => typeof ev.id === 'number' && ev.id < P.last);
  if (outOfOrder) {
    const merged = P.raw.concat(fresh).sort((a, b) => (a.id ?? 0) - (b.id ?? 0)).slice(-KEEP_PAGE);
    resetTimeline();
    for (const ev of merged) {
      if (ev.id != null) P.byId.set(String(ev.id), ev);
      if (typeof ev.id === 'number') P.last = Math.max(P.last, ev.id);
      P.renderer.add(ev);
    }
    if (merged.length) P.empty?.remove();
    P.raw = merged;
  } else {
    for (const ev of fresh) {
      if (ev.id != null) P.byId.set(String(ev.id), ev);
      if (typeof ev.id === 'number') P.last = Math.max(P.last, ev.id);
      P.renderer.add(ev);
    }
    if (fresh.length) {
      P.empty?.remove();
      P.raw = P.raw.concat(fresh).slice(-KEEP_PAGE);
      if (P.byId.size > KEEP_PAGE + 60) {
        const keepIds = new Set(P.raw.filter((e) => e.id != null).map((e) => String(e.id)));
        for (const k of P.byId.keys()) if (!keepIds.has(k)) P.byId.delete(k);
      }
      const domCap = P.pinned ? KEEP_PAGE + 60 : KEEP_PAGE * 3;
      const trimTo = P.pinned ? KEEP_PAGE : KEEP_PAGE * 2;
      if (P.thread.childElementCount > domCap) {
        while (P.thread.childElementCount > trimTo && P.thread.firstElementChild) P.thread.firstElementChild.remove();
      }
    }
  }
  for (const ev of (reset ? P.raw : fresh)) {
    if (ev.type === 'user' && !ev.from_worker && P.pending.length) {
      let i = ev.cid ? P.pending.findIndex((n) => n.dataset.cid === ev.cid) : -1;
      if (i < 0) i = ev.text ? P.pending.findIndex((n) => n.textContent === ev.text) : (ev.files?.length ?
        P.pending.findIndex((n) => n.dataset.files === '1') : -1);
      if (i >= 0) P.pending.splice(i, 1)[0].remove();
    }
  }
  if (fresh.length || updated || reset) {
    if (P.kind === 'thread' && fresh.length) seenSoon();
    P.thread.append(...P.pending);
    const p = P;
    if (p.id != null) keep.later(`${p.kind}-${p.id}`, () => ({ events: p.raw, last: p.last, next: p.next, row: p.row,
      shape: SHAPE }));
  }
}

let pollTimer = 0, pollRun = 0, pollBackoff = 4000, reading = 0, again = false;
const POLL_BUSY_MS = 2500, POLL_IDLE_MS = 15000;
async function poll(soon = false) {
  if (!P || P.kind !== 'session') return;
  if (reading && reading === pollRun) { again = true; return; }
  clearTimeout(pollTimer);
  pollTimer = 0;
  const p = P;
  const run = ++pollRun;
  if (soon) await new Promise((r) => setTimeout(r, 600));
  if (P !== p || run !== pollRun) return;
  reading = run;
  let gone = false;
  let r = await getJSON(`api/sessions/${p.id}${p.next != null ? `?from=${p.next}` : ''}`, () => {
    gone = true;
    p.row = { ...p.row, reach: 'The session has ended', via: null };
  });
  if (P !== p || run !== pollRun) { if (reading === run) reading = 0; return; }
  const sidChanged = r && p.row.session_id && r.session?.session_id && r.session.session_id !== p.row.session_id;
  const shrunk = r && p.next != null && typeof r.next === 'number' && r.next < p.next;
  if (r && (sidChanged || shrunk) && !r.reset) {
    keep.drop(`session-${p.id}`);
    r = await getJSON(`api/sessions/${p.id}`);
    if (r) r.reset = true;
  }
  if (reading === run) reading = 0;
  if (P !== p || run !== pollRun) return;
  if (gone) return composerState();
  if (!r) {
    if (!document.hidden && S.online && navigator.onLine !== false) {
      pollTimer = setTimeout(poll, pollBackoff);
      pollBackoff = Math.min(pollBackoff * 2, 30000);
    }
    return composerState();
  }
  pollBackoff = 4000;
  p.next = r.next;
  p.row = { ...p.row, ...r.session, reach: r.reach, via: r.via };
  add(r.events, !!r.reset);
  p.renderer.live(r.doing && { ...r.doing, output: r.live?.output });
  syncLiveTick();
  question(r.ask);
  head();
  if (r.session?.session_id) markSeen(r.session);
  stick();
  const nextWait = r.session?.status === 'busy' || r.doing ? POLL_BUSY_MS : POLL_IDLE_MS;
  if (!document.hidden && S.online && navigator.onLine !== false) pollTimer = setTimeout(poll, nextWait);
  if (again) { again = false; poll(); }
}

let liveTickTimer = 0;
function syncLiveTick() {
  const on = pageFocused() && !!P?.renderer?.liveAct;
  if (on && !liveTickTimer) {
    const tick = () => {
      liveTickTimer = 0;
      if (!pageFocused() || !P?.renderer?.liveAct) return;
      P.renderer.tick();
      liveTickTimer = setTimeout(tick, 1000);
    };
    liveTickTimer = setTimeout(tick, 1000);
  } else if (!on && liveTickTimer) {
    clearTimeout(liveTickTimer);
    liveTickTimer = 0;
  }
}
window.addEventListener('blur', syncLiveTick);
window.addEventListener('focus', () => { if (P?.renderer?.liveAct) P.renderer.tick(); syncLiveTick(); });
document.addEventListener('visibilitychange', () => {
  syncLiveTick();
  if (document.hidden) { clearTimeout(pollTimer); pollTimer = 0; return; }
  if (S.online) refreshPage();
});
export function sessionEvent(ev) {
  if (P?.kind !== 'session' || String(P.id) !== String(ev.pid)) return;
  if (reading && reading === pollRun) again = true;
  else poll();
}
export function sheetEvent(ev) {
  if (openingPage && openingPage.id === ev.worker) { if (ev.ev) openingPage.events.push(ev.ev); return; }
  if ((P?.kind !== 'worker' && P?.kind !== 'thread') || P.id !== ev.worker) return;
  const id = ev.ev?.id, prev = P.last;
  const gap = typeof id === 'number' && prev > 0 && id > prev + 1 && P.gapAt !== id;
  add([ev.ev]);
  if (P.kind === 'thread') head();
  stick();
  if (gap) { P.gapAt = id; refreshPage(prev); }
}
let seenTimer = 0;
function seenSoon() {
  clearTimeout(seenTimer);
  seenTimer = setTimeout(() => {
    if (P?.kind === 'thread' && P.id && !document.hidden && !sp.hidden) threadSeen(P.id, P.last);
  }, 800);
}
document.addEventListener('visibilitychange', () => { if (!document.hidden && P?.kind === 'thread') seenSoon(); });

const fmtTok = (n) => (n >= 1e9 ? `${(n / 1e9).toFixed(1)}B` : n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ?
  `${Math.round(n / 1e3)}k` : `${n}`);
function workerMetrics(m) {
  const t = m.tokens;
  const by = [m.followups_by.seimei && `${m.followups_by.seimei} from ${brand()}`, m.followups_by.user &&
    `${m.followups_by.user} from you`].filter(Boolean);
  const times = m.followups === 1 ? 'Once' : `${m.followups} times`;
  const rounds = [m.followups ? `${times} (${by.join(', ')})` : 'Never', m.asks &&
    `${m.asks} ${m.asks === 1 ? 'question' : 'questions'}`].filter(Boolean).join(', ');
  return [
    ['Cost', `${fmtUsd(m.usd)}${m.adopted ? ', with its time as your session' : ''}`],
    ['Tokens',
      `${fmtTok(t.input)} in, ${fmtTok(t.cache_read)} read, ${fmtTok(t.cache_write)} write, ${fmtTok(t.output)} out`],
    ['Time', `${duration(m.wall)}, busy ${duration(m.busy)}`],
    ['Reopened', rounds],
    ...(m.tunes?.length ? [['Changes', m.tunes.map((x) => `${x.what} at ${clock(x.t)}`).join(', ')]] : []),
  ];
}
const LOCK = ICON.lock;
const MODE_LABEL = { plan: 'Plan first', default: 'Ask first', acceptEdits: 'Allow edits', auto: 'Auto', dontAsk:
  'Allowed only', bypassPermissions: 'Bypass' };
const MODE_NOTE = { plan: 'Propose a plan first', default: 'Ask before edits and commands', acceptEdits:
  'Commands still ask', auto: 'Agent decides', dontAsk: 'Never asks', bypassPermissions: 'Deny rules still apply' };

function details() {
  const r = P.row;
  const body = [];
  const hLabel = r.harness ? harnessLabel(r.harness) : '';
  const subParts = P.kind === 'worker'
    ? [r.project && r.project !== r.name && r.project, hLabel, r.state && stateText(r)].filter(Boolean)
    : [r.project && r.project !== r.name && r.project, r.kind && `${cap(r.kind)} session`].filter(Boolean);
  const titles = h('div', { class: 'dhead' }, h('h2', null, r.name), subParts.length ? h('div', { class: 'sub' },
    subParts.join(', ')) : null);
  body.push(titles);
  if (P.kind === 'worker' && r.card) body.push(h('div', { class: 'dwait' }, svg(LOCK, 16), h('span', null,
    `Needs you: ${r.card.replace(/^wants to /, '').split(':')[0]}`)));
  if (P.kind === 'worker' && r.task) body.push(taskRow(r.task, r.now));
  const tunable = P.kind === 'worker' && !['released', 'laptop'].includes(r.state);
  const models = harnessModels(r), efforts = harnessEfforts(r);
  const effort = r.effort || r.effort_now;
  const effortText = r.effort_next ? `${humanEffort(effort)} -> ${humanEffort(r.effort_next)} (next turn)`
    : effort ? `${humanEffort(effort)}${r.effort || P.kind !== 'worker' ? '' : ' (default)'}` : 'Default';
  if (tunable) {
    const tunes = h('div', { class: 'tunes m3x-seg' });
    const tuneRow = (k, v) => {
      const b = h('button', { class: 'tune-row sl', type: 'button' }, h('span', { class: 'tk' }, k), h('span', { class:
        'tv' }, v || 'Default'), svg(ICON.chev, 18));
      b.addEventListener('click', () => changeSheet(r));
      tunes.append(b);
    };
    if (models.length) tuneRow('Model', humanModel(r.model));
    if (efforts.length) tuneRow('Effort', effortText);
    tuneRow('Permissions', MODE_LABEL[r.mode] || r.mode || 'Default');
    const sw = h('input', { class: 'm3-switch', type: 'checkbox', checked: !r.quiet, 'aria-label': 'Wakeups' });
    sw.addEventListener('change', async () => {
      const p = P;
      if (!p) return;
      sw.disabled = true;
      const res = await postJSON(`api/workers/${encodeURIComponent(r.id)}/tune`, { quiet: !sw.checked });
      sw.disabled = false;
      if (P !== p) return;
      if (!res.ok) { sw.checked = !r.quiet; return snack(res.error || "Couldn't change it"); }
      for (const w of [...S.workers, ...(all || [])]) if (w.id === r.id) w.quiet = !!res.quiet;
      P.row = { ...P.row, ...res };
      head();
      changed();
    });
    tunes.append(h('label', { class: 'tune-row switch-row sl' }, h('span', { class: 'tk' }, 'Wakeups'), h('span', {
      class: 'tv muted' }, r.quiet ? 'Muted' : 'On'), sw));
    body.push(tunes);
  }
  const infoList = h('div', { class: 'info-list m3x-seg' });
  const fact = (k, v, cls) => {
    if (!v) return;
    infoList.append(h('div', { class: 'info-row' }, h('span', { class: 'tk' }, k), h('span', { class: cls ?
      `tv ${cls}` : 'tv' }, v)));
  };
  fact('Harness', hLabel);
  fact('Folder', home(r.cwd), 'mono');
  const wt = r.worktree;
  fact('Worktree', wt && `${wt.branch} of ${home(wt.repo)}${wt.removed ? ' (removed)' : ''}`, 'mono');
  if (!tunable || !models.length) fact('Model', r.model && humanModel(r.model));
  if (!tunable) {
    fact('Effort', effort && effortText);
    if (P.kind === 'worker') { fact('Permissions', MODE_LABEL[r.mode] || r.mode); fact('Wakeups', r.quiet ? 'Muted' :
      'On'); }
  }
  fact('Compacts at', r.context_cap);
  fact('Subagents', r.subagents);
  fact('Channels', r.channels?.length && r.channels.map((c) => `#${c}`).join(', '), 'mono');
  fact('Linked peers', r.can_message?.length && `${r.can_message.length} linked`);
  fact('Context', r.context != null && `${r.context}% used`);
  fact(P.kind === 'worker' ? 'Started' : 'Last active', cap(atTime(P.kind === 'worker' ? r.created : r.active).replace(
    /^at /, 'today at ')));
  if (P.kind === 'worker') {
    const id = P.id;
    getJSON(`api/workers/${encodeURIComponent(id)}/metrics`).then((m) => {
      if (m?.metrics && P?.id === id && infoList.isConnected) for (const [k, v] of workerMetrics(m.metrics)) fact(k, v);
    });
  }
  if (infoList.childElementCount) body.push(h('p', { class: 'lab' }, 'Details'), infoList);
  const actions = h('div', { class: 'dactions sheet-foot' });
  if (P.kind === 'worker' && !['laptop', 'released'].includes(r.state) && r.started !== false) actions.append(
    laptopButton(r));
  if (P.kind === 'worker' && ACTIVE.has(r.state)) actions.append(stopButton(r, 'worker', P.id));
  if (P.kind === 'session' && sessionStoppable(r)) actions.append(stopButton(r, 'session', P.id));
  const x = P.kind === 'worker' ? fromWorker(r) : fromSession(r);
  if (x.state === 'done' || x.state === 'idle') {
    const b = h('button', { class: 'dbtn tonal sl', type: 'button' }, svg(ARCH, 18), h('span', null, r.archived ?
      'Unarchive' : 'Archive'));
    b.addEventListener('click', () => { closeSheet(); setArchived(x, !r.archived); });
    actions.append(b);
  }
  if (actions.childElementCount) body.push(actions);
  if (P.kind === 'session') body.push(h('p', { class: 'usage-note' }, r.via === 'seimei' ?
    `Relayed via ${brand()} (terminal is read-only).` : r.via === 'job' ?
    'Messages go to its background job as your replies, as in the agent view' : r.reach ||
    'Typed into its terminal on the server'));
  sheet.body.replaceChildren(...body);
  showSheet('details');
}

function changeSheet(w) {
  const models = harnessModels(w), efforts = harnessEfforts(w);
  const pick = { effort: w.effort_next || w.effort || w.effort_now || 'high', model: w.model, mode: w.mode };
  const modes = h('div', { class: 'radios' });
  const shown = ['plan', 'default', 'acceptEdits', 'bypassPermissions'];
  if (!shown.includes(w.mode)) shown.splice(3, 0, w.mode);
  for (const m of shown) {
    const b = h('button', { class: `radio sl${pick.mode === m ? ' on' : ''}`, type: 'button' },
      h('span', { class: 'rdot' }), h('span', { class: 'rt' }, h('b', null, MODE_LABEL[m] || m), h('small', null,
        MODE_NOTE[m] || '')));
    b.addEventListener('click', () => { pick.mode = m; modes.querySelectorAll('.radio').forEach((x) =>
      x.classList.toggle('on', x === b)); });
    modes.append(b);
  }
  const parts = [];
  if (efforts.length) parts.push(h('p', { class: 'lab' }, 'Effort'), sheetSeg(efforts, pick.effort, (v) => {
    pick.effort = v; }, humanEffort));
  if (models.length) parts.push(h('p', { class: 'lab' }, 'Model'), sheetSeg(models, pick.model, (v) => { pick.model = v;
    }, humanModel));
  parts.push(h('p', { class: 'hint' }, 'From its next turn. A new model rebuilds the cache once.'), h('p', { class:
    'lab' }, 'Permissions'), modes);
  sheetForm({
    view: 'change', title: `Change ${w.name}`, parts, onCancel: details,
    onOk: async ({ fail }) => {
      const p = P;
      if (!p) return;
      const body = {};
      if (efforts.length && pick.effort !== (w.effort_next || w.effort || w.effort_now)) body.effort = pick.effort;
      if (models.length && pick.model !== w.model) body.model = pick.model;
      if (pick.mode !== w.mode) body.mode = pick.mode;
      if (!Object.keys(body).length) return details();
      const r = await postJSON(`api/workers/${encodeURIComponent(w.id)}/tune`, body);
      if (P !== p) return;
      if (!r.ok) return fail(r.error || "Couldn't change it");
      P.row = { ...P.row, ...r };
      details();
    },
  });
}
function stopButton(w, kind, id) {
  const b = h('button', { class: 'dbtn stop sl', type: 'button', 'aria-label': `Stop ${w.name}` }, h('span', { class:
    'square' }), h('span', null, 'Stop'));
  b.addEventListener('click', async () => {
    b.disabled = true;
    const path = kind === 'session' ? `api/sessions/${id}/stop` : `api/workers/${encodeURIComponent(id)}/stop`;
    const r = await postJSON(path, {});
    if (!r.ok) { b.disabled = false; return snack(r.error || "Couldn't stop right now"); }
    if (P && P.kind === kind && String(P.id) === String(id)) {
      const p = P;
      p.stopping = true;
      sendState();
      clearTimeout(p.stopTimer);
      p.stopTimer = setTimeout(() => { if (P === p && p.stopping) { clearStopping(p); sendState(); } }, 3000);
      if (kind === 'session') poll(true);
    }
    closeSheet();
  });
  return b;
}
function laptopButton(w) {
  const label = h('span', null, 'Open in terminal');
  const b = h('button', { class: 'dbtn sl', type: 'button' }, svg(ICON.laptop, 16), label);
  let armed = false;
  b.addEventListener('click', async () => {
    const cur = S.workers.find((x) => x.id === w.id) || w;
    if (ACTIVE.has(cur.state) && !armed) { armed = true; label.textContent = 'Stop and open in terminal'; return; }
    b.disabled = true;
    const r = await postJSON(`api/workers/${encodeURIComponent(w.id)}/laptop`, {});
    b.disabled = false;
    armed = false;
    if (r.ok) b.hidden = true;
    else { label.textContent = 'Open in terminal'; sheet.body.append(h('p', { class: 'snote error' },
      `Couldn't open ${w.name} on the server: ${r.error}`)); }
  });
  return b;
}
function taskRow(text, now) {
  const full = h('div', { class: 'full md-body', html: md(now ? `**${now.title}**\n\n${text}` : text) });
  const headBtn = h('button', { class: 'taskd-head sl', type: 'button', 'aria-expanded': 'true' },
    h('span', { class: 'ic' }, svg(ICON.list, 18)),
    h('span', { class: 'txt' }, h('b', null, now ? `Task ${now.id}` : 'Task'), h('span', { class: 'preview' }, now ?
      now.title : text)),
    svg(ICON.down, 20, 'chev'));
  const box = h('div', { class: 'taskd open' }, headBtn, full);
  headBtn.addEventListener('click', () => {
    full.hidden = !full.hidden;
    box.classList.toggle('open', !full.hidden);
    headBtn.setAttribute('aria-expanded', String(!full.hidden));
  });
  return box;
}

function build(kind, id, row) {
  const back = h('button', { class: 'back sl', type: 'button', 'aria-label': 'Back' }, svg(ICON.back, 22));
  back.addEventListener('click', () => history.back());
  const title = h('h1'), sub = h('div', { class: 'sub' });
  const r = h('span');
  const hand = h('button', { class: 'handoff sl', type: 'button', hidden: true });
  hand.addEventListener('click', handoff);
  const bar = h('header', { class: 'sbar' }, back, h('div', { class: 'titles' }, title, sub), hand, r);
  const emptyEl = h('div', { class: 'note' }, 'Nothing yet');
  const thread = h('div', { class: 'sthread' }, emptyEl);
  const qbox = h('section', { class: 'qcard', hidden: true, 'aria-label': 'Question' });
  const main = h('main', { class: 'stl' }, thread, qbox);
  const noteEl = h('p', { class: 'snote', hidden: true });
  const trayEl = h('div', { class: 'attachments', hidden: true });
  const attach = h('button', { class: 'attach sl', type: 'button', 'aria-label': 'Attach photos or files' }, svg(
    ICON.attach, 22));
  const input = h('textarea', { rows: 1, enterkeyhint: 'send', 'aria-label': 'Message' });
  const file = h('input', { type: 'file', multiple: true, hidden: true });
  const field = h('div', { class: 'field' }, attach, input);
  const send = h('button', { class: 'fab sl', type: 'submit', 'aria-label': 'Send' }, svg(ICON.send, 20));
  const stop = h('button', { class: 'fab tonal sl', type: 'button', 'aria-label': 'Stop', hidden: true }, h('span', {
    class: 'square' }));
  const form = h('form', { class: 'scomposer' }, field, file, send, stop);
  const quote = h('div', { class: 'squote', hidden: true });
  if (row.quote) quote.append(svg(ICON.reply, 16), h('span', null, row.quote.text.replace(/\s+/g, ' ').trim()));
  const foot = h('div', { class: 'sfoot' }, noteEl, quote, trayEl, form);
  const banner = h('div', { class: 'archbar', hidden: true });
  sp.replaceChildren(bar, banner, main, foot);
  if (P) {
    clearStopping(P);
    P.files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
  }
  P?.grow?.disconnect();
  P = {
    kind, id, row, title, sub, ring: r, ringMode: null, ringClick: null, hand, banner, quote, main, thread, empty:
      emptyEl, qbox,
    note: noteEl, tray: trayEl, input, attach, send, stop, files: [], next: null, ask: null, askKey: undefined, pinned:
      true,
    renderer: new Renderer(thread), byId: new Map(), raw: [], last: 0, pending: [], stopping: false, stopTimer: 0,
  };
  let lastTop = 0;
  main.addEventListener('scroll', () => {
    if (P) P.pinned = nearBottom() || (P.pinned && main.scrollTop >= lastTop);
    lastTop = main.scrollTop;
  }, { passive: true });
  P.grow = new ResizeObserver(() => stick());
  P.grow.observe(thread);
  thread.addEventListener('click', (e) => {
    const peer = e.target.closest('[data-worker]');
    if (peer?.dataset.worker) { e.preventDefault(); openWorker(peer.dataset.worker); }
  });
  attach.addEventListener('click', () => file.click());
  file.addEventListener('change', (e) => { addFiles([...e.target.files]); e.target.value = ''; });
  input.addEventListener('input', () => { autosize(); sendState(); });
  input.addEventListener('paste', (e) => {
    const fs = [...(e.clipboardData?.files || [])];
    if (fs.length) { e.preventDefault(); addFiles(fs); }
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && finePointer) { e.preventDefault(); form.requestSubmit(); }
  });
  form.addEventListener('submit', submit);
  stop.addEventListener('click', stopPage);
}

let openGen = 0, openingPage = null;
export async function openPage(kind, id) {
  const gen = ++openGen;
  const reopen = P && P.kind === kind && P.id === id;
  clearTimeout(pollTimer);
  pollRun++;
  reading = 0;
  again = false;
  const copy = keep.read(`${kind}-${id}`);
  const kept = kind === 'session' && copy?.shape !== SHAPE ? null : copy;
  const listedNow = () => (kind === 'worker' ? S.workers.find((x) => x.id === id) : kind === 'thread' ? S.threads.find((
    x) => x.id === id) : S.sessions.find((x) => String(x.pid) === String(id)));
  const prevList = kind === 'worker' ? S.workers : kind === 'thread' ? S.threads : null;
  const live = listedNow();
  if (kept?.events) {
    openingPage = null;
    build(kind, id, { ...kept.row, ...live });
    P.next = kept.next ?? null;
    add(kept.events);
    shown(reopen);
  } else if (kind === 'worker' || kind === 'thread') openingPage = { kind, id, events: [] };
  else openingPage = null;
  const p = P;
  const path = kind === 'worker' || kind === 'thread'
    ? `api/${kind}s/${encodeURIComponent(id)}${kept ? `?after=${kept.last || 0}` : ''}`
    : `api/sessions/${id}${kept?.next != null ? `?from=${kept.next}` : ''}`;
  let gone = false;
  let r = await getJSON(path, () => { gone = true; });
  if (gen !== openGen) return;
  const buffered = openingPage && openingPage.kind === kind && openingPage.id === id ? openingPage.events : [];
  openingPage = null;
  const sidChanged = r && kind === 'session' && kept?.next != null && kept.row?.session_id &&
    r.session.session_id !== kept.row.session_id;
  const shrunk = r && kind === 'session' && kept?.next != null && typeof r.next === 'number' && r.next < kept.next;
  if ((sidChanged || shrunk) && !r.reset) {
    r = await getJSON(`api/sessions/${id}`);
    if (gen !== openGen) return;
    if (r) r.reset = true;
  }
  if (kept && P !== p) return;
  if (!r && kept && gone) return note('Removed from server. Showing cached copy.');
  if (!r) {
    if (kind === 'session' && P?.kind === kind && P.id === id && !document.hidden) pollTimer = setTimeout(poll,
      POLL_BUSY_MS);
    return snack(kept ? 'Offline: this is the last copy' : "Couldn't reach the server");
  }
  const curList = kind === 'worker' ? S.workers : kind === 'thread' ? S.threads : null;
  const freshLive = listedNow();
  const rec = r.worker || r.thread;
  const sseNewer = prevList && curList !== prevList && freshLive;
  const mergedRow = kind !== 'session'
    ? (sseNewer ? { ...rec, ...freshLive } : { ...freshLive, ...rec })
    : { ...freshLive, ...r.session, reach: r.reach, via: r.via };
  if (!kept) build(kind, id, mergedRow);
  else P.row = { ...P.row, ...mergedRow };
  if (kind !== 'session') {
    add(r.events, !!r.reset);
    if (buffered.length) add(buffered, false);
  } else {
    pollRun++;
    pollBackoff = 4000;
    P.next = r.next;
    add(r.events, !!r.reset);
    P.renderer.live(r.doing && { ...r.doing, output: r.live?.output });
    syncLiveTick();
    question(r.ask);
    if (r.session.session_id) markSeen(r.session);
    changed();
    clearTimeout(pollTimer);
    const nextWait = r.session?.status === 'busy' || r.doing ? POLL_BUSY_MS : POLL_IDLE_MS;
    if (!document.hidden) pollTimer = setTimeout(poll, nextWait);
  }
  if (!kept) shown(reopen);
  else { head(); stick(); }
}

let closing = null, opener = null;
function shown(reopen) {
  head();
  const fresh = sp.hidden || closing !== null;
  closing?.cancel();
  closing = null;
  if (fresh) {
    opener = document.activeElement;
    sp.hidden = false;
    enter(sp, 'translateX(100%)');
    P?.title?.setAttribute('tabindex', '-1');
    P?.title?.focus({ preventScroll: true });
  }
  sp.hidden = false;
  document.body.classList.add('spage-open');
  resyncRelativeTimer();
  hooks.presence?.();
  const pageHash = P?.id ? (P.kind === 'thread' ? `#thread=${encodeURIComponent(P.id)}` :
    `#${P.kind}/${encodeURIComponent(P.id)}`) : '';
  if (!reopen && !history.state?.spage) history.pushState({ spage: true }, '', pageHash || location.href);
  else if (pageHash && location.hash !== pageHash) history.replaceState(history.state, '', pageHash);
  hooks.chrome();
  requestAnimationFrame(() => stick(true));
}
export async function refreshPage(after = null) {
  if (P?.kind === 'session') return poll();
  if (!P) return;
  const p = P;
  if (!p.id) return;
  const prevList = p.kind === 'worker' ? S.workers : S.threads;
  const r = await getJSON(`api/${p.kind}s/${encodeURIComponent(p.id)}?after=${after ?? p.last}`);
  if (!r || P !== p) return;
  const curList = p.kind === 'worker' ? S.workers : S.threads;
  const liveRow = curList.find((x) => x.id === p.id);
  const rec = p.kind === 'thread' ? r.thread : r.worker;
  p.row = curList !== prevList && liveRow ? { ...p.row, ...rec, ...liveRow } : { ...p.row, ...liveRow, ...rec };
  add(r.events, !!r.reset);
  head();
  stick();
}
export const openWorker = (id) => openPage('worker', id);
export async function openAt(kind, id, event) {
  await openPage(kind, id);
  requestAnimationFrame(() => { if (P?.kind === kind && P.id === id) flash(P.thread, event); });
}
export const openThread = (id) => openPage('thread', id);
export function openDraft(quote = null) {
  openGen++;
  openingPage = null;
  build('thread', null, { name: '', model: '', state: 'new', quote });
  shown(false);
  requestAnimationFrame(() => P?.input.focus());
}
export const pageOpen = () => P !== null;
export const activePage = () => (P ? { kind: P.kind, id: P.id } : null);
export function closePage() {
  openGen++;
  openingPage = null;
  clearTimeout(pollTimer);
  pollTimer = 0;
  pollRun++;
  reading = 0;
  again = false;
  clearTimeout(seenTimer);
  closeSheet(true);
  if (P) {
    clearStopping(P);
    P.files.forEach((a) => a.url && URL.revokeObjectURL(a.url));
  }
  P?.grow?.disconnect();
  P = null;
  hooks.chrome();
  hooks.presence?.();
  syncLiveTick();
  resyncRelativeTimer();
  const done = () => {
    closing = null;
    sp.hidden = true;
    unobserveClips(sp);
    sp.replaceChildren();
    document.body.classList.remove('spage-open');
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    opener = null;
  };
  if (sp.hidden) return done();
  const out = leave(sp, 'translateX(100%)');
  closing = out;
  out.onfinish = () => { if (closing === out) done(); };
}
