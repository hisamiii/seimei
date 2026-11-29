// The navigation drawer (M3 modal on compact, permanent rail at >=1080px): seimei, side threads, agents, watches, files; usage and settings at its foot.
import { $, S, hooks, el, svg, fmtPct, short, when } from './util.js';
import { fromWorker, fromSession, tile, pageOpen } from './agents.js';
import { THR } from './threads.js';
import { WATCH_ICON, due, loadWatches } from './pages.js';
import { tone } from './usage.js';
import { sheetOpen } from './sheet.js';

const wrap = $('drawer');
const panel = $('drawer-nav');
const list = $('drawer-list');
const foot = $('drawer-foot');
const desktop = matchMedia('(min-width: 1080px)');
const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const isRail = () => desktop.matches;
const CLOSE_FALLBACK_MS = 220;
const CHEV = 'm9 6 6 6-6 6';
const ARCH = 'M3 4h18v4H3zM5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4';
const FILES = 'M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 16l4.5-4.5 4 4 2.5-2.5L20 18M15.5 8.5v.01';
const TUNE = 'M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 15a2 2 0 1 1 0 4 2 2 0 0 1 0-4z';
// How many recent rows each section shows; its header opens the rest.
const RECENT = { threads: 3, agents: 4, watches: 3 };

// Set by app.js: where a pick goes (a page, a thread, the threads archive).
export const nav = { go: () => {}, thread: () => {}, agent: () => {}, threadsArchive: () => {} };

export const drawerOpen = () => !isRail() && !wrap.hidden && !wrap.classList.contains('closing');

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

function head(label, run) {
  const b = el('button', 'dhd sl');
  b.type = 'button';
  b.append(el('span', null, label), svg(CHEV, 18));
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
function recentAgents() {
  // One given to the user (released) is with their sessions now.
  const items = [...S.workers.filter((w) => w.state !== 'released').map(fromWorker), ...S.sessions.map(fromSession)]
    .filter((x) => !x.archived);
  const rank = { ask: 0, work: 1 };
  return items.sort((a, b) => (rank[a.state] ?? 2) - (rank[b.state] ?? 2) || b.since - a.since).slice(0, RECENT.agents);
}

export function renderDrawer() {
  if (!drawerOpen() && !isRail()) return;
  const tab = S.tab;
  const parts = [];
  const n = S.unread || 0;
  parts.push(item(glyph(), 'seimei', { on: tab === 'chat', run: () => nav.go('chat'),
    trail: n ? el('i', 'nbadge', n > 99 ? '99+' : String(n)) : null }));
  parts.push(el('hr'));

  parts.push(head('Side threads', () => nav.go('threads')));
  for (const t of S.threads.slice(0, RECENT.threads)) {
    parts.push(item(svg(THR, 22), t.name, { run: () => nav.thread(t.id),
      trail: t.unread ? el('i', 'nbadge', t.unread > 99 ? '99+' : String(t.unread)) : null }));
  }
  if (S.threadsArchived) parts.push(item(svg(ARCH, 22), 'Archived', { cls: 'darch', run: () => nav.threadsArchive() }));
  parts.push(el('hr'));

  parts.push(head('Agents', () => nav.go('agents')));
  for (const x of recentAgents()) {
    const name = el('b', null, x.name);
    const proj = el('small', null, x.project && x.project !== x.name ? x.project : '');
    parts.push(item(miniTile(x), [name, proj], { cls: `ag ${x.state}`, run: () => nav.agent(x.kind, x.id),
      trail: el('time', null, x.state === 'done' ? when(x.since) : short(x.since)) }));
  }
  parts.push(el('hr'));

  parts.push(head('Watches', () => nav.go('watches')));
  for (const w of S.watches.slice(0, RECENT.watches)) {
    parts.push(item(svg(WATCH_ICON[w.group] || WATCH_ICON.ping, 22), w.title, { run: () => nav.go('watches'),
      trail: w.group === 'time' ? el('time', null, due(w.at)) : null }));
  }
  parts.push(el('hr'));
  parts.push(item(svg(FILES, 22), 'Files', { on: tab === 'files', run: () => nav.go('files') }));
  list.replaceChildren(...parts);

  const w = S.usage?.windows?.five_hour;
  const pct = w ? Math.min(Math.max(Number(w.utilization || 0) * 100, 0), 100) : 0;
  const pctText = w ? fmtPct(w.utilization) : '';
  const label = w?.label || '5-hour window';
  const t = !w ? '' : S.usage.status === 'rejected' ? 'bad' : tone(w.utilization);
  const usage = item(usageRing(pct), 'Usage', { on: tab === 'usage', cls: t === 'ok' ? '' : t, run: () => nav.go('usage'),
    trail: w ? el('time', null, pctText) : null });
  usage.dataset.tone = t;
  if (w) usage.setAttribute('aria-label', `Usage, ${label} ${pctText} used`);
  foot.replaceChildren(usage, item(svg(TUNE, 22), 'Settings', { on: tab === 'settings', run: () => nav.go('settings') }));
}
hooks.drawer = renderDrawer;

// ---------- open and close ----------

// What a pick does once the drawer's history entry is gone (app.js runs it from popstate).
let after = null;
let backing = false;
let closeTimer = null;
let onEnd = null;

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

export function openDrawer() {
  if (isRail() || drawerOpen() || pageOpen() || sheetOpen()) return;
  backing = false;
  cancelClose();
  wrap.hidden = false;
  if (!history.state?.drawer) history.pushState({ drawer: true }, '');
  renderDrawer();
  loadWatches();
  list.querySelector('.ditem.on, .ditem')?.focus({ preventScroll: true });
}

function pick(run) {
  if (isRail()) return run();
  after = run;
  closeDrawer();
}

export function closeDrawer() {
  if (isRail() || !drawerOpen() || backing) return;
  if (history.state?.drawer) {
    backing = true;
    history.back();
  } else {
    drawerGone();
  }
}

desktop.addEventListener('change', () => {
  if (isRail()) {
    backing = false;
    after = null;
    finishClose();
    renderDrawer();
    loadWatches();
  }
});
if (isRail()) requestAnimationFrame(() => { renderDrawer(); loadWatches(); });

// popstate: the drawer's entry is gone; then the pick, if any.
export function drawerGone() {
  backing = false;
  const run = after;
  after = null;
  if (isRail() || wrap.hidden || reducedMotion.matches) {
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
  else $('drawer-btn').focus({ preventScroll: true });
}

$('drawer-btn').addEventListener('click', openDrawer);
$('drawer-scrim').addEventListener('click', closeDrawer);
document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && drawerOpen()) closeDrawer(); });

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

document.addEventListener('touchstart', (e) => {
  swipe = null;
  if (isRail() || e.touches.length !== 1) return;
  const open = drawerOpen();
  if (!open && (pageOpen() || sheetOpen())) return;
  const p = e.touches[0];
  swipe = { x: p.clientX, y: p.clientY, t: e.timeStamp, el: e.target, open, ours: false };
}, { passive: true });
// Not passive: once the swipe is the drawer's, the page under it does not scroll.
document.addEventListener('touchmove', (e) => {
  if (!swipe) return;
  if (e.touches.length !== 1) {
    swipe = null;
    return;
  }
  const p = e.touches[0];
  const dx = p.clientX - swipe.x, dy = p.clientY - swipe.y;
  if (!swipe.ours) {
    if (Math.hypot(dx, dy) < SLOP) return;
    const right = dx > 0;
    // A held finger is a long press (picking text, a message's menu), not a swipe.
    if (Math.abs(dx) <= Math.abs(dy) || right === swipe.open || e.timeStamp - swipe.t > HOLD || (!swipe.open && takes(swipe.el, right))) {
      swipe = null;
      return;
    }
    swipe.ours = true;
  }
  if (e.cancelable) e.preventDefault();
  if (!swipe.open && dx > COMMIT) {
    swipe = null;
    openDrawer();
  } else if (swipe.open && dx < -COMMIT) {
    swipe = null;
    closeDrawer();
  }
}, { passive: false });
document.addEventListener('touchend', () => { swipe = null; }, { passive: true });
document.addEventListener('touchcancel', () => { swipe = null; }, { passive: true });
