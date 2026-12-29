// Shared state, API, SSE/WS helpers, viewer, formatting, and harness metadata.
import { $, h, svg, ICON } from './dom.js';
export { $ };

export const finePointer = matchMedia('(pointer: fine)').matches;
const lessMotion = matchMedia('(prefers-reduced-motion: reduce)');
export const reduced = () => lessMotion.matches;
const EASE_IN = 'linear(0, .103, .3, .506, .684, .817, .907, .962, .994, 1.009, 1.014, 1.014, 1.012, 1.008, 1.006, 1.003, 1)';
const EASE_OUT = 'linear(0, .269, .585, .788, .897, .951, .978, .99, .995, .998, 1)';
export function enter(node, from, ms = 370) {
  node._leave?.cancel();
  if (reduced()) return node.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 150 });
  return node.animate([{ transform: from }, { transform: 'none' }], { duration: ms, easing: EASE_IN });
}
export function leave(node, to, ms = 180) {
  node._leave = reduced() ? node.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 100, fill: 'forwards' })
    : node.animate([{ transform: 'none' }, { transform: to }], { duration: ms, easing: EASE_OUT, fill: 'forwards' });
  return node._leave;
}
export function say(text) {
  const r = $('say');
  if (!r || !text) return;
  r.textContent = '';
  requestAnimationFrame(() => { r.textContent = text; });
}

export const S = {
  brand: document.querySelector('meta[name="application-name"]')?.content?.trim() || 'seimei',
  online: false, awaySince: null,
  session: { connected: false, busy: false },
  status: { s: 'connecting', text: 'connecting' },
  tab: 'chat', unread: 0,
  threads: [], workers: [], workersTotal: 0, sessions: [], usage: null,
  voice: false, onCall: false,
  harnesses: {}, harnessList: [], defaultHarness: '', threadHarness: '',
  tasksCount: 0, tasksNeeds: 0, filesCount: 0,
};
export const hooks = { chrome: () => {} };
export const brand = () => S.brand || 'seimei';
export const whoName = (who) => (!who || who === 'seimei' ? brand() : who);
export const cap = (t) => t.charAt(0).toUpperCase() + t.slice(1);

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
export function duration(sec) {
  const s = Math.max(0, Math.round(sec || 0));
  if (s < 60) return `${s}s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m`;
  if (m < 2880) {
    const h = Math.floor(m / 60), rem = m % 60;
    return rem ? `${h}h ${rem}m` : `${h}h`;
  }
  return `${Math.round(m / 1440)}d`;
}
export const fmtPct = (u) => `${Number(Math.max(0, Number(u || 0) * 100).toFixed(2))}%`;
export const fmtUsd = (n) => {
  const v = Number(n || 0);
  return `$${v >= 100 ? Math.round(v).toLocaleString('en-US') : v.toFixed(2)}`;
};
export function formatBytes(n) {
  const bytes = Number(n) || 0;
  if (bytes >= 1 << 20) return `${(bytes / (1 << 20)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${bytes} B`;
}
export function at(t) {
  const d = new Date(t * 1000);
  if (d.toDateString() === new Date().toDateString()) return `at ${clock(t)}`;
  return `on ${DAY_SHORT_FMT.format(d)} at ${clock(t)}`;
}
export function when(t) {
  const d = new Date(t * 1000);
  return d.toDateString() === new Date().toDateString() ? clock(t) : DAY_SHORT_FMT.format(d);
}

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
  if (inp.scrollHeight > state.h) next = Math.min(inp.scrollHeight, maxH);
  else if (len <= (state.len || 0) && state.h > state.base) {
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
  node.style.animationDelay = `-${phaseOf(name)}ms, 0ms`;
}

export const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'];
const EFFORT_LABELS = { low: 'Low', medium: 'Medium', high: 'High', xhigh: 'Extra high', max: 'Max', default: 'Default' };
export const humanEffort = (v) => EFFORT_LABELS[v] || (v ? v.charAt(0).toUpperCase() + v.slice(1) : 'Default');
export const humanModel = (v) => (v ? v.charAt(0).toUpperCase() + v.slice(1) : 'Default');

function parseHarnesses(raw) {
  const out = {}, list = [];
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
      : typeof v.supports_effort === 'boolean' ? v.supports_effort : true;
    const efforts = hasEfforts ? v.efforts.filter((e) => typeof e === 'string' && e) : (effort ? EFFORTS : []);
    const item = {
      id, label: v.label || id.charAt(0).toUpperCase() + id.slice(1), models,
      default_model: v.default_model || '', default_effort: v.default_effort || '',
      effort, efforts, capabilities: v.capabilities || null,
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
  if (r?.model) for (const v of Object.values(map)) if (v.models?.includes(r.model)) return v;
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
  const base = ['opus', 'sonnet', 'haiku'];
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

export const toLogin = () => location.reload();

const KEEP = 'seimei.keep.';
const PAGES = 20;
const saves = {};
const pendingSaves = {};
export const keep = {
  read(key) {
    try { return JSON.parse(localStorage.getItem(KEEP + key)); } catch { return null; }
  },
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

export async function getJSON(path, gone) {
  const r = await fetch(path).catch(() => null);
  if (r?.status === 401) toLogin();
  if (r?.status === 404) gone?.();
  return r?.ok ? r.json() : null;
}
export async function post(path, body) {
  const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (r.status === 401) toLogin();
  if (!r.ok) throw new Error(`${r.status}`);
  return r.json();
}
export async function postJSON(path, body) {
  const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }).catch(() => null);
  if (r?.status === 401) toLogin();
  const j = await r?.json().catch(() => null);
  return r?.ok ? { ...(j && typeof j === 'object' ? j : {}), ok: true }
    : { ok: false, error: j?.error || (r ? `Request failed (HTTP ${r.status}).` : "Can't reach server.") };
}
export async function putJSON(path, body) {
  const r = await fetch(path, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (r.status === 401) { toLogin(); return null; }
  const data = await r.json().catch(() => null);
  if (!r.ok) throw new Error(data?.error || `Save failed (${r.status})`);
  return data;
}
export async function upload(file) {
  const r = await fetch(`api/upload?name=${encodeURIComponent(file.name || 'file')}`, {
    method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: file,
  });
  if (r.status === 401) toLogin();
  const body = await r.json().catch(() => null);
  if (!r.ok || !body?.id) throw new Error(body?.error || 'upload failed');
  return body;
}

export function wsUrl(path, params = {}) {
  const url = new URL(path, location.href);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  for (const [k, v] of Object.entries(params)) if (v != null) url.searchParams.set(k, String(v));
  return url;
}
export function openSocket(path, { params, binary = true, onOpen, onMessage, onClose, onError } = {}) {
  const ws = new WebSocket(wsUrl(path, params));
  if (binary) ws.binaryType = 'arraybuffer';
  if (onOpen) ws.onopen = onOpen;
  if (onMessage) ws.onmessage = onMessage;
  if (onClose) ws.onclose = onClose;
  if (onError) ws.onerror = onError;
  return ws;
}

// SSE stream with reconnect, watchdog, suspend/resume, and visibility handling.
export function createStream({ getAfter, onEvent, onOpen, onLost, onAway, onAuthFail, onHidden, onVisible, onPageHide }) {
  let source = null, retryTimer = 0, retryDelay = 2000, watchdogTimer = 0, hideTimer = 0, awayTimer = 0;
  let connGen = 0, ready = false, lastSeen = 0, quietUntil = 0;
  const SILENT = 75000, RESUME_STALE = 20000, GRACE = 8000, HIDE_SSE_MS = 15000, MAX_RETRY_MS = 60000;
  const jitter = (ms) => Math.round(ms * (0.8 + Math.random() * 0.4));
  function clearWatchdog() { clearTimeout(watchdogTimer); watchdogTimer = 0; }
  function resetWatchdog() {
    clearWatchdog();
    if (document.hidden || !source) return;
    watchdogTimer = setTimeout(() => {
      watchdogTimer = 0;
      if (document.hidden || !source) return;
      if (Date.now() - lastSeen >= SILENT) { lost(); connect(); }
      else resetWatchdog();
    }, SILENT);
  }
  function suspend() {
    hideTimer = 0;
    if (!document.hidden || S.onCall || !source) return;
    connGen++;
    clearWatchdog();
    clearTimeout(retryTimer);
    retryTimer = 0;
    source.close();
    source = null;
    S.online = false;
  }
  function lost() {
    clearWatchdog();
    if (S.online && !document.hidden && Date.now() > quietUntil) S.awaySince = Date.now();
    S.online = false;
    onLost?.();
    clearTimeout(awayTimer);
    awayTimer = setTimeout(() => onAway?.(), 4500);
  }
  function scheduleReconnect(gen) {
    if (gen !== connGen || document.hidden || navigator.onLine === false) return;
    clearTimeout(retryTimer);
    const wait = jitter(retryDelay);
    retryDelay = Math.min(retryDelay * 2, MAX_RETRY_MS);
    retryTimer = setTimeout(connect, wait);
  }
  function connect() {
    if (!ready) return;
    if (document.hidden && !S.onCall) return;
    if (navigator.onLine === false) { lost(); return; }
    clearTimeout(retryTimer);
    retryTimer = 0;
    clearTimeout(hideTimer);
    hideTimer = 0;
    const gen = ++connGen;
    source?.close();
    lastSeen = Date.now();
    const es = new EventSource(`api/stream?after=${getAfter()}&ping=45&cap=250`);
    source = es;
    resetWatchdog();
    es.onopen = () => {
      if (gen !== connGen) return;
      retryDelay = 2000;
      S.online = true;
      S.awaySince = null;
      lastSeen = Date.now();
      resetWatchdog();
      onOpen?.();
    };
    es.onmessage = (e) => {
      if (gen !== connGen) return;
      lastSeen = Date.now();
      resetWatchdog();
      try { onEvent(JSON.parse(e.data)); } catch {}
    };
    es.onerror = () => {
      if (gen !== connGen) return;
      lost();
      if (document.hidden && !S.onCall) { source?.close(); source = null; return; }
      if (es.readyState === EventSource.CLOSED) {
        const again = () => scheduleReconnect(gen);
        fetch('api/auth/me').then((r) => {
          if (gen !== connGen) return;
          if (r.status === 401) onAuthFail?.();
          else again();
        }).catch(again);
      }
    };
  }
  function resume() {
    if (S.online && source && Date.now() - lastSeen < RESUME_STALE) { resetWatchdog(); return; }
    retryDelay = 2000;
    const since = Date.now();
    quietUntil = since + GRACE;
    S.awaySince = null;
    S.online = false;
    onLost?.();
    connect();
    setTimeout(() => {
      if (!S.online && !S.awaySince && !document.hidden) { S.awaySince = since; onAway?.(); }
    }, GRACE);
  }
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      onHidden?.();
      clearWatchdog();
      clearTimeout(retryTimer);
      retryTimer = 0;
      if (!S.onCall && source && !hideTimer) hideTimer = setTimeout(suspend, HIDE_SSE_MS);
      return;
    }
    clearTimeout(hideTimer);
    hideTimer = 0;
    resume();
    onVisible?.();
  });
  window.addEventListener('online', () => {
    if (!document.hidden && ready && !S.online) { retryDelay = 2000; connect(); }
  });
  window.addEventListener('pageshow', (e) => { if (e.persisted) resume(); });
  window.addEventListener('pagehide', () => onPageHide?.());
  return {
    connect, suspend, resume, lost,
    setReady: () => { ready = true; },
    retryNow: () => { retryDelay = 2000; connect(); },
  };
}

// Full-screen picture viewer with zoom and pinch.
const viewer = $('viewer');
const vimg = $('viewer-img');
const vsave = $('viewer-save');
let zoom = { s: 1, x: 0, y: 0 };
let vtoken = 0;
function place() {
  vimg.style.transform = `translate(${zoom.x}px, ${zoom.y}px) scale(${zoom.s})`;
  viewer.classList.toggle('zoomed', zoom.s > 1);
}
function zoomAt(f, px, py) {
  const s = Math.min(8, Math.max(1, zoom.s * f));
  const r = viewer.getBoundingClientRect();
  const cx = px - r.left - r.width / 2;
  const cy = py - r.top - r.height / 2;
  const k = s / zoom.s;
  zoom = s === 1 ? { s: 1, x: 0, y: 0 } : { s, x: cx - (cx - zoom.x) * k, y: cy - (cy - zoom.y) * k };
  place();
}
export function view(src, { full = null, save = null } = {}) {
  const mine = ++vtoken;
  zoom = { s: 1, x: 0, y: 0 };
  place();
  vimg.src = src;
  vsave.hidden = !save;
  if (save) vsave.href = save;
  if (viewer.hidden) history.pushState({ viewer: true }, '');
  viewer.hidden = false;
  if (full && full !== src) {
    const big = new Image();
    big.onload = () => { if (mine === vtoken && !viewer.hidden) vimg.src = full; };
    big.src = full;
  }
}
export const viewing = () => !viewer.hidden;
export function closeView(fromHistory = false) {
  if (viewer.hidden) return;
  viewer.hidden = true;
  vimg.removeAttribute('src');
  vtoken++;
  if (!fromHistory && history.state?.viewer) history.back();
}
const pts = new Map();
let pinch = null, moved = false;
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
const lift = (e) => { pts.delete(e.pointerId); if (pts.size < 2) pinch = null; };
vimg.addEventListener('pointerup', lift);
vimg.addEventListener('pointercancel', lift);
vimg.addEventListener('dblclick', (e) => zoomAt(zoom.s > 1 ? 1 / zoom.s : 2.5, e.clientX, e.clientY));
viewer.addEventListener('wheel', (e) => { e.preventDefault(); zoomAt(Math.exp(-e.deltaY / 300), e.clientX, e.clientY); }, { passive: false });
viewer.addEventListener('click', (e) => {
  if (e.target.closest('.viewer-bar')) return;
  if (e.target === vimg && (zoom.s > 1 || moved)) return;
  closeView();
});
$('viewer-close').addEventListener('click', () => closeView());
vsave.append(svg(ICON.save, 20));
$('viewer-close').append(svg(ICON.close, 20));

// Shared relative-time cadence for Agents and Threads.
export const pageFocused = () => !document.hidden && document.hasFocus();
export function refreshRelativeTimes(root) {
  for (const t of root.querySelectorAll('time[data-since]')) {
    const since = Number(t.dataset.since);
    if (!since) continue;
    const text = t.dataset.fmt === 'when' ? when(since) : short(since);
    if (t.textContent !== text) t.textContent = text;
  }
}
export function nextRelativeDelay(root) {
  const nowS = Date.now() / 1000;
  let minAge = Infinity;
  for (const t of root.querySelectorAll('time[data-since]')) {
    const since = Number(t.dataset.since);
    if (!since) continue;
    const age = Math.max(0, nowS - since);
    if (age < minAge) minAge = age;
  }
  if (!Number.isFinite(minAge) || minAge >= 86400) return 0;
  return minAge < 3600 ? 30000 : 60000;
}
let relTimer = 0, relState = null;
export function syncRelativeTimer(root, active) {
  relState = { root, active };
  clearTimeout(relTimer);
  relTimer = 0;
  if (!active()) return;
  const delay = nextRelativeDelay(root);
  if (!delay) return;
  relTimer = setTimeout(() => {
    relTimer = 0;
    if (!active()) return;
    refreshRelativeTimes(root);
    syncRelativeTimer(root, active);
  }, delay);
}
export function resyncRelativeTimer() {
  if (relState) syncRelativeTimer(relState.root, relState.active);
}
window.addEventListener('blur', resyncRelativeTimer);
window.addEventListener('focus', () => {
  resyncRelativeTimer();
  if (relState?.active()) refreshRelativeTimes(relState.root);
});
document.addEventListener('visibilitychange', () => {
  resyncRelativeTimer();
  if (!document.hidden && relState?.active()) refreshRelativeTimes(relState.root);
});
