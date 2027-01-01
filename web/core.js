// Core: DOM hyperscript, SVG icons, state, HTTP/SSE, storage, formatters, passkeys, and theme engine.
export const $ = (id) => document.getElementById(id);
export const enc = encodeURIComponent;
export const reduced = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
export const finePointer = () => matchMedia('(pointer: fine)').matches;

const NS = 'http://www.w3.org/2000/svg';
const isObj = (x) => x && typeof x === 'object' && !(x instanceof Node) && !Array.isArray(x);
const flat = (xs) => xs.flat(Infinity).filter((k) => k != null && k !== false && k !== true);
export const setKids = (el, ...kids) => el.replaceChildren(...flat(kids));

export function h(spec, first, ...rest) {
  const [tag, ...cls] = spec.split('.');
  const props = isObj(first) ? first : null;
  const el = document.createElement(tag);
  if (tag === 'button' && !(props && 'type' in props)) el.type = 'button';
  if (cls.length) el.className = cls.join(' ');
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = `${el.className} ${v}`.trim();
    else if (k === 'style') {
      if (typeof v === 'string') el.style.cssText = v;
      else Object.entries(v).forEach(([a, b]) => (a[0] === '-' ? el.style.setProperty(a, b) : (el.style[a] = b)));
    } else if (k === 'dataset') Object.assign(el.dataset, v);
    else if (k === 'html') el.innerHTML = v;
    else if (k === 'text') el.textContent = v;
    else if (k.startsWith('on') && typeof v === 'function') el.addEventListener(k.slice(2).toLowerCase(), v);
    else if (k in el && !/^(role|list|form|aria-|data-)/.test(k)) el[k] = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const k of flat(props ? rest : [first, ...rest])) el.append(k instanceof Node ? k : String(k));
  return el;
}

export const button = (cls, props, ...kids) => h('button', { class: cls, ...props }, ...kids);
export const btn = (cls, label, onClick, props) => button(`btn ${cls} sl`.trim(), { onClick, ...props }, label);
export const ibtn = (cls, ic, label, onClick, props, sz = 20) => button(
  `icon-btn ${cls} sl`.trim(), { 'aria-label': label, onClick, ...props }, svg(ic, sz),
);
export const groupHead = (title, meta = null) => h('div.pgh',
  h('h2.shd', title), meta != null && meta !== '' && h('span.pmeta', String(meta)));
export const onActivate = (fn) => (e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), fn(e));
export function svgEl(tag, attrs = {}, ...kids) {
  const el = document.createElementNS(NS, tag);
  Object.entries(attrs).forEach(([k, v]) => el.setAttribute(k, v));
  flat(kids).forEach((k) => el.append(k));
  return el;
}
export const svg = (path, size = 16, cls = '') => svgEl('svg', {
  width: size, height: size, viewBox: '0 0 24 24', fill: 'none', stroke: 'currentColor',
  'stroke-width': 2, 'stroke-linecap': 'round', 'stroke-linejoin': 'round', 'aria-hidden': 'true',
  ...(cls ? { class: cls } : {}),
}, svgEl('path', { d: path }));

export const ICON = {
  check: 'M5 12.5l4.5 4.5L19 7.5', chev: 'M9 6l6 6-6 6', down: 'M6 9l6 6 6-6', back: 'M15 5l-7 7 7 7',
  send: 'M12 19V5M5.5 11.5 12 5l6.5 6.5', close: 'M6 6l12 12M18 6L6 18', menu: 'M4 7h16M4 12h16M4 17h16',
  search: 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-3.5-3.5',
  save: 'M12 4v11M7 10.5l5 5 5-5M5 19.5h14',
  arch: 'M3 4h18v4H3zM5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8M10 12h4',
  tasks: 'M9 6h11M9 12h11M9 18h11M4 6.5l1.3 1.3L7.5 5.5M4 12.5l1.3 1.3L7.5 11.5M4 18.5l1.3 1.3L7.5 17.5',
  files: 'M5 4h14a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM4 16l4.5-4.5 4 4 2.5-2.5L20 18',
  tune: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 15a2 2 0 1 1 0 4 2 2 0 0 1 0-4z',
  pulse: 'M3 12h4l3-9 4 18 3-9h4', plus: 'M12 5v14M5 12h14', alert: 'M12 7v6M12 17v.01',
  thread: 'M5 6h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9l-4 3V8a2 2 0 0 1 2-2z',
  time: 'M12 4a8 8 0 1 1 0 16 8 8 0 0 1 0-16zM12 8v4l2.5 2',
  term: 'M4 5h16v14H4zM7.5 10l3 2.5-3 2.5M12.5 15h4', laptop: 'M5 6h14v9H5zM3 18h18',
  reboot: 'M12 3v8M7 6.5a7 7 0 1 0 10 0', notify: 'M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15L6 16zM10 20.5a2 2 0 0 0 4 0',
  ask: 'M4 5h16v11H9l-5 4zM10 9.5a2 2 0 1 1 2.5 1.8c-.4.2-.5.5-.5.9M12 14v.1',
  lock: 'M7 11V8a5 5 0 0 1 10 0v3M6 11h12v9H6z', plan: 'M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01',
  edit: 'M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4',
  key: 'M14.5 3.5a6 6 0 1 1-5.6 8.1L3 17.5V21h3.5v-2h2v-2h2l1.9-1.9A6 6 0 0 1 14.5 3.5z',
  reply: 'M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11', copy: 'M10 8h9v11h-9zM16 8V5H5v11h3',
  open: 'M5 12h14M13 6l6 6-6 6', channel: 'M4 9h16M4 15h16M10 3 8 21M16 3l-2 18',
  think: 'M9 18h6M10 21h4M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2.1h5c0-.9.4-1.6 1-2.1A6 6 0 0 0 12 3z',
  tool: 'M14.7 6.3a4 4 0 0 0-5.4 5.4L3 18l3 3 6.3-6.3a4 4 0 0 0 5.4-5.4l-2.6 2.6-2.4-2.4z',
  bash: 'M4 17l5-5-5-5M11 19h9', doc: 'M6 3h9l4 4v14H6zM14 3v5h5M9 13h6M9 17h6',
  web: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM3 12h18M12 3c3 3.5 3 14.5 0 18',
  artifact: 'M9 8l-4 4 4 4M15 8l4 4-4 4', trash: 'M5 7h14M10 11v6M14 11v6M6 7l1 12h10l1-12M9 7V4h6v3',
  agents: 'M16 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM8 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM8 13c-2.33 0-7 1.17-7 3.5V19h14v-2.5C15 14.17 10.33 13 8 13zM16 13c-.29 0-.62.02-.97.05 1.16.84 1.97 1.97 1.97 3.45V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z', end: 'M7.5 7.5h9v9h-9z',
  interrupted: 'M4 12a8 8 0 1 0 2.4-5.7M4 4.5v4h4', review: 'M6 4h12v17H6zM9 13l2.5 2.5 4.5-4.5',
  openDot: 'M12 8a4 4 0 1 1 0 8 4 4 0 0 1 0-8z', info: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 11v5M12 7.5v.01',
  mic: 'M9 3.5h6v8a3 3 0 0 1-6 0v-8zM5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v2.5',
  mute: 'M9 9v2.5a3 3 0 0 0 4.6 2.5M5.5 11.5a6.5 6.5 0 0 0 10.4 5.2M4 4l16 16',
  attach: 'M20 11.5l-7.8 7.8a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7l-8.5 8.5', phone: 'M8 3h8v18H8zM11 17.5h2',
  theme: 'M12 21a9 9 0 1 1 0-18c5 0 9 3.6 9 8 0 2.8-2.2 4-4.5 4H15a2 2 0 0 0-1.5 3.3A1.6 1.6 0 0 1 12 21z',
  server: 'M4 5h16v5H4zM4 14h16v5H4z', audit: 'M12 3 4.5 6v5.5c0 4.4 3.1 8.2 7.5 9.5 4.4-1.3 7.5-5.1 7.5-9.5V6zM9 12h6',
  logout: 'M15 4h4v16h-4M10 17l-5-5 5-5M5 12h11',
  passkey: 'M7 20c.6-1.6 1-3.6 1-6.5a4 4 0 0 1 8 0c0 1.2-.1 2.4-.3 3.5M4.5 16.5a7 7 0 0 1 12-4.9',
  talk: 'M4 10v4M8 6v12M12 9v6M16 4v16M20 10v4',
  newthread: 'M12 4H6v16h13v-7M17.6 3.9a1.9 1.9 0 0 1 2.7 2.7L12.5 14.4 9 15l.6-3.5z',
  hangup: 'M4 14c2.5-2.5 5.2-3.5 8-3.5s5.5 1 8 3.5v3l-4-.8v-2a10 10 0 0 0-8 0v2l-4 .8z',
  select: 'M9 6h.01M9 12h.01M9 18h.01M15 6h.01M15 12h.01M15 18h.01',
  eye: 'M2 12s3.5-6 10-6 10 6 10 6-3.5 6-10 6-10-6-10-6zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z',
};

export const ls = {
  get(k, def = null) {
    try { return JSON.parse(localStorage.getItem(k) || 'null') ?? def; } catch { return def; }
  },
  set(k, v) {
    try { localStorage.setItem(k, JSON.stringify(v)); } catch {}
  },
};
let keepT = 0;
export const keep = {
  get: (k) => ls.get(`seimei.keep.${k}`),
  set: (k, v) => (clearTimeout(keepT), (keepT = setTimeout(() => ls.set(`seimei.keep.${k}`, v), 500))),
};

export const S = {
  tab: 'chat', lane: 'c', session: {}, workers: [], workersTotal: 0, sessions: [],
  threads: [], threadsArchived: 0, tasks: [], tasksProjects: [], tasksArchived: 0,
  watches: [], usage: {}, harnesses: { default: 'claude', thread: 'claude', items: [], list: {} },
  commands: [], auth: false, passkeys: 0, cwd: '', voice: false, asr: null, onCall: false,
  connected: false, offlineSince: 0, unread: 0,
  name: document.querySelector('meta[name="application-name"]')?.content || 'seimei',
};
export const hooks = Object.fromEntries(
  'drawer status tasks agents threads watches usage settings workerEvent sessionNudge'
    .split(' ').map((k) => [k, () => {}]),
);
export const brand = () => S.name || 'seimei';
export const harnessList = () => (S.harnesses?.items?.length
  ? S.harnesses.items : Object.values(S.harnesses?.list || {}));
export const harnessOf = (id) => harnessList().find((x) => x.id === id)
  || S.harnesses?.list?.[id] || harnessList()[0] || null;
export const harnessClean = (raw) => String(raw || '').trim().replace(/^acp:/, '');
export const harnessCap = (h, key) => {
  const caps = h?.capabilities || {};
  if (key === 'account') return !!(caps.account || caps.accounts || (Array.isArray(h?.accounts) && h.accounts.length));
  if (key === 'effort') return !!(caps.effort || (h?.efforts?.length));
  return !!caps[key];
};
export const harnessMonogram = (h) => {
  const label = harnessClean(h?.label || h?.id || '').replace(/[^A-Za-z0-9 ._-]+/g, ' ').trim();
  const words = label.split(/[\s._-]+/).filter(Boolean);
  if (words.length > 1) return words.slice(0, 2).map((w) => w[0]).join('').toUpperCase();
  return (label || '?').slice(0, 2).toUpperCase();
};
const acctCache = new Map();
export async function harnessAccounts(id) {
  const key = harnessClean(id);
  if (!key) return [];
  if (!acctCache.has(key)) {
    acctCache.set(key, api(`api/harnesses/${enc(key)}/accounts`)
      .then((d) => Array.isArray(d.accounts) ? d.accounts : []).catch(() => []));
  }
  return acctCache.get(key);
}

export async function req(path, opts = {}) {
  const init = { ...opts };
  const raw = init.body instanceof ArrayBuffer || init.body instanceof Blob
    || init.body instanceof Uint8Array || typeof init.body === 'string';
  if (init.body != null && !raw) {
    init.headers = { 'Content-Type': 'application/json', ...init.headers };
    init.body = JSON.stringify(init.body);
  }
  const r = await fetch(path, init);
  if (r.status === 401 && !opts.allow401) { location.reload(); throw new Error('Unauthorized'); }
  return r;
}
export async function api(path, opts) {
  const r = await req(path, opts);
  const data = await r.json().catch(() => ({}));
  if (!r.ok) throw Object.assign(new Error(data.error || `HTTP ${r.status}`), { status: r.status, data });
  return data;
}
export const post = (path, body = {}, opts = {}) => api(path, { method: 'POST', body, ...opts });
export const put = (path, body = {}, opts = {}) => api(path, { method: 'PUT', body, ...opts });

let lastPres = '';
export function setPresence(view) {
  const v = String(view || 'chat').slice(0, 20);
  if (v === lastPres) return;
  lastPres = v;
  req('api/presence', { method: 'POST', body: { view: v }, keepalive: v === 'hidden', allow401: true }).catch(() => {});
}

export function createStream({ getAfter, onEvent, onStatus }) {
  const s = { es: null, retry: 0, watch: 0, susp: 0, grace: 0, backoff: 2000, up: false };
  const drop = () => (s.es?.close(), (s.es = null));
  const mark = (up) => s.up !== up && ((s.up = S.connected = up),
    up ? (clearTimeout(s.grace), (s.grace = 0), (S.offlineSince = 0)) : (S.offlineSince ||= Date.now()), onStatus(up));
  const sched = () => !s.retry && (!document.hidden || S.onCall) && (
    (s.retry = setTimeout(connect, s.backoff * (0.8 + Math.random() * 0.4))),
    (s.backoff = Math.min(60000, s.backoff * 1.7))
  );
  const touch = (up = false) => {
    if (up) ((s.backoff = 2000), mark(true));
    clearTimeout(s.watch);
    s.watch = setTimeout(() => (drop(), mark(false), sched()), 75000);
  };
  const connect = () => {
    clearTimeout(s.retry);
    s.retry = 0;
    drop();
    s.es = Object.assign(new EventSource(`api/stream?after=${enc(getAfter())}&ping=45&cap=250`), {
      onopen: () => touch(true),
      onmessage(e) { touch(true); try { onEvent(JSON.parse(e.data)); } catch {} },
      async onerror() {
        if (s.es?.readyState === EventSource.CLOSED) {
          drop();
          clearTimeout(s.watch);
          try { if ((await fetch('api/auth/me')).status === 401) return location.reload(); } catch {}
          mark(false);
          sched();
        } else if (!s.grace) {
          s.grace = setTimeout(() => ((s.grace = 0), (!s.es || s.es.readyState !== 1) && mark(false)), 8000);
        }
      },
    });
    touch(false);
  };
  const wake = () => {
    clearTimeout(s.susp);
    s.susp = 0;
    navigator.serviceWorker?.ready?.then((r) => r.getNotifications?.())
      .then((ns) => ns?.forEach((n) => n.close())).catch(() => {});
    if (!s.es || s.es.readyState === EventSource.CLOSED) ((s.backoff = 2000), connect());
  };
  const doc = document.documentElement.classList;
  document.addEventListener('visibilitychange', () => {
    doc.toggle('doc-hidden', document.hidden);
    if (!document.hidden) return wake();
    setPresence('hidden');
    if (!S.onCall) s.susp = setTimeout(() => document.hidden && !S.onCall && drop(), 15000);
  });
  addEventListener('blur', () => doc.add('doc-blur'));
  addEventListener('focus', () => doc.remove('doc-blur'));
  addEventListener('online', wake);
  addEventListener('pageshow', (e) => e.persisted && wake());
  return { start: connect, reconnect: () => ((s.backoff = 2000), connect()) };
}

const toDate = (ts) => new Date(ts > 1e12 ? ts : ts * 1000);
export const fmtTime = (ts) => (ts ? toDate(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) : '');
export function fmtDay(ts) {
  if (!ts) return '';
  const [d, now] = [toDate(ts), new Date()];
  if (d.toDateString() === now.toDateString()) return 'Today';
  if (d.toDateString() === new Date(now - 86400000).toDateString()) return 'Yesterday';
  return d.toLocaleDateString([], {
    month: 'short', day: 'numeric', ...(d.getFullYear() !== now.getFullYear() && { year: 'numeric' }),
  });
}
export const when = (ts) => (!ts ? '' : toDate(ts).toDateString() === new Date().toDateString() ? fmtTime(ts)
  : toDate(ts).toLocaleDateString([], Math.abs((Date.now() - toDate(ts).getTime()) / 86400000) < 7
    ? { weekday: 'short' } : { month: 'short', day: 'numeric' }));
export const groupBy = (items, keyFn) => {
  const m = new Map();
  items.forEach((it) => { const k = keyFn(it); (m.get(k) || m.set(k, []).get(k)).push(it); });
  return [...m.entries()];
};
export const groupByDay = (items, tsFn) => groupBy(items, (it) => fmtDay(tsFn(it)) || 'Earlier');
export const relTime = (ts) => {
  if (!ts) return '';
  const s = Math.max(0, Math.floor(Date.now() / 1000 - (ts > 1e12 ? ts / 1000 : ts)));
  return s < 45 ? 'now' : s < 3600 ? `${Math.floor(s / 60)}m`
    : s < 86400 ? `${Math.floor(s / 3600)}h` : `${Math.floor(s / 86400)}d`;
};
export function dur(sec) {
  const s = Math.max(0, Math.round(sec || 0));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const hr = Math.floor(m / 60);
  if (hr < 24) return m % 60 ? `${hr}h ${m % 60}m` : `${hr}h`;
  const d = Math.floor(hr / 24);
  return hr % 24 ? `${d}d ${hr % 24}h` : `${d}d`;
}
export const formatBytes = (n, v = Number(n || 0)) => (v < 1024 ? `${v} B`
  : v < 1048576 ? `${(v / 1024).toFixed(v < 10240 ? 1 : 0)} KB` : `${(v / 1048576).toFixed(1)} MB`);
export const fmtPct = (v) => `${Math.round(Math.max(0, Number(v || 0)) * 100)}%`;
export const fmtUsd = (v, n = Number(v || 0)) => `$${n >= 100 ? Math.round(n).toLocaleString('en-US') : n.toFixed(2)}`;
export const fmtTok = (n, v = Number(n || 0)) => (v >= 1e6 ? `${(v / 1e6).toFixed(1).replace(/\.0$/, '')}M`
  : v >= 1e3 ? `${Math.round(v / 1e3)}k` : String(Math.round(v)));

const b64 = (buf) => btoa(String.fromCharCode(...new Uint8Array(buf)))
  .replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
export const unb64 = (s) => Uint8Array.from(
  atob(s.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((s.length + 3) % 4)), (c) => c.charCodeAt(0),
);
const pkApi = async (path, body = {}) => {
  const r = await req(path, { method: 'POST', body, allow401: true });
  return { status: r.status, ok: r.ok, data: await r.json().catch(() => ({})) };
};
const credJSON = (c, r = c.response) => ({
  id: c.id, rawId: b64(c.rawId), type: c.type, authenticatorAttachment: c.authenticatorAttachment ?? null,
  clientExtensionResults: c.getClientExtensionResults?.() ?? {},
  response: r.attestationObject
    ? { clientDataJSON: b64(r.clientDataJSON), attestationObject: b64(r.attestationObject),
      transports: r.getTransports?.() ?? [] }
    : { clientDataJSON: b64(r.clientDataJSON), authenticatorData: b64(r.authenticatorData),
      signature: b64(r.signature), userHandle: r.userHandle ? b64(r.userHandle) : null },
});
async function pkFlow(reg, name) {
  const o = await pkApi(`api/auth/passkey/${reg ? 'register/' : ''}options`);
  if (!o.ok) return { ok: false, status: o.status };
  o.data.challenge = unb64(o.data.challenge);
  const k = reg ? 'excludeCredentials' : 'allowCredentials';
  if (reg) o.data.user.id = unb64(o.data.user.id);
  o.data[k] = (o.data[k] || []).map((c) => ({ ...c, id: unb64(c.id) }));
  try {
    const cred = await navigator.credentials[reg ? 'create' : 'get']({ publicKey: o.data });
    return await pkApi(`api/auth/passkey/${reg ? 'register' : 'login'}`,
      reg ? { credential: credJSON(cred), name } : credJSON(cred));
  } catch (e) {
    return { ok: false, cancelled: !reg || e.name === 'NotAllowedError', exists: e.name === 'InvalidStateError' };
  }
}
export const passkey = {
  supported: () => !!window.PublicKeyCredential,
  api: pkApi, login: () => pkFlow(false), register: (name) => pkFlow(true, name),
  deviceName: () => {
    const m = navigator.userAgent.match(/Android|iPhone|iPad|Linux|Mac|Windows/);
    return `${m ? (m[0] === 'iPad' ? 'iPhone' : m[0]) : 'Browser'}, ${new Date().toLocaleDateString()}`;
  },
};

const THEMES = ['catppuccin', 'rose-pine', 'gruvbox', 'nord', 'material-you'];
const [themeFiles, darkMq, themeListeners] = [{}, matchMedia('(prefers-color-scheme: dark)'), new Set()];
let [serverSeed, seedFetched, serverThemeCfg] = [ls.get('seimei.themeSeed'), false, null];
try { serverThemeCfg = JSON.parse(document.querySelector('meta[name="seimei-theme"]')?.content || 'null'); } catch {}

export const availableThemes = () => (serverThemeCfg?.custom ? ['custom', ...THEMES] : THEMES);
export const phoneSeed = () => serverSeed;
export const isDarkTheme = (p = themePrefs()) => p.mode === 'dark' || (p.mode === 'system' && darkMq.matches);
export const seedOf = (p = themePrefs()) => serverSeed?.seed || p.seed || '#6750a4';
export const onTheme = (f) => themeListeners.add(f);
export const themeFile = (name) => (themeFiles[name]
  ||= fetch(new URL(`./themes/${name}.json`, import.meta.url)).then((r) => r.json()));

export function themePrefs() {
  const [saved, cfg] = [ls.get('seimei.theme', {}), serverThemeCfg || {}];
  const p = {
    theme: saved.theme ?? cfg.preset ?? 'catppuccin', mode: saved.mode ?? cfg.mode ?? 'system',
    accent: saved.accent ?? cfg.accent ?? null, seed: saved.seed ?? cfg.seed ?? null,
  };
  if (!availableThemes().includes(p.theme)) p.theme = 'catppuccin';
  return p;
}

const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const mix = (a, b, t) => '#' + rgb(a)
  .map((v, i) => Math.round(v * t + rgb(b)[i] * (1 - t)).toString(16).padStart(2, '0')).join('');
const MCU_PAIRS = (
  'surface surface-low:surfaceContainerLow surface-lowest:surfaceContainerLowest container:surfaceContainer '
  + 'container-high:surfaceContainerHigh container-highest:surfaceContainerHighest primary on-primary:onPrimary '
  + 'primary-container:primaryContainer on-primary-container:onPrimaryContainer inverse-primary:inversePrimary '
  + 'tonal:secondaryContainer on-tonal:onSecondaryContainer error on-error:onError error-container:errorContainer '
  + 'on-error-container:onErrorContainer text:onSurface text-2:onSurfaceVariant outline'
).split(' ').map((s) => s.split(':'));

async function materialTokens(f, dark, seed) {
  const { Hct, SchemeTonalSpot, argbFromHex, hexFromArgb } = await import('./mcu.js');
  const m = new SchemeTonalSpot(Hct.fromInt(argbFromHex(seed)), dark, 0);
  const t = Object.fromEntries(MCU_PAIRS.map(([k, mk]) => [k, hexFromArgb(m[mk || k])]));
  const side = f[dark ? 'dark' : 'light'];
  const box = (c) => mix(c, t.surface, dark ? 0.18 : 0.14);
  const on = (c) => mix(c, dark ? '#ffffff' : '#000000', dark ? 0.46 : 0.5);
  return Object.assign(t, {
    tint: mix(t.primary, t.surface, 0.07), 'text-3': mix(t['text-2'], t.surface, dark ? 0.78 : 0.86),
    ok: side.ok, warn: side.warn, 'warn-container': box(side.warn), 'on-warn-container': on(side.warn),
    'ok-container': box(side.ok), 'on-ok-container': on(side.ok), tints: side.tints,
    'on-warn': dark ? mix(side.warn, '#000000', 0.22) : '#ffffff',
    'on-ok': dark ? mix(side.ok, '#000000', 0.18) : '#ffffff',
  });
}

export async function themeTokens(name, dark, p = themePrefs()) {
  const f = await themeFile(name);
  if (f.dynamic) return materialTokens(f, dark, seedOf(p));
  const [side, t] = [dark ? 'dark' : 'light', { ...f[dark ? 'dark' : 'light'] }];
  const acc = f.accents && (p.accent || f.accent);
  if (acc && f.accents[side]?.[acc]) Object.assign(t, f.accents[side][acc]);
  t['on-error'] ||= dark ? mix(t.error, '#000000', 0.18) : '#ffffff';
  t['on-ok'] ||= dark ? mix(t.ok, '#000000', 0.18) : '#ffffff';
  return t;
}

export const setThemeVars = (node, t) => Object.entries(t)
  .forEach(([k, v]) => typeof v === 'string' && k !== 'label' && node.style.setProperty(`--${k}`, v));

async function applyTheme(p = themePrefs()) {
  const d = isDarkTheme(p);
  const t = await themeTokens(availableThemes().includes(p.theme) ? p.theme : 'catppuccin', d, p);
  setThemeVars(document.documentElement, t);
  document.documentElement.style.colorScheme = d ? 'dark' : 'light';
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', t.surface);
  const sig = `${document.querySelector('meta[name="seimei-theme"]')?.content || ''}|`
    + `${document.querySelector('link[rel="stylesheet"]')?.getAttribute('href') || ''}`;
  const vars = Object.fromEntries(Object.entries(t).filter(([k, v]) => typeof v === 'string' && k !== 'label'));
  ls.set('seimei.themeVars', { dark: d, sig, vars });
  themeListeners.forEach((f) => f(t));
  return t;
}
const fetchSeed = () => !seedFetched && ((seedFetched = true),
  fetch('api/theme').then((r) => (r.ok ? r.json() : null)).then(phoneTheme).catch(() => {}));
export function setTheme(change) {
  ls.set('seimei.theme', { ...ls.get('seimei.theme', {}), ...change });
  const p = themePrefs();
  if (p.theme === 'material-you') fetchSeed();
  return applyTheme(p);
}
export function applyServerTheme(cfg) {
  const next = cfg && typeof cfg === 'object' ? {
    preset: cfg.preset || null, mode: cfg.mode || null, accent: cfg.accent || null,
    seed: cfg.seed || null, custom: !!cfg.custom,
  } : null;
  if (cfg?.custom && typeof cfg.custom === 'object') themeFiles.custom = Promise.resolve(cfg.custom);
  else if (!next?.custom) delete themeFiles.custom;
  const same = JSON.stringify(serverThemeCfg) === JSON.stringify(next);
  serverThemeCfg = next;
  if (!same || (cfg?.custom && typeof cfg.custom === 'object')) applyTheme();
}
export function phoneTheme(rec) {
  if (!rec?.seed || rec.seed === serverSeed?.seed) return;
  serverSeed = rec;
  ls.set('seimei.themeSeed', rec);
  if (themePrefs().theme === 'material-you') applyTheme();
}
export async function initTheme(seed = true) {
  darkMq.addEventListener('change', () => themePrefs().mode === 'system' && applyTheme());
  await applyTheme();
  if (seed && themePrefs().theme === 'material-you') fetchSeed();
}
