// The Tasks lane, two views behind one connected button group; the stream sends the whole board on every change.
// Now: what needs the user, what runs and how far, and each shikigami's next.
// All tasks: one row per project; done items fold into "N done", and work done over a day ago goes to the Archived row.
// The user ticks their own tasks (with Undo); a task with a shikigami opens its page.
import { $, el, svg, post, keep, snack, clock, plural, wearShape, getJSON, dayLabel, ICON } from './util.js';
import { openWorker, marked } from './agents.js';

let board = keep.read('tasks') || { tasks: [], projects: [], archived: 0 };
const VIEW = 'seimei.tb.view';
const OPEN = 'seimei.tb.open';
let view = 'now';
try { if (localStorage.getItem(VIEW) === 'all') view = 'all'; } catch {}
// Projects opened by hand on All tasks (name -> true)
let opened = {};
try { opened = JSON.parse(localStorage.getItem(OPEN) || '{}'); } catch {}
const doneShown = new Set();
let moreMine = false;
let pausedShown = false;
// When Needs you last emptied on this screen: All clear says since when
let clearSince = null;
const root = () => $('tasks');

const ASK = 'M4 5h16v11H9l-5 4zM10 9.2a2 2 0 1 1 2.6 1.9c-.4.2-.6.5-.6.9M12 13.6v.1';
const REVIEW = 'M9 4.5H6.5A1.5 1.5 0 0 0 5 6v13.5A1.5 1.5 0 0 0 6.5 21h11a1.5 1.5 0 0 0 1.5-1.5V6a1.5 1.5 0 0 0-1.5-1.5H15'
  + 'M9.8 3h4.4a.8.8 0 0 1 .8.8v1.4a.8.8 0 0 1-.8.8H9.8a.8.8 0 0 1-.8-.8V3.8a.8.8 0 0 1 .8-.8zM8.5 13.5l2.5 2.5 4.5-4.5';
const CHECK = 'M5 12.5l4.5 4.5L19 7.5';
const RIGHT = 'M9 6l6 6-6 6';
const DOWN = 'M6 9l6 6 6-6';
const ARCH = 'M3 4h18v4H3zM5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4';
const OPEN_DOT = 'M12 7.5a4.5 4.5 0 1 1 0 9 4.5 4.5 0 0 1 0-9z';
// A paused item nobody touched this long gets flagged; seimei asks the user whether it is dead (the server's PAUSED_STALE)
const STALE = 3 * 86400;

let lastBoardKey = '';
let swiping = false;
let deferredRender = false;

export function setTasks(b) {
  const moved = (b.archived || 0) !== board.archived;
  const next = { tasks: b.tasks || [], projects: b.projects || [], archived: b.archived || 0 };
  const key = JSON.stringify(next);
  if (key === lastBoardKey && root().childElementCount > 0) return;
  board = next;
  keep.later('tasks', () => board);
  if (archView && moved) loadArch();
  lastBoardKey = key;
  if (!root().hidden) {
    if (swiping) deferredRender = true;
    else renderTasks();
  }
}

export async function loadTasks() {
  const r = await fetch('api/tasks').catch(() => null);
  if (r?.ok) setTasks(await r.json());
}

const byPos = (a, b) => (a.pos || 0) - (b.pos || 0);
const mine = (t) => t.owner === 'you' && t.state === 'open';

// Live tasks of projects that aren't paused
function active() {
  const held = new Set(board.projects.filter((p) => p.paused).map((p) => p.name));
  return board.tasks.filter((t) => t.state !== 'done' && t.state !== 'paused' && !held.has(t.project));
}

// Each shikigami's next: its first open task in queue order
function nexts(ts) {
  const seen = new Set();
  const out = [];
  for (const t of [...ts].sort(byPos)) {
    if (t.state === 'open' && t.owner !== 'you' && !seen.has(t.owner)) {
      seen.add(t.owner);
      out.push(t);
    }
  }
  return out;
}

function steps(t) {
  const ss = t.steps || [];
  if (!ss.length) return null;
  const done = ss.filter((s) => s.state === 'completed').length;
  const cur = ss.find((s) => s.state === 'in_progress')?.title;
  return { done, n: ss.length, cur };
}

function bar(t) {
  const si = steps(t);
  const b = el('span', 'tb');
  const prog = el('span', si ? (si.done === 0 ? 'prog zero' : 'prog') : 'prog ind');
  const i = el('i');
  if (si) i.style.width = `${Math.round((100 * si.done) / si.n)}%`;
  else i.style.width = '0%';
  prog.append(i);
  b.append(prog);
  if (si) b.append(el('span', 'pn', `${si.done} of ${si.n}`));
  return b;
}

// Supporting text with the board id pinned in its own non-shrinking slot so "#91" never truncates.
function sub(parts, t) {
  const wrap = el('span', 'ts-row');
  const s = el('span', 'ts');
  parts.filter(Boolean).forEach((p, i) => {
    if (i) s.append(', ');
    s.append(p);
  });
  wrap.append(s);
  if (t?.id?.startsWith('#')) wrap.append(el('span', 'ref', t.id));
  return wrap;
}

// Days since a parked item (paused, or of a paused project) was touched, when that is STALE or more
function stale(t) {
  const parked = t.state === 'paused' || board.projects.some((p) => p.paused && p.name === t.project);
  const idle = Date.now() / 1000 - Math.max(t.since || 0, t.updated || 0);
  return t.state !== 'done' && parked && idle >= STALE ? Math.floor(idle / 86400) : 0;
}

const untouched = (days) => el('span', 'sw', `untouched ${days} days`);

// A row: optional tile, title, supporting line, optional bar
function row(t, kind, parts, { tile = true, run = false, cls = '', q = '' } = {}) {
  const r = el('div', `tr k-${kind}${cls}`);
  if (t.worker) {
    r.classList.add('go');
    r.tabIndex = 0;
    r.setAttribute('role', 'button');
    r.addEventListener('click', () => openWorker(t.worker));
    r.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); openWorker(t.worker); } });
  }
  if (tile && kind === 'ask') {
    const tt = el('span', 'tt ask');
    wearShape(tt, t.owner);
    tt.append(svg(ASK, 20));
    r.append(tt);
  } else if (tile && kind === 'review') {
    const tt = el('span', 'tt review');
    wearShape(tt, t.owner);
    tt.append(svg(REVIEW, 20));
    r.append(tt);
  } else if (t.owner === 'you') {
    // The user's own task: the circle ticks it off, the check takes it back
    const done = t.state === 'done';
    const tt = el('button', `tt you${done ? ' done' : ''}`);
    tt.type = 'button';
    tt.setAttribute('role', 'checkbox');
    tt.setAttribute('aria-checked', String(done));
    tt.setAttribute('aria-label', done ? `Reopen ${t.title}` : `Tick off ${t.title}`);
    if (done) tt.append(svg(CHECK, 20));
    tt.addEventListener('click', (e) => { e.stopPropagation(); tick(t); });
    r.append(tt);
    if (!done) swipeToTick(r, t);
  } else if (cls.includes('in')) {
    // Consistent 40px leading slot in All tasks so every row title aligns on one vertical axis.
    const slot = el('span', `tt slot ${kind}`);
    const ic = kind === 'ask' ? ASK : kind === 'review' ? REVIEW : kind === 'run' ? ICON.spark : kind === 'done' ? CHECK : OPEN_DOT;
    slot.append(svg(ic, 18));
    r.append(slot);
  }
  const tx = el('span', 'tx');
  const tl = el('span', 'tl');
  tl.append(...marked(t.title, q));
  tx.append(tl, sub(parts, cls ? t : null));
  if (run) tx.append(bar(t));
  r.append(tx);
  return r;
}

function group(cls, nodes) {
  const g = el('div', cls ? `tgrp ${cls}` : 'tgrp');
  g.append(...nodes);
  return g;
}

function head(text, n, cls) {
  const h = el('h2', cls ? `tg ${cls}` : 'tg', text);
  if (n != null) h.append(' ', el('small', null, String(n)));
  return h;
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
    if (yours.length > 1 && !moreMine) {
      const more = el('button', 'tmore sl', `${yours.length - 1} more of yours`);
      more.type = 'button';
      more.addEventListener('click', () => { moreMine = true; renderTasks(); });
      rows.push(more);
    }
    out.push(head('Needs you', needs, 'ask'), group('needs', rows));
  } else {
    clearSince ??= Math.max(0, ...board.tasks.map((t) => t.done_at || 0)) || Date.now() / 1000;
    const c = el('div', 'allclear');
    const shape = el('span', 'shape');
    const ic = svg(CHECK, 24);
    ic.setAttribute('stroke-width', '2.4');
    shape.append(ic);
    const txt = el('span', 'txt');
    txt.append(el('b', null, 'All clear'), el('span', null, `Since ${clock(clearSince)}`));
    c.append(shape, txt);
    out.push(c);
  }
  if (running.length) {
    out.push(head('Running', running.length, 'run'),
      group(null, running.map((t) => row(t, 'run', [t.owner, ...(steps(t)?.cur ? [steps(t).cur] : [])], { run: true }))));
  }
  const next = nexts(ts);
  if (next.length) out.push(head('Up next', next.length), group(null, next.map((t) => row(t, 'open', [t.owner]))));
  return out;
}

// A collapsed project's summary: capped to the top 2 priority states so it never clips mid-word.
function summary(ts) {
  const n = (f) => ts.filter(f).length;
  const parts = [];
  const asks = n((t) => t.state === 'asks');
  const review = n((t) => t.state === 'review');
  const you = n(mine);
  const running = n((t) => t.state === 'running');
  const open = n((t) => t.state === 'open' && t.owner !== 'you');
  if (asks) parts.push(el('span', 'sw', plural(asks, '1 question', 'questions')));
  if (review) parts.push(el('span', 'sw', `${review} review`));
  if (you) parts.push(el('span', 'sw', `${you} for you`));
  if (running) parts.push(el('span', 'sn', `${running} running`));
  if (open) parts.push(`${open} open`);
  const s = el('span', 'ts');
  parts.slice(0, 2).forEach((p, i) => {
    if (i) s.append(', ');
    s.append(p);
  });
  return s;
}

const rank = (ts) => (ts.some((t) => t.state === 'asks') ? 0 : ts.some((t) => t.state === 'review') ? 1
  : ts.some((t) => t.state === 'running') ? 2 : 3);
// Within a project, a timeline: what waits for a check, the current item, the queue, what is parked
const ORDER = { review: 0, asks: 1, running: 1, open: 2 };

function project(p, live, done, next) {
  const out = [];
  const open = !!opened[p.name];
  const b = el('button', `prow sl${open ? ' open' : ''}`);
  b.type = 'button';
  b.setAttribute('aria-expanded', String(open));
  const tx = el('span', 'tx');
  tx.append(el('span', 'tl', p.name));
  if (!open) {
    const sum = live.length ? summary(live) : el('span', 'ts', p.paused ? 'paused' : plural(done.length, '1 done', 'done'));
    const days = Math.max(0, ...live.map(stale));
    if (days) sum.append(sum.childNodes.length ? ', ' : '', untouched(days));
    tx.append(sum);
  }
  const tc = el('span', 'tc');
  tc.append(svg(DOWN, 20));
  b.append(tx);
  if (open && live.length) b.append(el('span', 'pcnt', String(live.length)));
  b.append(tc);
  b.addEventListener('click', () => {
    if (open) delete opened[p.name];
    else opened[p.name] = true;
    try { localStorage.setItem(OPEN, JSON.stringify(opened)); } catch {}
    renderTasks();
  });
  out.push(b);
  if (!open) return out;
  const own = (t) => (t.owner === t.project || t.owner === 'you' ? [] : [t.owner]);
  // Done first, quiet and folded, oldest at the top: the timeline runs down into the current item
  if (done.length) {
    const shown = doneShown.has(p.name);
    const f = el('button', 'tfold in sl');
    f.type = 'button';
    f.setAttribute('aria-expanded', String(shown));
    f.append(svg(CHECK, 18), shown ? 'Hide done' : `${done.length} done`);
    f.addEventListener('click', () => {
      if (shown) doneShown.delete(p.name);
      else doneShown.add(p.name);
      renderTasks();
    });
    out.push(f);
    if (shown) for (const t of [...done].reverse()) out.push(row(t, 'done', [...own(t), 'done'], { tile: false, cls: ' in' }));
  }
  for (const t of [...live].sort((a, b) => (ORDER[a.state] ?? 3) - (ORDER[b.state] ?? 3) || byPos(a, b))) {
    const o = { tile: false, cls: ' in' };
    const days = stale(t);
    if (days) {
      out.push(row(t, t.owner === 'you' ? 'you' : 'open', [...own(t), t.state === 'paused' ? 'paused' : t.state, untouched(days)], o));
      continue;
    }
    if (t.state === 'asks') out.push(row(t, 'ask', [...own(t), 'question'], o));
    else if (t.state === 'review') out.push(row(t, 'review', [...own(t), 'review'], o));
    else if (t.state === 'running') out.push(row(t, 'run', [...own(t), steps(t)?.cur || 'running'], { ...o, run: true }));
    else if (t.owner === 'you') out.push(row(t, 'you', [t.state === 'paused' ? 'paused' : 'your task'], o));
    else out.push(row(t, 'open', [...own(t), next.has(t.id) ? el('span', 'nx', 'next') : t.state === 'paused' ? 'paused' : 'open'], o));
  }
  return out;
}

function all() {
  const next = new Set(nexts(active()).map((t) => t.id));
  // A project with only done items folds away into the Archived row
  const rows = (ps) => ps.map((p, i) => {
    const ts = board.tasks.filter((t) => t.project === p.name);
    const live = ts.filter((t) => t.state !== 'done');
    const done = ts.filter((t) => t.state === 'done').sort((a, b) => (b.done_at || 0) - (a.done_at || 0));
    return { p, i, live, done, r: live.length ? rank(live) : 4 };
  }).filter((x) => x.live.length)
    .sort((a, b) => a.r - b.r || a.i - b.i)
    .flatMap((x) => project(x.p, x.live, x.done, next));
  const out = [];
  const on = rows(board.projects.filter((p) => !p.paused));
  if (on.length) out.push(group('board', on));
  const held = board.projects.filter((p) => p.paused && board.tasks.some((t) => t.project === p.name && t.state !== 'done'));
  if (held.length) {
    const b = el('button', `tall quiet sl${pausedShown ? ' open' : ''}`);
    b.type = 'button';
    b.setAttribute('aria-expanded', String(pausedShown));
    const s = el('span');
    s.append(el('b', null, plural(held.length, '1 paused project', 'paused projects')), el('small', null, held.map((p) => p.name).join(', ')));
    b.append(s, svg(DOWN, 20));
    b.addEventListener('click', () => { pausedShown = !pausedShown; renderTasks(); });
    out.push(b);
    if (pausedShown) out.push(group('board held', rows(held)));
  }
  const n = doneCount();
  if (n) out.push(archRow(n));
  return out;
}

// ---------- the archive: every done item, today's from the board and older ones from the server ----------

let archView = false;
let archQuery = '';
let archList = [];
let archUI = null;

export const tasksArchOpen = () => archView;
const doneCount = () => board.archived + board.tasks.filter((t) => t.state === 'done').length;

async function loadArch() {
  const r = await getJSON('api/tasks/archive');
  if (r) archList = r.tasks || [];
  if (archView) renderTasks();
}

function closeTasksArchQuiet() {
  archView = false;
  archQuery = '';
  if (archUI) archUI.input.value = '';
}

export function closeTasksArch() {
  closeTasksArchQuiet();
  renderTasks();
}

function archRow(n) {
  const b = el('button', 'archrow sl');
  b.type = 'button';
  const t = el('span', 'txt');
  t.append(el('b', null, 'Archived'));
  // The projects folded away say where their done items went
  const gone = board.projects.filter((p) => !board.tasks.some((x) => x.project === p.name && x.state !== 'done'));
  t.append(el('span', null, gone.length ? `${gone.map((p) => p.name).join(', ')}: all done` : `${n} done`));
  const tl = el('span', 'tile done');
  tl.append(svg(ARCH, 20));
  b.append(tl, t, svg(RIGHT, 20));
  b.addEventListener('click', () => {
    archView = true;
    history.pushState({ tarch: true }, '');
    renderTasks();
    root().parentElement.scrollTop = 0;
    loadArch();
  });
  return b;
}

function ensureArchUI() {
  if (archUI) return archUI;
  const head_ = el('div', 'ahead');
  const back = el('button', 'back sl');
  back.type = 'button';
  back.setAttribute('aria-label', 'Back to tasks');
  back.append(svg('M15 5l-7 7 7 7', 22));
  back.addEventListener('click', () => history.back());
  const count = el('span', 'count');
  head_.append(back, el('h2', null, 'Archived'), count);
  const search = el('label', 'asearch');
  const input = el('input');
  input.type = 'search';
  input.placeholder = 'Search';
  input.setAttribute('aria-label', 'Search the archive');
  input.addEventListener('input', () => {
    archQuery = input.value;
    renderArch(root());
  });
  search.append(svg('M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-3.5-3.5', 20), input);
  archUI = { head: head_, count, search, input };
  return archUI;
}

function renderArch(box) {
  const ui = ensureArchUI();
  const seen = new Set(archList.map((t) => t.id));
  const list = [...board.tasks.filter((t) => t.state === 'done' && !seen.has(t.id)), ...archList]
    .sort((a, b) => (b.done_at || b.updated || 0) - (a.done_at || a.updated || 0));
  const q = archQuery.trim().toLowerCase();
  const hits = q ? list.filter((t) => [t.id, t.title, t.project, t.owner].some((f) => f && f.toLowerCase().includes(q))) : list;
  ui.count.textContent = q ? `${hits.length} of ${list.length}` : `${list.length}`;
  if (ui.input.value !== archQuery) ui.input.value = archQuery;
  if (box.firstElementChild !== ui.head) box.replaceChildren(ui.head, ui.search);
  while (ui.search.nextSibling) ui.search.nextSibling.remove();
  const parts = [];
  if (!hits.length) parts.push(el('p', 'tasks-empty', q ? 'No matches' : 'Nothing done yet. Done items move here a day after.'));
  // By the day they were done, as the activity log
  let day = null;
  let rows = [];
  const flush = () => { if (rows.length) parts.push(head(day), group(null, rows)); rows = []; };
  for (const t of hits) {
    const d = dayLabel(t.done_at || t.updated);
    if (d !== day) { flush(); day = d; }
    const by = t.owner === 'you' || t.owner === t.project ? [] : [t.owner];
    rows.push(row(t, 'done', [t.project, ...by], { tile: false, cls: ' in', q }));
  }
  flush();
  box.append(...parts);
}

// An open task of the user's: a swipe to the right past MARK ticks it off (the circle stays the accessible way).
// Only the row's content moves; the row itself turns into the "Done" container, so the group keeps its corners.
const MARK = 96;
function swipeToTick(r, t) {
  r.classList.add('swipe');
  let start = null;
  let dx = 0;
  let on = false;
  let swipedAt = 0;
  r.addEventListener('pointerdown', (e) => {
    if (e.button) return;
    start = { x: e.clientX, y: e.clientY, id: e.pointerId };
    dx = 0;
    on = false;
  });
  r.addEventListener('pointermove', (e) => {
    if (!start || e.pointerId !== start.id) return;
    const mx = e.clientX - start.x;
    const my = e.clientY - start.y;
    if (!on) {
      // A scroll is not a swipe: the first clear direction decides.
      if (Math.abs(my) > 8 && Math.abs(my) >= Math.abs(mx)) start = null;
      if (!start || mx < 12) return;
      on = true;
      swiping = true;
      r.setPointerCapture(e.pointerId);
      r.classList.add('swiping');
    }
    const armed = dx >= MARK;
    dx = Math.max(0, mx);
    r.style.setProperty('--dx', `${dx}px`);
    if (dx >= MARK !== armed) {
      r.classList.toggle('armed', dx >= MARK);
      navigator.vibrate?.(8);
    }
  });
  const end = (e) => {
    if (!start) return;
    start = null;
    if (!on) return;
    swiping = false;
    swipedAt = Date.now();
    r.classList.remove('swiping', 'armed');
    r.style.removeProperty('--dx');
    if (e.type === 'pointerup' && dx >= MARK) {
      deferredRender = false;
      tick(t);
    } else if (deferredRender) {
      deferredRender = false;
      renderTasks();
    }
  };
  r.addEventListener('pointerup', end);
  r.addEventListener('pointercancel', end);
  // The click that ends a swipe is no tap on the circle.
  r.addEventListener('click', (e) => { if (Date.now() - swipedAt < 400) e.stopPropagation(); }, true);
}

async function tick(t, undo = true) {
  const done = t.state !== 'done';
  // Shown at once; the board that comes back over the stream confirms it
  t.state = done ? 'done' : 'open';
  t.done_at = done ? Date.now() / 1000 : null;
  renderTasks();
  try {
    await post(`api/tasks/${encodeURIComponent(t.id.replace(/^#/, ''))}/tick`, { done });
    if (undo) snack(done ? 'Task done' : 'Task reopened', { label: 'Undo', run: () => tick(t, false) });
    if (archView) loadArch();
  } catch {
    snack("Couldn't reach the server");
    loadTasks();
  }
}

let switchUI = null;

function ensureSwitcher() {
  if (switchUI) return switchUI;
  const g = el('div', 'tview');
  g.setAttribute('role', 'tablist');
  g.setAttribute('aria-label', 'Tasks view');
  const btns = new Map();
  for (const [k, label] of [['now', 'Now'], ['all', 'All tasks']]) {
    const b = el('button', 'sl', label);
    b.type = 'button';
    b.dataset.view = k;
    b.setAttribute('role', 'tab');
    b.addEventListener('click', () => {
      if (view === k) return;
      view = k;
      try { localStorage.setItem(VIEW, k); } catch {}
      renderTasks();
    });
    g.append(b);
    btns.set(k, b);
  }
  switchUI = { el: g, btns };
  return switchUI;
}

export function renderTasks() {
  const box = root();
  // Back from the archive while another lane was in front
  if (archView && !history.state?.tarch) closeTasksArchQuiet();
  if (archView) {
    renderArch(box);
    return;
  }
  if (!board.tasks.length && !board.archived) {
    box.replaceChildren(el('p', 'tasks-empty', 'No tasks'));
    return;
  }
  const sw = ensureSwitcher();
  for (const [k, b] of sw.btns) {
    const on = k === view;
    b.classList.toggle('on', on);
    b.setAttribute('aria-selected', String(on));
  }
  const nodes = view === 'now' ? now(active()) : all();
  if (box.firstElementChild !== sw.el) {
    box.replaceChildren(sw.el, ...nodes);
    return;
  }
  // Keep an already-visible All clear banner mounted so its shape pop-in does not replay on SSE ticks.
  const keepClear = nodes[0]?.classList?.contains('allclear') && sw.el.nextElementSibling?.classList?.contains('allclear');
  if (keepClear) {
    const cur = sw.el.nextElementSibling;
    const nextSpan = nodes[0].querySelector('.txt span');
    const curSpan = cur.querySelector('.txt span');
    if (curSpan && nextSpan && curSpan.textContent !== nextSpan.textContent) curSpan.textContent = nextSpan.textContent;
    while (cur.nextSibling) cur.nextSibling.remove();
    box.append(...nodes.slice(1));
  } else {
    while (sw.el.nextSibling) sw.el.nextSibling.remove();
    box.append(...nodes);
  }
}
