// The Tasks lane: Now and All views behind one connected button group; the stream sends the whole board on every change.
import { $, h, svg, patch, ICON } from './dom.js';
import { S, hooks, post, keep, clock, plural, wearShape, getJSON, dayLabel } from './core.js';
import { openWorker, marked } from './agents.js';
import { md, mdInline } from './md.js';
import { sheet, showSheet, closeSheet, createArchiveView, segmented, snack } from './ui.js';

let board = keep.read('tasks') || { tasks: [], projects: [], archived: 0 };
const VIEW = 'seimei.tb.view', OPEN = 'seimei.tb.open';
let view = 'now';
try { if (localStorage.getItem(VIEW) === 'all') view = 'all'; } catch {}
let opened = {};
try { opened = JSON.parse(localStorage.getItem(OPEN) || '{}'); } catch {}
const doneShown = new Set();
let moreMine = false, pausedShown = false, clearSince = null;
const root = () => $('tasks');
const taskByKey = new Map();
const STALE = 3 * 86400;
let lastBoardKey = '', swiping = false, deferredRender = false, swipedAt = 0;

const STATE_LABELS = { asks: 'Question', review: 'Needs review', running: 'Running', open: 'Open', paused: 'Paused', done: 'Done' };
const byPos = (a, b) => (a.pos || 0) - (b.pos || 0);
const mine = (t) => t.owner === 'you' && t.state === 'open';

function syncTaskCounts() {
  const live = active();
  const count = live.length;
  const needs = live.filter((t) => t.state === 'asks' || t.state === 'review' || mine(t)).length;
  if (S.tasksCount !== count || S.tasksNeeds !== needs) {
    S.tasksCount = count;
    S.tasksNeeds = needs;
    hooks.drawer?.();
  }
}
export function setTasks(b) {
  const moved = (b.archived || 0) !== board.archived;
  const next = { tasks: b.tasks || [], projects: b.projects || [], archived: b.archived || 0 };
  const key = JSON.stringify(next);
  if (key === lastBoardKey && root().childElementCount > 0) return;
  board = next;
  syncTaskCounts();
  keep.later('tasks', () => board);
  if (arch.isOpen() && moved) loadArch();
  lastBoardKey = key;
  if (!$('tasks-page').hidden) {
    if (swiping) deferredRender = true;
    else renderTasks();
  }
}
export async function loadTasks() {
  const r = await getJSON('api/tasks');
  if (r) setTasks(r);
}
function active() {
  const held = new Set(board.projects.filter((p) => p.paused).map((p) => p.name));
  return board.tasks.filter((t) => t.state !== 'done' && t.state !== 'paused' && !held.has(t.project));
}
function nexts(ts) {
  const seen = new Set(), out = [];
  for (const t of [...ts].sort(byPos)) {
    if (t.state === 'open' && t.owner !== 'you' && !seen.has(t.owner)) { seen.add(t.owner); out.push(t); }
  }
  return out;
}
function steps(t) {
  const ss = t.steps || [];
  if (!ss.length) return null;
  return { done: ss.filter((s) => s.state === 'completed').length, n: ss.length, cur: ss.find((s) => s.state === 'in_progress')?.title };
}
function bar(t) {
  const si = steps(t);
  const prog = h('span', { class: si ? (si.done === 0 ? 'prog zero' : 'prog') : 'prog ind' },
    h('i', { style: { width: si ? `${Math.round((100 * si.done) / si.n)}%` : '0%' } }));
  return h('span', { class: 'tb' }, prog, si ? h('span', { class: 'pn' }, `${si.done} of ${si.n}`) : null);
}
function sub(parts, t) {
  const s = h('span', { class: 'ts' });
  parts.filter(Boolean).forEach((p, i) => { if (i) s.append(', '); s.append(p); });
  const wrap = h('span', { class: 'ts-row' }, s);
  if (t?.id?.startsWith('#')) wrap.append(h('span', { class: 'ref' }, t.id));
  return wrap;
}
function stale(t) {
  const parked = t.state === 'paused' || board.projects.some((p) => p.paused && p.name === t.project);
  const idle = Date.now() / 1000 - Math.max(t.since || 0, t.updated || 0);
  return t.state !== 'done' && parked && idle >= STALE ? Math.floor(idle / 86400) : 0;
}
const untouched = (days) => h('span', { class: 'sw' }, `untouched ${days} days`);

function taskDetailSheet(t) {
  const body = [];
  const subParts = [t.id, STATE_LABELS[t.state] || t.state, t.project, t.owner && t.owner !== t.project && (t.owner === 'you' ? 'Your task' : t.owner)].filter(Boolean);
  body.push(h('div', { class: 'dhead' }, h('h2', { html: mdInline(t.title || 'Task') }), h('div', { class: 'sub' }, subParts.join(', '))));
  const notes = t.body || t.description || t.notes || t.detail || '';
  if (notes) body.push(h('div', { class: 'tdet-md md-body', html: md(notes) }));
  const ss = t.steps || [];
  if (ss.length) {
    const list = h('div', { class: 'tdet-steps m3x-seg' });
    for (const s of ss) {
      const done = s.state === 'completed', cur = s.state === 'in_progress';
      list.append(h('div', { class: `tdet-step${done ? ' done' : cur ? ' run' : ''}` },
        svg(done ? ICON.check : cur ? ICON.spark : ICON.openDot, 16), h('span', { html: mdInline(s.title || '') })));
    }
    body.push(list);
  }
  const info = h('div', { class: 'info-list m3x-seg' });
  const addInfo = (k, v) => { if (v) info.append(h('div', { class: 'info-row' }, h('span', { class: 'tk' }, k), h('span', { class: 'tv' }, v))); };
  addInfo('Project', t.project);
  addInfo('Owner', t.owner === 'you' ? 'You' : t.owner);
  addInfo('Status', STATE_LABELS[t.state] || t.state);
  if (t.done_at) addInfo('Completed', dayLabel(t.done_at));
  else if (t.updated) addInfo('Updated', dayLabel(t.updated));
  if (info.childElementCount) body.push(info);
  const acts = h('div', { class: 'dactions' });
  if (t.worker) {
    const open = h('button', { class: 'dbtn sl', type: 'button' }, 'Open agent');
    open.addEventListener('click', () => { closeSheet(); openWorker(t.worker); });
    acts.append(open);
  }
  if (t.owner === 'you') {
    const done = t.state === 'done';
    const toggle = h('button', { class: `dbtn ${t.worker ? 'tonal ' : ''}sl`, type: 'button' }, done ? 'Reopen task' : 'Mark done');
    toggle.addEventListener('click', () => { closeSheet(); tick(t); });
    acts.append(toggle);
  }
  if (acts.childElementCount) body.push(acts);
  sheet.body.replaceChildren(...body);
  showSheet('task');
}

function row(t, kind, parts, { tile = true, run = false, cls = '', q = '' } = {}) {
  const key = `t:${t.id}`;
  taskByKey.set(key, t);
  const r = h('div', { class: `tr k-${kind} go${cls}`, tabIndex: 0, role: 'button', dataset: { key, task: t.id } });
  if (tile && kind === 'ask') {
    const tt = h('span', { class: 'tt ask' }, svg(ICON.ask, 20));
    wearShape(tt, t.owner);
    r.append(tt);
  } else if (tile && kind === 'review') {
    const tt = h('span', { class: 'tt review' }, svg(ICON.review, 20));
    wearShape(tt, t.owner);
    r.append(tt);
  } else if (t.owner === 'you') {
    const done = t.state === 'done';
    const tt = h('button', {
      class: `tt you${done ? ' done' : ''}`, type: 'button', role: 'checkbox', 'aria-checked': String(done),
      'aria-label': done ? `Reopen ${t.title}` : `Tick off ${t.title}`, dataset: { tick: t.id },
    }, done ? svg(ICON.check, 20) : null);
    r.append(tt);
    if (!done) r.classList.add('swipe');
  } else if (cls.includes('in')) {
    const ic = kind === 'ask' ? ICON.ask : kind === 'review' ? ICON.review : kind === 'run' ? ICON.spark : kind === 'done' ? ICON.check : ICON.openDot;
    r.append(h('span', { class: `tt slot ${kind}` }, svg(ic, 18)));
  }
  const tl = h('span', { class: 'tl' });
  if (q) tl.append(...marked(t.title, q));
  else tl.innerHTML = mdInline(t.title || '');
  const tx = h('span', { class: 'tx' }, tl, sub(parts, cls ? t : null));
  if (run) tx.append(bar(t));
  r.append(tx);
  return r;
}
function group(cls, nodes, key = null) {
  return h('div', { class: cls ? `tgrp ${cls}` : 'tgrp', dataset: { key: key || `tg:${cls}`, patch: '' } }, ...nodes);
}
function head(text, n, cls) {
  return h('h2', { class: cls ? `tg ${cls}` : 'tg', dataset: { key: `h:${text}` } }, text, n != null ? [' ', h('small', null, String(n))] : null);
}

function now(ts) {
  const out = [];
  const asks = ts.filter((t) => t.state === 'asks').sort(byPos);
  const review = ts.filter((t) => t.state === 'review').sort(byPos);
  const yours = ts.filter(mine).sort(byPos);
  const running = ts.filter((t) => t.state === 'running').sort(byPos);
  const needs = asks.length + review.length + yours.length;
  if (needs) {
    clearSince = null;
    const rows = [
      ...asks.map((t) => row(t, 'ask', [t.owner, 'question'])),
      ...review.map((t) => row(t, 'review', [t.owner, 'review'])),
      ...(moreMine ? yours : yours.slice(0, 1)).map((t) => row(t, 'you', ['your task'])),
    ];
    if (yours.length > 1 && !moreMine) rows.push(h('button', { class: 'tmore sl', type: 'button', dataset: { key: 'more', more: '' } }, `Show ${yours.length - 1} more`));
    out.push(head('Needs you', needs, 'ask'), group('needs', rows, 'g:needs'));
  } else {
    clearSince ??= Math.max(0, ...board.tasks.map((t) => t.done_at || 0)) || Date.now() / 1000;
    const ic = svg(ICON.check, 24);
    ic.setAttribute('stroke-width', '2.4');
    out.push(h('div', { class: 'allclear', dataset: { key: 'allclear' } },
      h('span', { class: 'shape' }, ic), h('span', { class: 'txt' }, h('b', null, 'All clear'), h('span', null, `Since ${clock(clearSince)}`))));
  }
  if (running.length) {
    out.push(head('Running', running.length, 'run'),
      group(null, running.map((t) => row(t, 'run', [t.owner, ...(steps(t)?.cur ? [steps(t).cur] : [])], { run: true })), 'g:running'));
  }
  const next = nexts(ts);
  if (next.length) out.push(head('Up next', next.length), group(null, next.map((t) => row(t, 'open', [t.owner])), 'g:next'));
  return out;
}

function summary(ts) {
  const n = (f) => ts.filter(f).length;
  const parts = [];
  const asks = n((t) => t.state === 'asks'), review = n((t) => t.state === 'review'), you = n(mine);
  const running = n((t) => t.state === 'running'), open = n((t) => t.state === 'open' && t.owner !== 'you');
  if (asks) parts.push(h('span', { class: 'sw' }, plural(asks, '1 question', 'questions')));
  if (review) parts.push(h('span', { class: 'sw' }, `${review} review`));
  if (you) parts.push(h('span', { class: 'sw' }, `${you} for you`));
  if (running) parts.push(h('span', { class: 'sn' }, `${running} running`));
  if (open) parts.push(`${open} open`);
  const s = h('span', { class: 'ts' });
  parts.slice(0, 2).forEach((p, i) => { if (i) s.append(', '); s.append(p); });
  return s;
}
const rank = (ts) => (ts.some((t) => t.state === 'asks') ? 0 : ts.some((t) => t.state === 'review') ? 1 : ts.some((t) => t.state === 'running') ? 2 : 3);
const ORDER = { review: 0, asks: 1, running: 1, open: 2 };

function project(p, live, done, next) {
  const out = [];
  const open = !!opened[p.name];
  const tx = h('span', { class: 'tx' }, h('span', { class: 'tl' }, p.name));
  if (!open) {
    const sum = live.length ? summary(live) : h('span', { class: 'ts' }, p.paused ? 'paused' : plural(done.length, '1 done', 'done'));
    const days = Math.max(0, ...live.map(stale));
    if (days) sum.append(sum.childNodes.length ? ', ' : '', untouched(days));
    tx.append(sum);
  }
  const b = h('button', { class: `prow sl${open ? ' open' : ''}`, type: 'button', 'aria-expanded': String(open), dataset: { key: `p:${p.name}`, proj: p.name } },
    tx, open && live.length ? h('span', { class: 'pcnt' }, String(live.length)) : null, h('span', { class: 'tc' }, svg(ICON.down, 20)));
  out.push(b);
  if (!open) return out;
  const own = (t) => (t.owner === t.project || t.owner === 'you' ? [] : [t.owner]);
  if (done.length) {
    const shown = doneShown.has(p.name);
    out.push(h('button', { class: 'tfold in sl', type: 'button', 'aria-expanded': String(shown), dataset: { key: `fold:${p.name}`, fold: p.name } },
      svg(ICON.check, 18), shown ? 'Hide done' : `${done.length} done`));
    if (shown) for (const t of [...done].reverse()) out.push(row(t, 'done', [...own(t), 'done'], { tile: false, cls: ' in' }));
  }
  for (const t of [...live].sort((a, b) => (ORDER[a.state] ?? 3) - (ORDER[b.state] ?? 3) || byPos(a, b))) {
    const o = { tile: false, cls: ' in' };
    const days = stale(t);
    if (days) { out.push(row(t, t.owner === 'you' ? 'you' : 'open', [...own(t), t.state === 'paused' ? 'paused' : t.state, untouched(days)], o)); continue; }
    if (t.state === 'asks') out.push(row(t, 'ask', [...own(t), 'question'], o));
    else if (t.state === 'review') out.push(row(t, 'review', [...own(t), 'review'], o));
    else if (t.state === 'running') out.push(row(t, 'run', [...own(t), steps(t)?.cur || 'running'], { ...o, run: true }));
    else if (t.owner === 'you') out.push(row(t, 'you', [t.state === 'paused' ? 'paused' : 'your task'], o));
    else out.push(row(t, 'open', [...own(t), next.has(t.id) ? h('span', { class: 'nx' }, 'next') : t.state === 'paused' ? 'paused' : 'open'], o));
  }
  return out;
}

function all() {
  const next = new Set(nexts(active()).map((t) => t.id));
  const rows = (ps) => ps.map((p, i) => {
    const ts = board.tasks.filter((t) => t.project === p.name);
    const live = ts.filter((t) => t.state !== 'done');
    const done = ts.filter((t) => t.state === 'done').sort((a, b) => (b.done_at || 0) - (a.done_at || 0));
    return { p, i, live, done, r: live.length ? rank(live) : 4 };
  }).filter((x) => x.live.length).sort((a, b) => a.r - b.r || a.i - b.i).flatMap((x) => project(x.p, x.live, x.done, next));
  const out = [];
  const on = rows(board.projects.filter((p) => !p.paused));
  if (on.length) out.push(group('board', on, 'g:board'));
  const held = board.projects.filter((p) => p.paused && board.tasks.some((t) => t.project === p.name && t.state !== 'done'));
  if (held.length) {
    out.push(h('button', { class: `tall quiet sl${pausedShown ? ' open' : ''}`, type: 'button', 'aria-expanded': String(pausedShown), dataset: { key: 'paused', paused: '' } },
      h('span', null, h('b', null, plural(held.length, '1 paused project', 'paused projects')), h('small', null, held.map((p) => p.name).join(', '))), svg(ICON.down, 20)));
    if (pausedShown) out.push(group('board held', rows(held), 'g:held'));
  }
  const n = doneCount();
  if (n) {
    const gone = board.projects.filter((p) => !board.tasks.some((x) => x.project === p.name && x.state !== 'done'));
    out.push(arch.row(gone.length ? `${gone.map((p) => p.name).join(', ')}: all done` : `${n} done`));
  }
  return out;
}

let archList = [];
const doneCount = () => board.archived + board.tasks.filter((t) => t.state === 'done').length;
async function loadArch() {
  const r = await getJSON('api/tasks/archive');
  if (r) archList = r.tasks || [];
  if (arch.isOpen()) renderTasks();
}
const arch = createArchiveView({
  stateKey: 'tarch', backLabel: 'Back to tasks', container: root, scrollEl: () => root().parentElement,
  items: () => {
    const seen = new Set(archList.map((t) => t.id));
    return [...board.tasks.filter((t) => t.state === 'done' && !seen.has(t.id)), ...archList]
      .sort((a, b) => (b.done_at || b.updated || 0) - (a.done_at || a.updated || 0));
  },
  match: (t, q) => [t.id, t.title, t.project, t.owner].some((f) => f && f.toLowerCase().includes(q)),
  renderBody: (hits, q) => {
    const parts = [];
    if (!hits.length) parts.push(h('p', { class: 'tasks-empty' }, q ? 'No matches' : 'Nothing done yet. Done items move here a day after.'));
    let day = null, rows = [];
    const flush = () => { if (rows.length) parts.push(head(day), group(null, rows, `g:arch:${day}`)); rows = []; };
    for (const t of hits) {
      const d = dayLabel(t.done_at || t.updated);
      if (d !== day) { flush(); day = d; }
      const by = t.owner === 'you' || t.owner === t.project ? [] : [t.owner];
      rows.push(row(t, 'done', [t.project, ...by], { tile: false, cls: ' in', q }));
    }
    flush();
    return parts;
  },
  onOpen: loadArch,
  onChange: renderTasks,
});
export const tasksArchOpen = arch.isOpen;
export const closeTasksArch = arch.close;

const MARK = 96;
let swipe = null;
root().addEventListener('pointerdown', (e) => {
  const r = e.target.closest('.tr.swipe');
  if (!r || e.button) return;
  swipe = { r, id: e.pointerId, x: e.clientX, y: e.clientY, dx: 0, on: false };
});
root().addEventListener('pointermove', (e) => {
  if (!swipe || e.pointerId !== swipe.id) return;
  const mx = e.clientX - swipe.x, my = e.clientY - swipe.y;
  if (!swipe.on) {
    if (Math.abs(my) > 8 && Math.abs(my) >= Math.abs(mx)) { swipe = null; return; }
    if (mx < 12) return;
    swipe.on = true;
    swiping = true;
    swipe.r.setPointerCapture(e.pointerId);
    swipe.r.classList.add('swiping');
  }
  const armed = swipe.dx >= MARK;
  swipe.dx = Math.max(0, mx);
  swipe.r.style.setProperty('--dx', `${swipe.dx}px`);
  if (swipe.dx >= MARK !== armed) {
    swipe.r.classList.toggle('armed', swipe.dx >= MARK);
    navigator.vibrate?.(8);
  }
});
const endSwipe = (e) => {
  if (!swipe || e.pointerId !== swipe.id) return;
  const s = swipe;
  swipe = null;
  if (!s.on) return;
  swiping = false;
  swipedAt = Date.now();
  s.r.classList.remove('swiping', 'armed');
  s.r.style.removeProperty('--dx');
  if (e.type === 'pointerup' && s.dx >= MARK) {
    deferredRender = false;
    const t = taskByKey.get(s.r.dataset.key);
    if (t) tick(t);
  } else if (deferredRender) {
    deferredRender = false;
    renderTasks();
  }
};
root().addEventListener('pointerup', endSwipe);
root().addEventListener('pointercancel', endSwipe);

root().addEventListener('click', (e) => {
  if (Date.now() - swipedAt < 400) return;
  const tickBtn = e.target.closest('[data-tick]');
  if (tickBtn) {
    e.stopPropagation();
    const t = taskByKey.get(`t:${tickBtn.dataset.tick}`);
    if (t) tick(t);
    return;
  }
  if (e.target.closest('[data-more]')) { moreMine = true; renderTasks(); return; }
  const proj = e.target.closest('[data-proj]');
  if (proj) {
    const name = proj.dataset.proj;
    if (opened[name]) delete opened[name]; else opened[name] = true;
    try { localStorage.setItem(OPEN, JSON.stringify(opened)); } catch {}
    renderTasks();
    return;
  }
  const fold = e.target.closest('[data-fold]');
  if (fold) {
    const name = fold.dataset.fold;
    if (doneShown.has(name)) doneShown.delete(name); else doneShown.add(name);
    renderTasks();
    return;
  }
  if (e.target.closest('[data-paused]')) { pausedShown = !pausedShown; renderTasks(); return; }
  const r = e.target.closest('.tr.go');
  if (r) { const t = taskByKey.get(r.dataset.key); if (t) taskDetailSheet(t); }
});
root().addEventListener('keydown', (e) => {
  if (e.key !== 'Enter' && e.key !== ' ') return;
  const r = e.target.closest('.tr.go');
  if (!r) return;
  e.preventDefault();
  const t = taskByKey.get(r.dataset.key);
  if (t) taskDetailSheet(t);
});

async function tick(t, undo = true) {
  const done = t.state !== 'done';
  t.state = done ? 'done' : 'open';
  t.done_at = done ? Date.now() / 1000 : null;
  syncTaskCounts();
  renderTasks();
  try {
    await post(`api/tasks/${encodeURIComponent(t.id.replace(/^#/, ''))}/tick`, { done });
    if (undo) snack(done ? 'Task done' : 'Task reopened', { label: 'Undo', run: () => tick(t, false) });
    if (arch.isOpen()) loadArch();
  } catch {
    snack("Couldn't reach the server");
    loadTasks();
  }
}

export function renderTasks() {
  const box = root();
  arch.sync();
  if (arch.isOpen()) { arch.render(box); return; }
  if (!board.tasks.length && !board.archived) {
    patch(box, [h('p', { class: 'tasks-empty', dataset: { key: 'empty' } }, 'No tasks')], 'key');
    return;
  }
  const sw = segmented({
    values: ['now', 'all'], value: view, labelOf: (v) => (v === 'now' ? 'Now' : 'All tasks'), ariaLabel: 'Tasks view', cls: 'tview',
    onChange: (v) => { view = v; try { localStorage.setItem(VIEW, v); } catch {} renderTasks(); },
  });
  sw.dataset.key = 'switcher';
  const nodes = view === 'now' ? now(active()) : all();
  patch(box, [sw, ...nodes], 'key');
}
