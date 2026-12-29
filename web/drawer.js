// The navigation rail: 5 M3E destinations, up to 3 recent threads, and Usage/Settings at the foot.
import { $, h, svg, patch, ICON } from './dom.js';
import { S, hooks, brand, fmtPct, reduced, viewing } from './core.js';
import { overlay, sheetOpen, ring } from './ui.js';
import { pageOpen, activePage, openDraft } from './agents.js';
import { THR } from './threads.js';
import { loadWatches } from './pages.js';
import { tone, primaryUsageWindow } from './usage.js';
import { artifactOpen } from './artifact.js';

const wrap = $('drawer'), panel = $('drawer-nav'), list = $('drawer-list'), foot = $('drawer-foot');
const rail = matchMedia('(min-width: 600px)');
const isRail = () => rail.matches;
export const nav = { go: () => {}, thread: () => {}, agent: () => {}, threadsArchive: () => {}, chatEvent: () => {} };
let after = null;

const ov = overlay({ wrap, panel, stateKey: 'drawer', animOut: 'drawerOut' });
export const drawerOpen = () => !isRail() && ov.isOpen();

const isSubswarm = (t) => !!(t.shikigami || t.by === 'seimei' || t.multi || t.kind === 'subswarm');
const threadAttn = (t) => Number(t.attn || t.asks || 0) || (t.state === 'asking' || t.state === 'failed' ? 1 : 0);

let ui = null;
function ensureUI() {
  if (ui) return ui;
  const dest = {};
  const item = (tab, icon, label, trail = null) => {
    const b = h('button', { class: 'ditem sl', type: 'button', dataset: { go: tab } }, svg(icon, 20), h('span', { class: 'lbl' }, label), trail);
    dest[tab] = b;
    return b;
  };
  const tasksCount = h('span', { class: 'dcount' });
  const dests = [
    item('chat', ICON.thr, 'Chat'),
    item('tasks', ICON.tasks, 'Tasks', tasksCount),
    item('agents', ICON.agents, 'Agents'),
    item('threads', ICON.thread, 'Threads'),
    item('library', ICON.files, 'Library'),
  ];
  const recentsHead = h('div', { class: 'dsec' }, h('span', { class: 'dsec-lbl' }, 'Recents'),
    h('button', { class: 'dsec-add sl', type: 'button', dataset: { go: 'threads' } }, 'See all'));
  const recents = h('div', { class: 'drecents' });
  list.replaceChildren(...dests, recentsHead, recents);

  const usageRing = ring(0, 24);
  const uFill = usageRing.querySelector('.f');
  const uTime = h('time', { hidden: true });
  const usageBtn = h('button', { class: 'ditem sl', type: 'button', dataset: { go: 'usage' } }, usageRing, h('span', { class: 'lbl' }, 'Usage'), uTime);
  const settingsBtn = h('button', { class: 'ditem sl', type: 'button', dataset: { go: 'settings' } }, svg(ICON.tune, 20), h('span', { class: 'lbl' }, 'Settings'));
  foot.replaceChildren(usageBtn, settingsBtn);
  ui = { dest, tasksCount, recentsHead, recents, usageBtn, uFill, uTime, settingsBtn };
  return ui;
}

function setOn(b, on) {
  b.classList.toggle('on', on);
  if (on) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current');
}
function setCount(b, n) {
  let c = b.querySelector(':scope > .dcount');
  if (!n) { c?.remove(); return; }
  const text = n > 99 ? '99+' : String(n);
  if (!c) { c = h('span', { class: 'dcount' }, text); b.append(c); }
  else if (c.textContent !== text) c.textContent = text;
}

export function renderDrawer() {
  if (!drawerOpen() && !isRail()) return;
  const d = ensureUI();
  const tab = S.tab, open = activePage();
  setOn(d.dest.chat, ['chat', 'trajectory', 'search'].includes(tab) && !open);
  setOn(d.dest.tasks, tab === 'tasks' && !open);
  setOn(d.dest.agents, tab === 'agents' && !open);
  setOn(d.dest.threads, tab === 'threads' && !open);
  setOn(d.dest.library, tab === 'library' && !open);
  setCount(d.dest.tasks, S.tasksCount || 0);

  const live = S.threads.slice(0, 3);
  const rows = live.map((t) => {
    const attn = threadAttn(t);
    return h('button', { class: 'ditem sl', type: 'button', dataset: { key: `t:${t.id}`, thread: t.id } },
      svg(isSubswarm(t) ? ICON.subswarm : THR, 20), h('span', { class: 'lbl' }, t.name),
      attn ? h('span', { class: 'dcount warn' }, attn > 99 ? '99+' : String(attn)) : null);
  });
  patch(d.recents, rows, 'key');
  d.recentsHead.hidden = !live.length;
  d.recents.hidden = !live.length;

  const w = primaryUsageWindow(S.usage);
  const pct = w ? Math.min(Math.max(Number(w.utilization || 0) * 100, 0), 100) : 0;
  const pctText = w ? fmtPct(w.utilization) : '';
  const label = w?.label || 'Quota window';
  const t = !w ? '' : S.usage.status === 'rejected' ? 'bad' : tone(w.utilization);
  setOn(d.usageBtn, tab === 'usage' && !open);
  d.usageBtn.classList.toggle('warn', t === 'warn');
  d.usageBtn.classList.toggle('bad', t === 'bad');
  d.usageBtn.dataset.tone = t;
  const dash = `${pct.toFixed(2)} 100`;
  if (d.uFill.getAttribute('stroke-dasharray') !== dash) d.uFill.setAttribute('stroke-dasharray', dash);
  d.uTime.hidden = !w;
  if (w && d.uTime.textContent !== pctText) d.uTime.textContent = pctText;
  if (w) d.usageBtn.setAttribute('aria-label', `Usage, ${label} ${pctText} used`);
  else d.usageBtn.removeAttribute('aria-label');
  setOn(d.settingsBtn, tab === 'settings' && !open);
  syncDrawerFade();
}

function syncDrawerFade() {
  const more = list.scrollHeight - list.scrollTop - list.clientHeight > 6;
  list.classList.toggle('has-more', more);
}
list.addEventListener('scroll', syncDrawerFade, { passive: true });
addEventListener('resize', syncDrawerFade);
hooks.drawer = renderDrawer;

panel.addEventListener('click', (e) => {
  const go = e.target.closest('[data-go]');
  if (go) { pick(() => nav.go(go.dataset.go)); return; }
  const th = e.target.closest('[data-thread]');
  if (th) pick(() => nav.thread(th.dataset.thread));
});

function openDrawer() {
  if (isRail() || pageOpen() || sheetOpen() || ov.isOpen()) return;
  ov.open();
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
  if (isRail() || !ov.isOpen()) return;
  const hadState = !!history.state?.drawer;
  ov.close();
  if (!hadState) {
    const run = after;
    after = null;
    if (run) run();
    else if (!isRail()) $('drawer-btn').focus({ preventScroll: true });
  }
}
export function drawerPop() {
  const handled = ov.pop();
  if (!handled) return false;
  if (ov.isOpen()) return true;
  const run = after;
  after = null;
  if (run) run();
  else if (!isRail()) $('drawer-btn').focus({ preventScroll: true });
  return true;
}

rail.addEventListener('change', () => {
  if (isRail()) {
    after = null;
    ov.finishClose();
    if (history.state?.drawer) history.back();
    renderDrawer();
    loadWatches();
  } else renderDrawer();
});
if (isRail()) requestAnimationFrame(() => { renderDrawer(); loadWatches(); });

$('drawer-btn').addEventListener('click', openDrawer);
$('drawer-scrim').addEventListener('click', closeDrawer);

// Sideways swipe opens the drawer, and one back to the left closes it.
const SLOP = 10, COMMIT = 56, HOLD = 500;
let swipe = null;
function takes(el, right) {
  for (; el && el !== document.body; el = el.parentElement) {
    if (right && el.classList.contains('swipe')) return true;
    if (el.scrollWidth > el.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(el).overflowX)) {
      if (right ? el.scrollLeft > 0 : el.scrollLeft + el.clientWidth < el.scrollWidth - 1) return true;
    }
  }
  return false;
}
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
    if (Math.abs(dx) <= Math.abs(dy) || right === swipe.open || e.timeStamp - swipe.t > HOLD || (!swipe.open && takes(swipe.el, right))) return endSwipe();
    swipe.ours = true;
  }
  if (e.cancelable) e.preventDefault();
  if (!swipe.open && dx > COMMIT) { endSwipe(); openDrawer(); }
  else if (swipe.open && dx < -COMMIT) { endSwipe(); closeDrawer(); }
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
