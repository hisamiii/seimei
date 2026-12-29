// The theme picker: Menu, then Theme. Each tile is a small chat drawn in its theme's own tokens.
import { el } from './util.js';
import { sheet, showSheet } from './sheet.js';
import { availableThemes, file, tokens, setVars, prefs, set, isDark, phoneSeed, seedOf, onTheme } from './theme.js';

// An element with children (strings or nodes).
function h(tag, cls, ...kids) {
  const e = el(tag, cls);
  e.append(...kids);
  return e;
}

const MODES = [['system', 'System'], ['light', 'Light'], ['dark', 'Dark']];
const FLAVORS = [['mocha', 'Mocha'], ['macchiato', 'Macchiato'], ['frappe', 'Frappe']];

function preview() {
  const card = h('div', 'tcard', h('div', 'tct', 'Run ', el('code', null, 'deploy.sh'), '?'),
    h('div', 'tbt', el('span', 'tdeny', 'Deny'), el('span', 'tallow', 'Allow')));
  return h('div', 'tprev', el('div', 'tub', 'ship it'), h('div', 'tsay', 'Deployed ', el('b', null, '0ea1eca'), '. Tests pass.'), card);
}

async function tile(name, p) {
  const f = await file(name);
  const d = isDark(p);
  const prev = preview();
  setVars(prev, await tokens(name, d, p));
  const sub = el('span', null);
  const b = h('button', 'ttile' + (p.theme === name ? ' sel' : ''), prev, h('div', 'tlbl', el('b', null, f.name), sub));
  b.type = 'button';
  b.setAttribute('aria-pressed', String(p.theme === name));
  b.addEventListener('click', () => set({ theme: name }));
  if (!f.dynamic) {
    sub.textContent = d && f.flavors && f.flavors[p.flavor]?.label ? f.flavors[p.flavor].label : f[d ? 'dark' : 'light'].label;
    return b;
  }
  const ph = phoneSeed();
  const from = ph?.from && !/^(sdk_|emulator|generic)/i.test(ph.from) ? ph.from : 'your phone';
  sub.textContent = ph ? `From ${from}'s wallpaper` : 'Custom seed';
  return b;
}

function seedRow(p) {
  const seed = seedOf(p);
  const dot = el('label', 'tdot tseed-dot on');
  dot.title = 'Pick seed color';
  dot.style.setProperty('background', seed);
  const input = el('input');
  input.type = 'color';
  input.value = seed;
  input.setAttribute('aria-label', 'Material You seed color');
  input.addEventListener('change', () => set({ theme: 'material-you', seed: input.value }));
  dot.append(input);
  return h('div', 'trow', el('span', 'trl', 'Seed color'), dot);
}

function flavorRow(p) {
  const seg = el('div', 'tseg');
  seg.setAttribute('role', 'radiogroup');
  seg.setAttribute('aria-label', 'Catppuccin dark flavor');
  for (const [k, label] of FLAVORS) {
    const on = (p.flavor || 'mocha') === k;
    const b = el('button', `sl${on ? ' on' : ''}`, label);
    b.type = 'button';
    b.setAttribute('role', 'radio');
    b.setAttribute('aria-checked', String(on));
    b.addEventListener('click', () => set({ flavor: k }));
    seg.append(b);
  }
  return h('div', 'trow', el('span', 'trl', 'Dark flavor'), seg);
}

async function accents(p) {
  const f = await file('catppuccin');
  const side = isDark(p) ? 'dark' : 'light';
  const on = p.accent || f.accent;
  const dots = el('div', 'tdots');
  for (const [n, t] of Object.entries(f.accents[side])) {
    const b = el('button', 'tdot' + (n === on ? ' on' : ''));
    b.type = 'button';
    b.title = n;
    b.setAttribute('aria-label', `Accent ${n}`);
    b.style.setProperty('background', t.primary);
    b.addEventListener('click', () => set({ accent: n }));
    dots.append(b);
  }
  return h('div', 'trow', el('span', 'trl', 'Accent'), dots);
}

let renderGen = 0;
let mounted = null;

function mountShell() {
  const seg = el('div', 'tseg');
  seg.setAttribute('role', 'radiogroup');
  seg.setAttribute('aria-label', 'Color mode');
  const btns = new Map();
  for (const [m, label] of MODES) {
    const b = el('button', 'sl', label);
    b.type = 'button';
    b.setAttribute('role', 'radio');
    b.addEventListener('click', () => set({ mode: m }));
    seg.append(b);
    btns.set(m, b);
  }
  const rest = el('div');
  rest.style.display = 'contents';
  const head = el('h2', 'list', 'Theme');
  const row = h('div', 'trow', seg);
  sheet.body.replaceChildren(head, row, rest);
  mounted = { row, btns, rest };
  return mounted;
}

async function render() {
  const gen = ++renderGen;
  const p = prefs();
  const ui = mounted && mounted.row.isConnected ? mounted : mountShell();
  for (const [m, b] of ui.btns) {
    const on = m === p.mode;
    b.classList.toggle('on', on);
    b.setAttribute('aria-checked', String(on));
  }
  const grid = h('div', 'tgrid', ...(await Promise.all(availableThemes().map((n) => tile(n, p)))));
  const extras = [];
  if (p.theme === 'catppuccin' && isDark(p)) extras.push(flavorRow(p));
  if (p.theme === 'catppuccin' || p.theme === 'oled') extras.push(await accents(p));
  else if (p.theme === 'material-you' && !phoneSeed()) extras.push(seedRow(p));
  if (gen !== renderGen || sheet.view !== 'theme' || !ui.rest.isConnected) return;
  ui.rest.replaceChildren(grid, ...extras);
}

export async function openThemes() {
  mounted = null;
  showSheet('theme');
  await render();
}

// The phone's seed or the system's light/dark changed while the picker is open.
onTheme(() => { if (sheet.view === 'theme') render(); });
