// The navigation drawer (M3 modal on compact, permanent rail at >=1080px): seimei, trajectory, tasks, search, side threads, agents, watches, files; usage and settings at its foot.
import { $, S, hooks, brand, el, svg, fmtPct, short, when, reduced, ICON, syncChildren, viewing } from './util.js';
import { fromWorker, fromSession, tile, pageOpen, activePage } from './agents.js';
import { THR } from './threads.js';
import { WATCH_ICON, loadWatches } from './pages.js';
import { tone, primaryUsageWindow } from './usage.js';
import { sheetOpen } from './sheet.js';
import { artifactOpen } from './artifact.js';
import { SEARCH } from './search.js';

const wrap = $('drawer');
const panel = $('drawer-nav');
const list = $('drawer-list');
const foot = $('drawer-foot');
const desktop = matchMedia('(min-width: 1080px)');
const isRail = () => desktop.matches;
const CLOSE_FALLBACK_MS = 220;
const TRAJ = 'M4 12h3.5l2.5-6 4 12 2.5-6H20';
const TASKS = 'M9 6h11M9 12h11M9 18h11M4 6.5l1.3 1.3L7.5 5.5M4 12.5l1.3 1.3L7.5 11.5M4 18.5l1.3 1.3L7.5 17.5';
const ARCH = 'M3 4h18v4H3zM5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4';
const FILES = 'M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 16l4.5-4.5 4 4 2.5-2.5L20 18M15.5 8.5v.01';
const TUNE = 'M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 15a2 2 0 1 1 0 4 2 2 0 0 1 0-4z';
// How many recent rows each expandable section shows; its header opens the rest.
const RECENT = { threads: 2, agents: 3 };

// Set by app.js: where a pick goes (a page, a thread, the threads archive, a search hit in the chat).
export const nav = { go: () => {}, thread: () => {}, agent: () => {}, threadsArchive: () => {}, chatEvent: () => {} };

// What a pick does once the drawer's history entry is gone (app.js runs it from popstate).
let after = null;
let backing = false;
let reopen = false;
let closeTimer = null;
let onEnd = null;

export const drawerOpen = () => !isRail() && !wrap.hidden && !wrap.classList.contains('closing') && (!backing || reopen);

function item(icon, label, { trail = null, on = false, cls = '', run }) {
  const b = el('button', `ditem sl${on ? ' on' : ''}${cls ? ` ${cls}` : ''}`);
  b.type = 'button';
  const lbl = el('span', 'lbl');
  if (typeof label === 'string') lbl.textContent = label;
  else lbl.append(...label);
  b.append(icon, lbl);
  if (trail) b.append(trail);
  if (on) b.setAttribute('aria-current', 'page');
  b.addEventListener('click', () => pick(run));
  return b;
}

function setOn(b, on) {
  b.classList.toggle('on', on);
  if (on) b.setAttribute('aria-current', 'page');
  else b.removeAttribute('aria-current');
}

// Plain muted trailing count (matches Usage percentage) for passive sidebar numbers.
function setCount(b, n) {
  let c = b.querySelector(':scope > .dcount');
  if (!n) {
    c?.remove();
    return;
  }
  const text = n > 99 ? '99+' : String(n);
  if (!c) {
    c = el('span', 'dcount', text);
    b.append(c);
  } else if (c.textContent !== text) {
    c.textContent = text;
  }
}

// Attention badge reserved strictly for items genuinely needing the user (asks or failures).
function setAttn(b, n) {
  let badge = b.querySelector(':scope > .nbadge');
  if (!n) {
    badge?.remove();
    return;
  }
  const text = n > 99 ? '99+' : String(n);
  if (!badge) {
    badge = el('i', 'nbadge attn', text);
    b.append(badge);
  } else if (badge.textContent !== text) {
    badge.textContent = text;
  }
}

function head(label, run) {
  const b = el('button', 'dhd sl');
  b.type = 'button';
  b.append(el('span', null, label), svg(ICON.chev, 18));
  b.addEventListener('click', () => pick(run));
  return b;
}

function glyph() {
  const g = el('i', 'glyph');
  g.setAttribute('aria-hidden', 'true');
  return g;
}

function usageRing(pct) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('class', 'ring-ico');
  s.setAttribute('width', '24');
  s.setAttribute('height', '24');
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('aria-hidden', 'true');
  s.innerHTML = `<circle class="t" cx="12" cy="12" r="8.5"/><circle class="f" cx="12" cy="12" r="8.5" pathLength="100" stroke-dasharray="${pct.toFixed(2)} 100"/>`;
  return s;
}

function miniTile(x) {
  const t = tile(x);
  t.classList.add('mini');
  return t;
}

// The agents the user last heard from: what asks and works first, then the newest.
let recentWorkers = null;
let recentSessions = null;
let recentCache = [];
function recentAgents() {
  if (recentWorkers === S.workers && recentSessions === S.sessions) return recentCache;
  recentWorkers = S.workers;
  recentSessions = S.sessions;
  // One given to the user (released) is with their sessions now.
  const items = [...S.workers.filter((w) => w.state !== 'released').map(fromWorker), ...S.sessions.map(fromSession)]
    .filter((x) => !x.archived);
  const named = items.filter((x) => !x.untitled);
  const pool = named.length ? named : items;
  const rank = { ask: 0, work: 1 };
  recentCache = pool.sort((a, b) => (rank[a.state] ?? 2) - (rank[b.state] ?? 2) || b.since - a.since).slice(0, RECENT.agents);
  return recentCache;
}

// Persistent drawer nodes so SSE ticks patch in place without dropping focus or restarting animations.
let ui = null;
const threadNodes = new Map();
const agentNodes = new Map();

function ensureUI() {
  if (ui) return ui;
  const seimei = item(glyph(), brand(), { run: () => nav.go('chat') });
  const seimeiLbl = seimei.querySelector('.lbl');
  const trajectory = item(svg(TRAJ, 22), 'Trajectory', { run: () => nav.go('trajectory') });
  const tasks = item(svg(TASKS, 22), 'Tasks', { run: () => nav.go('tasks') });
  const search = item(svg(SEARCH, 22), 'Search', { run: () => nav.go('search') });
  const hrs = [el('hr'), el('hr'), el('hr')];
  const hdThreads = head('Side threads', () => nav.go('threads'));
  const darch = item(svg(ARCH, 22), 'Archived', { cls: 'darch', run: () => nav.threadsArchive() });
  const hdAgents = head('Agents', () => nav.go('agents'));
  const watches = item(svg(WATCH_ICON.time, 22), 'Watches', { run: () => nav.go('watches') });
  const files = item(svg(FILES, 22), 'Files', { run: () => nav.go('files') });

  const uRing = usageRing(0);
  const uFill = uRing.querySelector('.f');
  const uTime = el('time');
  uTime.hidden = true;
  const usage = item(uRing, 'Usage', { trail: uTime, run: () => nav.go('usage') });
  const settings = item(svg(TUNE, 22), 'Settings', { run: () => nav.go('settings') });
  foot.replaceChildren(usage, settings);

  ui = { seimei, seimeiLbl, trajectory, tasks, search, hrs, hdThreads, darch, hdAgents, watches, files, usage, uFill, uTime, settings };
  return ui;
}

export function renderDrawer() {
  if (!drawerOpen() && !isRail()) return;
  const d = ensureUI();
  const tab = S.tab;
  const open = activePage();
  const parts = [];
  const b = brand();
  if (d.seimeiLbl && d.seimeiLbl.textContent !== b) d.seimeiLbl.textContent = b;
  setOn(d.seimei, tab === 'chat' && !open);
  const chatAttn = hooks.seimeiAttnCount?.() || 0;
  setAttn(d.seimei, chatAttn);
  setCount(d.seimei, chatAttn ? 0 : (S.unread || 0));
  setOn(d.trajectory, tab === 'trajectory' && !open);
  setOn(d.tasks, tab === 'tasks' && !open);
  setCount(d.tasks, S.tasksCount || 0);
  setOn(d.search, tab === 'search' && !open);
  setOn(d.hdThreads, tab === 'threads' && !open);
  parts.push(d.seimei, d.trajectory, d.tasks, d.search, d.hrs[0], d.hdThreads);

  const liveThreads = new Set();
  for (const t of S.threads.slice(0, RECENT.threads)) {
    liveThreads.add(t.id);
    let rec = threadNodes.get(t.id);
    if (!rec) {
      const node = item(svg(THR, 22), t.name, { run: () => nav.thread(t.id) });
      rec = { el: node, lbl: node.querySelector('.lbl') };
      threadNodes.set(t.id, rec);
    }
    if (rec.lbl.textContent !== t.name) rec.lbl.textContent = t.name;
    setOn(rec.el, open?.kind === 'thread' && open.id === t.id);
    setCount(rec.el, t.unread || 0);
    parts.push(rec.el);
  }
  for (const k of [...threadNodes.keys()]) if (!liveThreads.has(k)) threadNodes.delete(k);
  if (S.threadsArchived) parts.push(d.darch);
  setOn(d.hdAgents, tab === 'agents' && !open);
  parts.push(d.hrs[1], d.hdAgents);

  const liveAgents = new Set();
  for (const x of recentAgents()) {
    const key = `${x.kind}:${x.id}`;
    liveAgents.add(key);
    const tileKey = `${x.state}:${!!x.bad}:${x.end || ''}:${x.name}:${x.project || ''}`;
    const projText = x.project && x.project !== x.name ? x.project : '';
    const timeText = x.state === 'done' ? when(x.since) : short(x.since);
    const isActive = open?.kind === x.kind && String(open.id) === String(x.id);
    let rec = agentNodes.get(key);
    if (!rec) {
      const nameEl = el('b', null, x.name);
      const projEl = el('small', null, projText);
      const timeEl = el('time', null, timeText);
      const tEl = miniTile(x);
      const node = item(tEl, [nameEl, projEl], { cls: `ag ${x.state}`, on: isActive, run: () => nav.agent(x.kind, x.id), trail: timeEl });
      rec = { el: node, tile: tEl, tileKey, nameEl, projEl, timeEl };
      agentNodes.set(key, rec);
    } else {
      const cls = `ditem sl ag ${x.state}${isActive ? ' on' : ''}`;
      if (rec.el.className !== cls) rec.el.className = cls;
      if (isActive) rec.el.setAttribute('aria-current', 'page');
      else rec.el.removeAttribute('aria-current');
      if (rec.nameEl.textContent !== x.name) rec.nameEl.textContent = x.name;
      if (rec.projEl.textContent !== projText) rec.projEl.textContent = projText;
      if (rec.timeEl.textContent !== timeText) rec.timeEl.textContent = timeText;
      if (rec.tileKey !== tileKey) {
        const nextTile = miniTile(x);
        rec.tile.replaceWith(nextTile);
        rec.tile = nextTile;
        rec.tileKey = tileKey;
      }
    }
    parts.push(rec.el);
  }
  for (const k of [...agentNodes.keys()]) if (!liveAgents.has(k)) agentNodes.delete(k);

  // Compact 1-row sidebar items: Watches (via /api/panels) and Files with quiet muted counts.
  const watchPanel = (S.panels || []).find((p) => p && p.id === 'watches');
  const watchCount = watchPanel?.badge ? Number(watchPanel.badge) || S.watches.length : S.watches.length;
  setOn(d.watches, tab === 'watches' && !open);
  setCount(d.watches, watchCount);
  setOn(d.files, tab === 'files' && !open);
  setCount(d.files, S.filesCount || 0);
  parts.push(d.hrs[2], d.watches, d.files);
  syncChildren(list, parts);
  syncDrawerFade();

  const w = primaryUsageWindow(S.usage);
  const pct = w ? Math.min(Math.max(Number(w.utilization || 0) * 100, 0), 100) : 0;
  const pctText = w ? fmtPct(w.utilization) : '';
  const label = w?.label || 'Quota window';
  const t = !w ? '' : S.usage.status === 'rejected' ? 'bad' : tone(w.utilization);
  setOn(d.usage, tab === 'usage' && !open);
  d.usage.classList.toggle('warn', t === 'warn');
  d.usage.classList.toggle('bad', t === 'bad');
  d.usage.dataset.tone = t;
  const dash = `${pct.toFixed(2)} 100`;
  if (d.uFill.getAttribute('stroke-dasharray') !== dash) d.uFill.setAttribute('stroke-dasharray', dash);
  d.uTime.hidden = !w;
  if (w && d.uTime.textContent !== pctText) d.uTime.textContent = pctText;
  if (w) d.usage.setAttribute('aria-label', `Usage, ${label} ${pctText} used`);
  else d.usage.removeAttribute('aria-label');
  setOn(d.settings, tab === 'settings' && !open);
}

function syncDrawerFade() {
  const more = list.scrollHeight - list.scrollTop - list.clientHeight > 6;
  list.classList.toggle('has-more', more);
}
list.addEventListener('scroll', syncDrawerFade, { passive: true });
addEventListener('resize', syncDrawerFade);
hooks.drawer = renderDrawer;

// ---------- open and close ----------

function cancelClose() {
  if (onEnd) {
    panel.removeEventListener('animationend', onEnd);
    onEnd = null;
  }
  if (closeTimer) {
    clearTimeout(closeTimer);
    closeTimer = null;
  }
  wrap.classList.remove('closing');
}

function finishClose() {
  cancelClose();
  wrap.hidden = true;
}

function openDrawer() {
  if (isRail() || pageOpen() || sheetOpen()) return;
  if (backing) {
    // A close's history.back() is still in flight; keep the drawer open and re-push once popstate settles.
    reopen = true;
    after = null;
    cancelClose();
    wrap.hidden = false;
    renderDrawer();
    loadWatches();
    panel.setAttribute('tabindex', '-1');
    panel.focus({ preventScroll: true });
    return;
  }
  if (drawerOpen()) return;
  reopen = false;
  cancelClose();
  wrap.hidden = false;
  if (!history.state?.drawer) history.pushState({ drawer: true }, '');
  renderDrawer();
  loadWatches();
  panel.setAttribute('tabindex', '-1');
  panel.focus({ preventScroll: true });
}

function pick(run) {
  if (isRail()) return run();
  after = run;
  closeDrawer();
}

export function closeDrawer() {
  if (isRail()) return;
  if (backing) {
    reopen = false;
    return;
  }
  if (!drawerOpen()) return;
  if (history.state?.drawer) {
    backing = true;
    history.back();
  } else {
    drawerGone();
  }
}

desktop.addEventListener('change', () => {
  if (isRail()) {
    const hadBack = backing;
    reopen = false;
    after = null;
    finishClose();
    if (!hadBack && history.state?.drawer) {
      backing = true;
      history.back();
    }
    renderDrawer();
    loadWatches();
  }
});
if (isRail()) requestAnimationFrame(() => { renderDrawer(); loadWatches(); });

// popstate: the drawer's entry is gone; then the pick, if any.
function drawerGone() {
  backing = false;
  const run = after;
  after = null;
  if (isRail() || wrap.hidden || reduced()) {
    finishClose();
  } else {
    cancelClose();
    wrap.classList.add('closing');
    onEnd = (e) => {
      if (e.target === panel && e.animationName === 'drawerOut') finishClose();
    };
    panel.addEventListener('animationend', onEnd);
    closeTimer = setTimeout(finishClose, CLOSE_FALLBACK_MS);
  }
  // Closed without a pick: focus goes back to the menu icon
  if (run) run();
  else if (!isRail()) $('drawer-btn').focus({ preventScroll: true });
}

// Handles popstate for drawer closes, preserving a 0ms reopen.
export function drawerPop() {
  if (backing) {
    backing = false;
    if (reopen) {
      reopen = false;
      if (!isRail() && !wrap.hidden && !history.state?.drawer) history.pushState({ drawer: true }, '');
      return true;
    }
    drawerGone();
    return true;
  }
  if (drawerOpen() && !history.state?.drawer) {
    drawerGone();
    return true;
  }
  return false;
}

$('drawer-btn').addEventListener('click', openDrawer);
$('drawer-scrim').addEventListener('click', closeDrawer);

// A sideways swipe anywhere opens it, and one back to the left closes it.
// The screen's edges belong to the phone's back gesture, so the swipe cannot wait for an edge.
// The first clear direction past SLOP decides: mostly sideways and toward the drawer's side is the drawer's, unless what is under the finger takes it.
const SLOP = 10;
const COMMIT = 56;
const HOLD = 500;
let swipe = null;

// Whether something under the finger takes a sideways swipe itself: a box that can still scroll that way, or a task row (a swipe right ticks it).
function takes(el, right) {
  for (; el && el !== document.body; el = el.parentElement) {
    if (right && el.classList.contains('swipe')) return true;
    if (el.scrollWidth > el.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(el).overflowX)) {
      if (right ? el.scrollLeft > 0 : el.scrollLeft + el.clientWidth < el.scrollWidth - 1) return true;
    }
  }
  return false;
}

// Attach the non-passive touchmove listener only while a swipe candidate is active so vertical scrolls stay on the compositor.
function endSwipe() {
  swipe = null;
  document.removeEventListener('touchmove', onSwipeMove);
}

function onSwipeMove(e) {
  if (!swipe) return endSwipe();
  if (e.touches.length !== 1) return endSwipe();
  const p = e.touches[0];
  const dx = p.clientX - swipe.x, dy = p.clientY - swipe.y;
  if (!swipe.ours) {
    if (Math.hypot(dx, dy) < SLOP) return;
    const right = dx > 0;
    // A held finger is a long press (picking text, a message's menu), not a swipe.
    if (Math.abs(dx) <= Math.abs(dy) || right === swipe.open || e.timeStamp - swipe.t > HOLD || (!swipe.open && takes(swipe.el, right))) {
      return endSwipe();
    }
    swipe.ours = true;
  }
  if (e.cancelable) e.preventDefault();
  if (!swipe.open && dx > COMMIT) {
    endSwipe();
    openDrawer();
  } else if (swipe.open && dx < -COMMIT) {
    endSwipe();
    closeDrawer();
  }
}

document.addEventListener('touchstart', (e) => {
  endSwipe();
  if (isRail() || e.touches.length !== 1) return;
  const open = drawerOpen();
  if (!open && (pageOpen() || sheetOpen() || viewing() || artifactOpen())) return;
  const p = e.touches[0];
  swipe = { x: p.clientX, y: p.clientY, t: e.timeStamp, el: e.target, open, ours: false };
  document.addEventListener('touchmove', onSwipeMove, { passive: false });
}, { passive: true });
document.addEventListener('touchend', endSwipe, { passive: true });
document.addEventListener('touchcancel', endSwipe, { passive: true });
