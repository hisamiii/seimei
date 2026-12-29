// The theme picker: each tile is a small chat drawn in its theme's own tokens.
import { h } from './dom.js';
import { sheet, showSheet, segmented } from './ui.js';
import { availableThemes, file, tokens, setVars, prefs, set, isDark, phoneSeed, seedOf, onTheme } from './theme.js';

const MODES = [['system', 'System'], ['light', 'Light'], ['dark', 'Dark']];
const FLAVORS = [['mocha', 'Mocha'], ['macchiato', 'Macchiato'], ['frappe', 'Frappe']];

function preview() {
  return h('div', { class: 'tprev' },
    h('div', { class: 'tub' }, 'ship it'),
    h('div', { class: 'tsay' }, 'Deployed ', h('b', null, '0ea1eca'), '. Tests pass.'),
    h('div', { class: 'tcard' },
      h('div', { class: 'tct' }, 'Run ', h('code', null, 'deploy.sh'), '?'),
      h('div', { class: 'tbt' }, h('span', { class: 'tdeny' }, 'Deny'), h('span', { class: 'tallow' }, 'Allow'))));
}

async function tile(name, p) {
  const f = await file(name);
  const d = isDark(p);
  const prev = preview();
  setVars(prev, await tokens(name, d, p));
  const sub = h('span');
  const b = h('button', { class: `ttile${p.theme === name ? ' sel' : ''}`, type: 'button', 'aria-pressed': String(p.theme === name) },
    prev, h('div', { class: 'tlbl' }, h('b', null, f.name), sub));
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
  const input = h('input', { type: 'color', value: seed, 'aria-label': 'Material You seed color' });
  input.addEventListener('change', () => set({ theme: 'material-you', seed: input.value }));
  const dot = h('label', { class: 'tdot tseed-dot on', title: 'Pick seed color', style: { background: seed } }, input);
  return h('div', { class: 'trow' }, h('span', { class: 'trl' }, 'Seed color'), dot);
}

function flavorRow(p) {
  const seg = segmented({
    values: FLAVORS.map(([k]) => k), value: p.flavor || 'mocha', onChange: (k) => set({ flavor: k }),
    labelOf: (k) => FLAVORS.find(([x]) => x === k)[1], ariaLabel: 'Catppuccin dark flavor', cls: 'tseg',
  });
  return h('div', { class: 'trow' }, h('span', { class: 'trl' }, 'Dark flavor'), seg);
}

async function accents(p) {
  const f = await file('catppuccin');
  const side = isDark(p) ? 'dark' : 'light';
  const on = p.accent || f.accent;
  const dots = h('div', { class: 'tdots' });
  for (const [n, t] of Object.entries(f.accents[side])) {
    const b = h('button', { class: `tdot${n === on ? ' on' : ''}`, type: 'button', title: n, 'aria-label': `Accent ${n}`, style: { background: t.primary } });
    b.addEventListener('click', () => set({ accent: n }));
    dots.append(b);
  }
  return h('div', { class: 'trow' }, h('span', { class: 'trl' }, 'Accent'), dots);
}

let renderGen = 0;
async function render() {
  const gen = ++renderGen;
  const p = prefs();
  const modeSeg = segmented({
    values: MODES.map(([m]) => m), value: p.mode, onChange: (m) => set({ mode: m }),
    labelOf: (m) => MODES.find(([x]) => x === m)[1], ariaLabel: 'Color mode', cls: 'tseg',
  });
  const grid = h('div', { class: 'tgrid' }, ...(await Promise.all(availableThemes().map((n) => tile(n, p)))));
  const extras = [];
  if (p.theme === 'catppuccin' && isDark(p)) extras.push(flavorRow(p));
  if (p.theme === 'catppuccin' || p.theme === 'oled') extras.push(await accents(p));
  else if (p.theme === 'material-you' && !phoneSeed()) extras.push(seedRow(p));
  if (gen !== renderGen || sheet.view !== 'theme') return;
  sheet.body.replaceChildren(h('h2', { class: 'list' }, 'Theme'), h('div', { class: 'trow' }, modeSeg), grid, ...extras);
}

export async function openThemes() {
  showSheet('theme');
  await render();
}
onTheme(() => { if (sheet.view === 'theme') render(); });
