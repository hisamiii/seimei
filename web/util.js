// Helpers and the state every part of the page shares.

export const $ = (id) => document.getElementById(id);
export const finePointer = matchMedia('(pointer: fine)').matches;
const lessMotion = matchMedia('(prefers-reduced-motion: reduce)');
export const reduced = () => lessMotion.matches;
// Screen transitions use M3E spatial spring and effects easings; reduced motion gets a short fade.
const EASE_IN = 'linear(0, .103, .3, .506, .684, .817, .907, .962, .994, 1.009, 1.014, 1.014, 1.012, 1.008, 1.006, 1.003, 1)';
const EASE_OUT = 'linear(0, .269, .585, .788, .897, .951, .978, .99, .995, .998, 1)';
export function enter(node, from, ms = 370) {
  // A leave holds its end state (fill forwards) until the node is hidden: drop it, or it covers this enter
  node._leave?.cancel();
  if (reduced()) return node.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 150 });
  return node.animate([{ transform: from }, { transform: 'none' }], { duration: ms, easing: EASE_IN });
}
export function leave(node, to, ms = 180) {
  node._leave = reduced() ? node.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 100, fill: 'forwards' })
    : node.animate([{ transform: 'none' }, { transform: to }], { duration: ms, easing: EASE_OUT, fill: 'forwards' });
  return node._leave;
}

// The one quiet live region: a short line when a card arrives, a reply finishes or a card settles
export function say(text) {
  const r = document.getElementById('say');
  if (!r || !text) return;
  r.textContent = '';
  requestAnimationFrame(() => { r.textContent = text; });
}

// An M3 dialog for what can't be undone: a headline that asks, a body, Cancel and a verb
export function ask({ headline, body, confirm, danger = false }) {
  return new Promise((done) => {
    const d = el('dialog', 'dlg');
    d.setAttribute('aria-labelledby', 'dlg-h');
    const h = el('h2', null, headline);
    h.id = 'dlg-h';
    const acts = el('div', 'acts');
    const no = el('button', 'btn text sl', 'Cancel');
    const yes = el('button', `btn text sl${danger ? ' danger' : ''}`, confirm);
    no.type = yes.type = 'button';
    acts.append(no, yes);
    d.append(h, el('p', null, body), acts);
    const back = document.activeElement;
    const close = (v) => { d.close(); d.remove(); back?.focus?.(); done(v); };
    no.addEventListener('click', () => close(false));
    yes.addEventListener('click', () => close(true));
    d.addEventListener('cancel', (e) => { e.preventDefault(); close(false); });
    d.addEventListener('click', (e) => { if (e.target === d) close(false); });
    document.body.append(d);
    d.showModal();
    no.focus();
  });
}

// Live state; app.js routes stream events into it and the views read it.
export const S = {
  brand: document.querySelector('meta[name="application-name"]')?.content?.trim() || 'seimei',
  online: false,
  awaySince: null,
  session: { connected: false, busy: false },
  status: { s: 'connecting', text: 'connecting' },
  tab: 'chat',
  unread: 0,
  threads: [],
  workers: [],
  workersTotal: 0,
  sessions: [],
  usage: null,
  // Voice mode is on in the server, and a call runs (voice.js).
  voice: false,
  onCall: false,
  harnesses: {},
  harnessList: [],
  defaultHarness: '',
  threadHarness: '',
  tasksCount: 0,
  tasksNeeds: 0,
  filesCount: 0,
};

// Set by app.js: redraw the header and the drawer after state changes.
export const hooks = { chrome: () => {} };

export const brand = () => S.brand || 'seimei';
export const whoName = (who) => (!who || who === 'seimei' ? brand() : who);

export function applyBrand(name) {
  const next = typeof name === 'string' && name.trim() ? name.trim() : S.brand || 'seimei';
  if (next === S.brand) return;
  S.brand = next;
  document.title = next;
  const hello = $('hello-name');
  if (hello) hello.textContent = next;
  const input = $('input');
  if (input) {
    input.placeholder = `Message ${next}`;
    input.setAttribute('aria-label', `Message ${next}`);
  }
  hooks.chrome();
}

export function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}

// Reconcile a container's children in place without detaching already-mounted nodes.
export function syncChildren(parent, next) {
  const keep = new Set(next);
  for (const child of [...parent.children]) {
    if (!keep.has(child)) child.remove();
  }
  for (let i = 0; i < next.length; i++) {
    if (parent.children[i] !== next[i]) parent.insertBefore(next[i], parent.children[i] || null);
  }
}

export function svg(path, size = 16) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('width', size);
  s.setAttribute('height', size);
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('fill', 'none');
  s.setAttribute('stroke', 'currentColor');
  s.setAttribute('stroke-width', '2');
  s.setAttribute('stroke-linecap', 'round');
  s.setAttribute('stroke-linejoin', 'round');
  s.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  p.setAttribute('d', path);
  s.append(p);
  return s;
}

// The message a link or a search hit leads to, centred and flashed: its own node, not the day chip or lead-in line drawn with its id.
export function flash(root, id) {
  const node = root.querySelector(`[data-id="${id}"]:not(.day, .trig, .evline)`) || root.querySelector(`[data-id="${id}"]`);
  if (!node) return null;
  node.scrollIntoView({ block: 'center' });
  node.classList.remove('flash');
  void node.offsetWidth;
  node.classList.add('flash');
  return node;
}

const CLOCK_FMT = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const DAY_LONG_FMT = new Intl.DateTimeFormat(undefined, { weekday: 'long', day: 'numeric', month: 'long' });
const DAY_SHORT_FMT = new Intl.DateTimeFormat(undefined, { day: 'numeric', month: 'short' });

export const clock = (t) => CLOCK_FMT.format(new Date(t * 1000));
export const dayKey = (t) => new Date(t * 1000).toDateString();
export const home = (p) => (p || '').replace(/^\/home\/[^/]+/, '~');
// A shikigami's identity: an M3 Expressive shape (style.css), the same for a name everywhere, and a phase so working tiles don't morph in step.
// The order and the salt keep each name on its shape.
const SHAPES = ['cookie4', 'cookie12', 'cookie6', 'sunny', 'cookie9', 'flower', 'clover8', 'clover4', 'puffy-diamond', 'gem', 'pentagon'];
function nameHash(name) {
  let h = 0;
  for (const c of name || '') h = (h * 101 + c.charCodeAt(0)) >>> 0;
  return h;
}
const shapeOf = (name) => SHAPES[nameHash(name) % SHAPES.length];
function phaseOf(name) {
  let x = (nameHash(name) ^ 736562) >>> 0;
  x = (x ^ (x >>> 16)) >>> 0;
  x = Math.imul(x, 0x45d9f3b) >>> 0;
  x = (x ^ (x >>> 16)) >>> 0;
  return (x % 96) * 50;
}
export function wearShape(node, name) {
  node.style.setProperty('--me', `var(--shape-${shapeOf(name)})`);
  // Into the 4.8 s morph cycle of a working tile; the turn keeps its own time
  node.style.animationDelay = `-${phaseOf(name)}ms, 0ms`;
}
export const plural = (n, one, many) => (n === 1 ? one : `${n} ${many}`);

export function dayLabel(t) {
  const d = new Date(t * 1000);
  const yesterday = new Date(Date.now() - 864e5);
  if (d.toDateString() === new Date().toDateString()) return 'Today';
  if (d.toDateString() === yesterday.toDateString()) return 'Yesterday';
  return DAY_LONG_FMT.format(d);
}

export const short = (t) => {
  const s = Math.max(0, Date.now() / 1000 - t);
  return s < 60 ? 'now' : s < 3600 ? `${Math.floor(s / 60)}m` : s < 86400 ? `${Math.floor(s / 3600)}h` : `${Math.floor(s / 86400)}d`;
};

export const ago = (t) => {
  const s = Math.max(0, Date.now() / 1000 - t);
  return s < 60 ? 'just now' : `${short(t)} ago`;
};

// Compact duration: 12s, 40m, 1h 52m, 1h, 3d.
export function duration(sec) {
  const s = Math.max(0, Math.round(sec || 0));
  if (s < 60) return `${s}s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m`;
  if (m < 2880) {
    const h = Math.floor(m / 60);
    const rem = m % 60;
    return rem ? `${h}h ${rem}m` : `${h}h`;
  }
  return `${Math.round(m / 1440)}d`;
}

export const fmtPct = (u) => `${Number(Math.max(0, Number(u || 0) * 100).toFixed(2))}%`;
export const fmtUsd = (n) => {
  const v = Number(n || 0);
  return `$${v >= 100 ? Math.round(v).toLocaleString('en-US') : v.toFixed(2)}`;
};

// Shared autosize helper for chat and agent-page composers.
export function autosizeField(inp, state, maxH = 168, onGrow = null) {
  const len = inp.value.length;
  if (!len) {
    state.len = 0;
    if (inp.style.height) {
      inp.style.height = '';
      state.h = state.base || inp.offsetHeight;
      onGrow?.();
    }
    return;
  }
  if (!inp.offsetHeight) return;
  if (!state.base) state.base = inp.offsetHeight;
  if (!state.h) state.h = inp.offsetHeight;
  let next = state.h;
  if (inp.scrollHeight > state.h) {
    next = Math.min(inp.scrollHeight, maxH);
  } else if (len <= (state.len || 0) && state.h > state.base) {
    const field = inp.parentElement;
    const lock = field ? field.offsetHeight : 0;
    if (field && lock) field.style.minHeight = `${lock}px`;
    inp.style.height = 'auto';
    next = Math.max(state.base, Math.min(inp.scrollHeight, maxH));
    inp.style.height = `${next}px`;
    if (field) field.style.minHeight = '';
  }
  state.len = len;
  if (next !== state.h) {
    inp.style.height = `${next}px`;
    state.h = next;
    onGrow?.();
  }
}

export const DEFAULT_MODELS = ['opus', 'sonnet', 'haiku'];
export const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'];
const EFFORT_LABELS = { low: 'Low', medium: 'Medium', high: 'High', xhigh: 'Extra high', max: 'Max', default: 'Default' };
export const humanEffort = (v) => EFFORT_LABELS[v] || (v ? v.charAt(0).toUpperCase() + v.slice(1) : 'Default');
export const humanModel = (v) => (v ? v.charAt(0).toUpperCase() + v.slice(1) : 'Default');

function parseHarnesses(raw) {
  const out = {};
  const list = [];
  if (!raw || typeof raw !== 'object') return { out, list };
  const entries = Array.isArray(raw)
    ? raw.filter((v) => v && typeof v === 'object' && v.id).map((v) => [v.id, v])
    : Object.entries(raw);
  for (const [k, v] of entries) {
    if (!v || typeof v !== 'object') continue;
    const id = String(k).replace(/^acp:/, '');
    const models = Array.isArray(v.models) ? v.models.filter((m) => typeof m === 'string' && m) : null;
    const hasEfforts = Array.isArray(v.efforts);
    const effort = hasEfforts ? v.efforts.length > 0
      : typeof v.effort === 'boolean' ? v.effort
      : typeof v.supports_effort === 'boolean' ? v.supports_effort
      : true;
    const efforts = hasEfforts ? v.efforts.filter((e) => typeof e === 'string' && e) : (effort ? EFFORTS : []);
    const item = {
      id,
      label: v.label || id.charAt(0).toUpperCase() + id.slice(1),
      models,
      default_model: v.default_model || '',
      default_effort: v.default_effort || '',
      effort,
      efforts,
      capabilities: v.capabilities || null,
    };
    out[id] = item;
    list.push(item);
  }
  return { out, list };
}

export function setHello(data) {
  if (!data || typeof data !== 'object') return;
  const h = data.harnesses;
  if (h && typeof h === 'object') {
    const src = Array.isArray(h.items) && h.items.length ? h.items : (h.list && typeof h.list === 'object' ? h.list : h);
    const parsed = parseHarnesses(src);
    S.harnesses = parsed.out;
    S.harnessList = parsed.list;
    if (typeof h.default === 'string') S.defaultHarness = h.default.replace(/^acp:/, '');
    if (typeof h.thread === 'string') S.threadHarness = h.thread.replace(/^acp:/, '');
  }
  if (typeof data.default_harness === 'string') S.defaultHarness = data.default_harness.replace(/^acp:/, '');
  else if (!S.defaultHarness && typeof data.harness === 'string') S.defaultHarness = data.harness.replace(/^acp:/, '');
  if (Array.isArray(data.models) && !Object.keys(S.harnesses).length) {
    const models = data.models.filter((m) => typeof m === 'string' && m);
    if (models.length) {
      const def = { id: 'default', label: 'Default', models, default_model: models[0] || '', default_effort: '', effort: true, efforts: EFFORTS, capabilities: null };
      S.harnesses = { default: def };
      S.harnessList = [def];
    }
  }
}

export function harnessItems() {
  return S.harnessList?.length ? S.harnessList : Object.values(S.harnesses || {});
}

export function harnessLabel(raw) {
  if (!raw) return '';
  const id = String(raw).replace(/^acp:/, '');
  const entry = (S.harnesses || {})[id];
  return entry?.label || id.charAt(0).toUpperCase() + id.slice(1);
}

function lookupHarness(map, raw) {
  if (!raw) return null;
  const id = raw.replace(/^acp:/, '');
  return map[id] || map[raw] || null;
}

function harnessEntry(r, kind) {
  const map = S.harnesses || {};
  const keys = Object.keys(map);
  if (!keys.length) return null;
  const explicit = (r?.harness || '').trim();
  const byExplicit = lookupHarness(map, explicit);
  if (byExplicit) return byExplicit;
  if (r?.model) {
    for (const v of Object.values(map)) {
      if (v.models?.includes(r.model)) return v;
    }
  }
  const fallback = ((kind === 'thread' ? S.threadHarness : '') || S.defaultHarness || S.session?.harness || '').trim();
  return lookupHarness(map, fallback) || map.default || map[keys[0]] || null;
}

export function harnessModels(r, kind) {
  if (Array.isArray(r?.models) && r.models.length) return r.models;
  const entry = harnessEntry(r, kind);
  if (entry && Array.isArray(entry.models)) {
    if (!entry.models.length) return [];
    const base = [...entry.models];
    if (r?.model && !base.includes(r.model)) base.unshift(r.model);
    return base;
  }
  const base = [...DEFAULT_MODELS];
  if (r?.model && !base.includes(r.model)) base.unshift(r.model);
  return base;
}

export function harnessEfforts(r, kind) {
  if (r?.effort_supported === false || r?.supports_effort === false) return [];
  if (Array.isArray(r?.efforts)) return r.efforts;
  const entry = harnessEntry(r, kind);
  if (entry) return entry.effort ? (entry.efforts.length ? entry.efforts : EFFORTS) : [];
  return EFFORTS;
}

// "at 10:28 PM" today, "on 18 Oct at 10:28 PM" another day.
export function at(t) {
  const d = new Date(t * 1000);
  if (d.toDateString() === new Date().toDateString()) return `at ${clock(t)}`;
  return `on ${DAY_SHORT_FMT.format(d)} at ${clock(t)}`;
}

export function when(t) {
  const d = new Date(t * 1000);
  return d.toDateString() === new Date().toDateString() ? clock(t) : DAY_SHORT_FMT.format(d);
}

// A session that ended (expired, logged out elsewhere, revoked on the server) sends the page back to login.
export const toLogin = () => location.reload();

// ---------- conversations kept in this browser ----------
// The chat and the agent pages last seen, so the next visit draws them at once and fetches only what is new.
// The login page clears them (logging out, or a session that ended, leads there).
const KEEP = 'seimei.keep.';
const PAGES = 20;
const saves = {};
const pendingSaves = {};
export const keep = {
  read(key) {
    try { return JSON.parse(localStorage.getItem(KEEP + key)); } catch { return null; }
  },
  // Written a moment after the last change; a full storage drops the oldest pages first.
  later(key, data, delay = 2500) {
    clearTimeout(saves[key]);
    pendingSaves[key] = data;
    saves[key] = setTimeout(() => {
      delete saves[key];
      const fn = pendingSaves[key];
      delete pendingSaves[key];
      if (fn) keep.write(key, typeof fn === 'function' ? fn() : fn);
    }, delay);
  },
  flush() {
    for (const key of Object.keys(pendingSaves)) {
      clearTimeout(saves[key]);
      delete saves[key];
      const fn = pendingSaves[key];
      delete pendingSaves[key];
      if (fn) keep.write(key, typeof fn === 'function' ? fn() : fn);
    }
  },
  write(key, data) {
    const index = keep.read('index') || {};
    index[key] = Date.now();
    const pages = Object.keys(index).filter((k) => k !== 'chat').sort((a, b) => index[b] - index[a]);
    for (const k of pages.slice(PAGES)) keep.drop(k, index);
    for (;;) {
      try {
        localStorage.setItem(KEEP + key, JSON.stringify(data));
        localStorage.setItem(KEEP + 'index', JSON.stringify(index));
        return;
      } catch {
        const old = Object.keys(index).filter((k) => k !== key && k !== 'chat').sort((a, b) => index[a] - index[b])[0];
        if (!old) return;
        keep.drop(old, index);
      }
    }
  },
  drop(key, index = null) {
    try { localStorage.removeItem(KEEP + key); } catch {}
    if (index) delete index[key];
  },
};

export async function post(path, body) {
  const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (r.status === 401) toLogin();
  if (!r.ok) throw new Error(`${r.status}`);
  return r.json();
}

// A short message at the bottom; action ({ label, run }) adds a button such as Undo.
// Sits above whatever holds the bottom edge (a page's composer, the chat composer, or the bottom dock).
let snackTimer = 0;
function snackPlace() {
  const s = $('snack');
  const page = document.querySelector('#spage:not([hidden]) .scomposer');
  const bottom = document.querySelector('body > .bottom');
  const bottomStyle = bottom ? getComputedStyle(bottom) : null;
  const bottomShown = bottomStyle && bottomStyle.display !== 'none';
  const base = page || (bottomShown ? (bottomStyle.display === 'contents' ? $('composer') : bottom) : null);
  const top = base && (base.offsetParent !== null || base === bottom) ? base.getBoundingClientRect().top : innerHeight;
  // 44 over the composer, 32 over the navigation bar, 16 on pages without a bottom dock
  const gap = page || (bottomShown && $('composer').offsetParent) ? 44 : bottomShown ? 32 : 16;
  s.style.bottom = `${Math.max(16, innerHeight - top + gap)}px`;
}
// The keyboard, the navigation bar stepping aside or a page opening move that edge while the bar shows
addEventListener('resize', () => { if (!$('snack').hidden) snackPlace(); });
new ResizeObserver(() => { if (!$('snack').hidden) snackPlace(); }).observe(document.querySelector('body > .bottom'));

function unsnack() {
  $('snack').hidden = true;
  document.body.classList.remove('snacked');
}

export function snack(text, action = null) {
  const s = $('snack');
  s.replaceChildren(el('span', null, text));
  if (action) {
    const b = el('button', 'sl', action.label);
    b.type = 'button';
    b.addEventListener('click', () => { unsnack(); action.run(); });
    s.append(b);
  }
  s.hidden = false;
  // The thread makes room, so the bar never hides the end of it (a card's buttons)
  const log = $('log');
  const end = log.scrollHeight - log.scrollTop - log.clientHeight < 80;
  document.body.classList.add('snacked');
  if (end) log.scrollTop = log.scrollHeight;
  snackPlace();
  clearTimeout(snackTimer);
  // One with an action stays until it's used or the next one replaces it (M3: actionable snackbars don't auto-dismiss)
  if (!action) snackTimer = setTimeout(unsnack, 4000);
}

// gone runs on a 404: the server no longer has the thing (not the same as offline).
export async function getJSON(path, gone) {
  const r = await fetch(path).catch(() => null);
  if (r?.status === 401) toLogin();
  if (r?.status === 404) gone?.();
  return r?.ok ? r.json() : null;
}

// ---------- full-screen pictures: the chat-sized one at once, the original once loaded ----------

const viewer = $('viewer');
const vimg = $('viewer-img');
const vsave = $('viewer-save');
let zoom = { s: 1, x: 0, y: 0 };
let token = 0;

function place() {
  vimg.style.transform = `translate(${zoom.x}px, ${zoom.y}px) scale(${zoom.s})`;
  viewer.classList.toggle('zoomed', zoom.s > 1);
}

// Zoom by f around the point (px, py) of the viewport, keeping that point still.
function zoomAt(f, px, py) {
  const s = Math.min(8, Math.max(1, zoom.s * f));
  const r = viewer.getBoundingClientRect();
  const cx = px - r.left - r.width / 2;
  const cy = py - r.top - r.height / 2;
  const k = s / zoom.s;
  zoom = s === 1 ? { s: 1, x: 0, y: 0 } : { s, x: cx - (cx - zoom.x) * k, y: cy - (cy - zoom.y) * k };
  place();
}

/** src: shown at once; full: the original, swapped in once loaded; save: its download link. */
export function view(src, { full = null, save = null } = {}) {
  const mine = ++token;
  zoom = { s: 1, x: 0, y: 0 };
  place();
  vimg.src = src;
  vsave.hidden = !save;
  if (save) vsave.href = save;
  // Its own step of history, so the phone's back button closes it instead of leaving the page.
  if (viewer.hidden) history.pushState({ viewer: true }, '');
  viewer.hidden = false;
  if (full && full !== src) {
    const big = new Image();
    big.onload = () => { if (mine === token && !viewer.hidden) vimg.src = full; };
    big.src = full;
  }
}

export const viewing = () => !viewer.hidden;

export function closeView(fromHistory = false) {
  if (viewer.hidden) return;
  viewer.hidden = true;
  vimg.removeAttribute('src');
  token++;
  if (!fromHistory && history.state?.viewer) history.back();
}
const close = () => closeView();

const pts = new Map();
let pinch = null;
let moved = false;
vimg.addEventListener('pointerdown', (e) => {
  vimg.setPointerCapture(e.pointerId);
  pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
  moved = false;
  if (pts.size === 2) {
    const [a, b] = [...pts.values()];
    pinch = { d: Math.hypot(a.x - b.x, a.y - b.y), s: zoom.s };
  }
});
vimg.addEventListener('pointermove', (e) => {
  const was = pts.get(e.pointerId);
  if (!was) return;
  const now = { x: e.clientX, y: e.clientY };
  pts.set(e.pointerId, now);
  if (Math.hypot(now.x - was.x, now.y - was.y) > 2) moved = true;
  if (pts.size === 2 && pinch) {
    const [a, b] = [...pts.values()];
    zoomAt(pinch.s * Math.hypot(a.x - b.x, a.y - b.y) / pinch.d / zoom.s, (a.x + b.x) / 2, (a.y + b.y) / 2);
  } else if (pts.size === 1 && zoom.s > 1) {
    zoom.x += now.x - was.x;
    zoom.y += now.y - was.y;
    place();
  }
});
const lift = (e) => {
  pts.delete(e.pointerId);
  if (pts.size < 2) pinch = null;
};
vimg.addEventListener('pointerup', lift);
vimg.addEventListener('pointercancel', lift);
vimg.addEventListener('dblclick', (e) => zoomAt(zoom.s > 1 ? 1 / zoom.s : 2.5, e.clientX, e.clientY));
viewer.addEventListener('wheel', (e) => {
  e.preventDefault();
  zoomAt(Math.exp(-e.deltaY / 300), e.clientX, e.clientY);
}, { passive: false });
// A tap on the backdrop closes, and so does one on the unzoomed picture; a drag never does.
viewer.addEventListener('click', (e) => {
  if (e.target.closest('.viewer-bar')) return;
  if (e.target === vimg && (zoom.s > 1 || moved)) return;
  close();
});
$('viewer-close').addEventListener('click', close);

export const ICON = {
  check: 'M5 12.5l4.5 4.5L19 7.5',
  chev: 'M9 6l6 6-6 6',
  down: 'M6 9l6 6 6-6',
  send: 'M12 19V5M5.5 11.5 12 5l6.5 6.5',
  laptop: 'M5 6.5A1.5 1.5 0 0 1 6.5 5h11A1.5 1.5 0 0 1 19 6.5V15H5zM3 18h18',
  list: 'M8 7h11M8 12h11M8 17h7M4.5 7h.01M4.5 12h.01M4.5 17h.01',
  save: 'M12 4v11M7 10.5l5 5 5-5M5 19.5h14',
  close: 'M6 6l12 12M18 6L6 18',
  spark: 'M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z',
  arch: 'M3 4h18v4H3zM5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4',
  back: 'M15 5l-7 7 7 7',
  search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-3.5-3.5',
};

// Searchable archive sub-view shared by Agents, Tasks, and Side threads.
export function createArchiveView({ stateKey, backLabel, searchLabel = 'Search the archive', container, scrollEl, items, match, renderBody, onOpen, onChange }) {
  let open = false;
  let query = '';
  let ui = null;
  const boxOf = () => (typeof container === 'function' ? container() : container);
  const scrollerOf = () => (typeof scrollEl === 'function' ? scrollEl() : scrollEl || boxOf());

  function ensureUI() {
    if (ui) return ui;
    const head = el('div', 'ahead');
    const back = el('button', 'back sl');
    back.type = 'button';
    back.setAttribute('aria-label', backLabel);
    back.append(svg(ICON.back, 22));
    back.addEventListener('click', () => history.back());
    const count = el('span', 'count');
    head.append(back, el('h2', null, 'Archived'), count);
    const search = el('label', 'asearch');
    const input = el('input');
    input.type = 'search';
    input.placeholder = 'Search';
    input.setAttribute('aria-label', searchLabel);
    input.addEventListener('input', () => {
      query = input.value;
      render();
    });
    search.append(svg(ICON.search, 20), input);
    ui = { head, count, search, input };
    return ui;
  }

  function render(box = boxOf()) {
    const u = ensureUI();
    const list = items();
    const q = query.trim().toLowerCase();
    const hits = q ? list.filter((x) => match(x, q)) : list;
    u.count.textContent = q ? `${hits.length} of ${list.length}` : `${list.length}`;
    if (u.input.value !== query) u.input.value = query;
    if (box.firstElementChild !== u.head) box.replaceChildren(u.head, u.search);
    while (u.search.nextSibling) u.search.nextSibling.remove();
    box.append(...renderBody(hits, q));
  }

  function reset() {
    open = false;
    query = '';
    if (ui) ui.input.value = '';
  }

  function openView() {
    open = true;
    history.pushState({ [stateKey]: true }, '');
    onChange();
    const sc = scrollerOf();
    if (sc) sc.scrollTop = 0;
    onOpen?.();
  }

  function row(sub) {
    const b = el('button', 'archrow sl');
    b.type = 'button';
    const t = el('span', 'txt');
    t.append(el('b', null, 'Archived'), el('span', null, sub));
    const tl = el('span', 'tile done');
    tl.append(svg(ICON.arch, 20));
    b.append(tl, t, svg(ICON.chev, 20));
    b.addEventListener('click', openView);
    return b;
  }

  return {
    isOpen: () => open,
    open: openView,
    close: () => { reset(); onChange(); },
    sync: () => { if (open && !history.state?.[stateKey]) reset(); },
    render,
    row,
  };
}

vsave.append(svg(ICON.save, 20));
$('viewer-close').append(svg(ICON.close, 20));
