// Themes: each is a token file in themes/ (contrib/themes.py builds them); the page sets its tokens as CSS variables on <html>.
// Light or dark follows the system unless pinned.
// Material You builds an M3 scheme from a seed: the phone app's wallpaper (api/theme), else one picked here.
// theme-boot.js puts the last tokens back before the first paint.

const KEY = 'seimei.theme', VARS = 'seimei.themeVars', SEED = 'seimei.themeSeed';
const THEMES = ['catppuccin', 'oled', 'rose-pine', 'gruvbox', 'nord', 'material-you'];
const files = {};
const dark = matchMedia('(prefers-color-scheme: dark)');
let serverSeed = load(SEED);
const listeners = new Set();

function readMetaTheme() {
  try {
    const raw = document.querySelector('meta[name="seimei-theme"]')?.content;
    if (!raw) return null;
    const v = JSON.parse(raw);
    return v && typeof v === 'object' ? v : null;
  } catch { return null; }
}

let serverCfg = readMetaTheme();

export function availableThemes() {
  return serverCfg?.custom ? ['custom', ...THEMES] : THEMES;
}

function load(k) {
  try { return JSON.parse(localStorage.getItem(k) || 'null'); } catch { return null; }
}
function save(k, v) {
  try { localStorage.setItem(k, JSON.stringify(v)); } catch {}
}

export function prefs() {
  const list = availableThemes();
  const base = {
    theme: serverCfg?.preset || 'catppuccin',
    mode: serverCfg?.mode || 'system',
    flavor: serverCfg?.flavor || 'mocha',
    accent: serverCfg?.accent || null,
    seed: serverCfg?.seed || null,
  };
  const saved = load(KEY) || {};
  const p = { ...base };
  for (const k of ['theme', 'mode', 'flavor', 'accent', 'seed']) {
    if (saved[k] !== undefined && saved[k] !== null) p[k] = saved[k];
  }
  if (!list.includes(p.theme)) p.theme = list.includes(base.theme) ? base.theme : 'catppuccin';
  return p;
}

export function isDark(p = prefs()) {
  return p.mode === 'dark' || (p.mode === 'system' && dark.matches);
}

export async function file(name) {
  if (!files[name]) files[name] = fetch(new URL(`./themes/${name}.json`, import.meta.url)).then((r) => r.json());
  return files[name];
}

// The seed Material You uses here: the phone's, else the one picked on this page, else the M3 baseline.
export function seedOf(p = prefs()) {
  return serverSeed?.seed || p.seed || '#6750a4';
}
export function phoneSeed() {
  return serverSeed;
}

function rgb(h) {
  return [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
}
// t of a, the rest b: the same rule contrib/themes.py and Theme.kt use.
function mix(a, b, t) {
  const x = rgb(a), y = rgb(b);
  return '#' + x.map((v, i) => Math.round(v * t + y[i] * (1 - t)).toString(16).padStart(2, '0')).join('');
}

function extras(t, isDark) {
  const s = t.surface;
  const on = (c) => isDark ? mix(c, '#ffffff', .46) : mix(c, '#000000', .5);
  const box = (c) => isDark ? mix(c, s, .18) : mix(c, s, .14);
  return {
    'warn-container': box(t.warn), 'on-warn-container': on(t.warn), 'ok-container': box(t.ok), 'on-ok-container': on(t.ok),
    'error-container': box(t.error), 'on-error-container': on(t.error),
    'on-warn': isDark ? mix(t.warn, '#000000', .22) : '#ffffff',
    'on-error': isDark ? mix(t.error, '#000000', .18) : '#ffffff',
    'on-ok': isDark ? mix(t.ok, '#000000', .18) : '#ffffff',
  };
}

// An M3 scheme as seimei's tokens.
async function material(f, isDark, seed) {
  const { Hct, SchemeTonalSpot, argbFromHex, hexFromArgb } = await import('./mcu.js');
  const m = new SchemeTonalSpot(Hct.fromInt(argbFromHex(seed)), isDark, 0);
  const c = (k) => hexFromArgb(m[k]);
  const side = f[isDark ? 'dark' : 'light'];
  const t = {
    surface: c('surface'), 'surface-low': c('surfaceContainerLow'), 'surface-lowest': c('surfaceContainerLowest'),
    container: c('surfaceContainer'), 'container-high': c('surfaceContainerHigh'), 'container-highest': c('surfaceContainerHighest'),
    primary: c('primary'), 'on-primary': c('onPrimary'), 'primary-container': c('primaryContainer'),
    'on-primary-container': c('onPrimaryContainer'), 'inverse-primary': c('inversePrimary'),
    tonal: c('secondaryContainer'), 'on-tonal': c('onSecondaryContainer'),
    ok: side.ok, warn: side.warn, error: c('error'),
    text: c('onSurface'), 'text-2': c('onSurfaceVariant'), 'text-3': mix(c('onSurfaceVariant'), c('surface'), isDark ? .78 : .86), outline: c('outline'),
  };
  t.tint = mix(t.primary, t.surface, .07);
  Object.assign(t, extras(t, isDark));
  t['error-container'] = c('errorContainer');
  t['on-error-container'] = c('onErrorContainer');
  t['on-error'] = c('onError');
  t.tints = side.tints;
  return t;
}

// The tokens of [name] on one side, with its flavor/accent (Catppuccin/OLED) or seed (Material You).
export async function tokens(name, isDark, p = prefs()) {
  const f = await file(name);
  if (f.dynamic) return material(f, isDark, seedOf(p));
  const side = isDark ? 'dark' : 'light';
  const t = { ...f[side] };
  if (isDark && f.flavors && p.flavor && f.flavors[p.flavor]) Object.assign(t, f.flavors[p.flavor]);
  const accSrc = f.accents ? f : (name === 'oled' ? await file('catppuccin') : null);
  const acc = accSrc?.accents && (p.accent || f.accent || accSrc.accent);
  if (acc && accSrc.accents[side][acc]) {
    Object.assign(t, accSrc.accents[side][acc]);
    if (name === 'oled') {
      const s = t.surface;
      t['on-primary'] = isDark ? '#000000' : '#ffffff';
      t.tint = mix(t.primary, s, isDark ? .08 : .07);
      if (isDark) t['primary-container'] = mix(t['primary-container'], s, .75);
    }
  }
  if (isDark && f.flavors && p.flavor && f.flavors[p.flavor]?.['on-primary']) t['on-primary'] = f.flavors[p.flavor]['on-primary'];
  if (!t['on-error']) t['on-error'] = isDark ? mix(t.error, '#000000', .18) : '#ffffff';
  if (!t['on-ok']) t['on-ok'] = isDark ? mix(t.ok, '#000000', .18) : '#ffffff';
  return t;
}

export function setVars(node, t) {
  for (const [k, v] of Object.entries(t)) if (typeof v === 'string' && k !== 'label') node.style.setProperty(`--${k}`, v);
}

function serverSig() {
  const meta = document.querySelector('meta[name="seimei-theme"]')?.content || '';
  const css = document.querySelector('link[rel="stylesheet"]')?.getAttribute('href') || '';
  return `${meta}|${css}`;
}

export let current = null;

async function apply(p = prefs()) {
  const d = isDark(p);
  const list = availableThemes();
  const t = await tokens(list.includes(p.theme) ? p.theme : 'catppuccin', d, p);
  const root = document.documentElement;
  setVars(root, t);
  root.style.colorScheme = d ? 'dark' : 'light';
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', t.surface);
  current = t;
  save(VARS, {
    dark: d,
    sig: serverSig(),
    vars: Object.fromEntries(Object.entries(t).filter(([k, v]) => typeof v === 'string' && k !== 'label')),
  });
  for (const f of listeners) f(t);
  return t;
}

export function onTheme(f) {
  listeners.add(f);
}

let seedFetched = false;
function fetchServerSeed() {
  if (seedFetched) return;
  seedFetched = true;
  fetch('api/theme').then((r) => (r.ok ? r.json() : null)).then(phone).catch(() => {});
}

export function set(change) {
  const stored = { ...(load(KEY) || {}), ...change };
  save(KEY, stored);
  const p = prefs();
  if (p.theme === 'material-you') fetchServerSeed();
  return apply(p);
}

// Updates server-provided [theme] defaults/palette from API responses (e.g. api/history).
export function applyServerTheme(cfg) {
  const next = cfg && typeof cfg === 'object' ? {
    preset: cfg.preset || null,
    mode: cfg.mode || null,
    accent: cfg.accent || null,
    seed: cfg.seed || null,
    custom: !!cfg.custom,
  } : null;
  if (cfg?.custom && typeof cfg.custom === 'object') files.custom = Promise.resolve(cfg.custom);
  else if (!next?.custom) delete files.custom;
  const same = JSON.stringify(serverCfg) === JSON.stringify(next);
  serverCfg = next;
  if (!same || (cfg?.custom && typeof cfg.custom === 'object')) apply();
}

// The phone's seed came in (api/theme or the event stream): Material You follows it.
export function phone(rec) {
  if (!rec?.seed || rec.seed === serverSeed?.seed) return;
  serverSeed = rec;
  save(SEED, rec);
  if (prefs().theme === 'material-you') apply();
}

// [seed]: ask the server for the phone's seed only when Material You is active.
export async function init(seed = true) {
  dark.addEventListener('change', () => { if (prefs().mode === 'system') apply(); });
  await apply();
  if (seed && prefs().theme === 'material-you') fetchServerSeed();
}
