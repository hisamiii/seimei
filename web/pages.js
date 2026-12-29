// Library: the armed watch rules and every picture and file shown or sent in the chat.
import { $, h, svg, patch, ICON } from './dom.js';
import { S, hooks, brand, ago, clock, dayKey, dayLabel, getJSON, postJSON, view } from './core.js';
import { segmented, empty, loader, sheetMenu, snack } from './ui.js';
import { fileChip } from './chat.js';

const WATCH_ICON = { time: ICON.time, exits: ICON.exits, reboot: ICON.reboot, ping: ICON.ping };
const GROUPS = [['time', 'Timers'], ['exits', 'When it exits'], ['reboot', 'After reboot'], ['ping', 'Pings']];
S.watches = [];
S.panels = [];
S.libraryView = 'files';
let watchFetch = 0, watchesLoaded = false, gallery = null, libUI = null;

function watchesFromPanels(panels) {
  const wp = Array.isArray(panels) ? panels.find((p) => p && p.id === 'watches') : null;
  if (!wp) return null;
  const rows = [];
  for (const sec of wp.sections || []) {
    for (const item of sec.items || []) {
      const m = item.meta || {};
      rows.push({ id: item.id, group: m.group || sec.id, title: item.title, sub: item.subtitle || '', at: m.at ?? null, every: m.every ?? null, running: !!item.active });
    }
  }
  return rows;
}
export function setPanels(panels) {
  if (!Array.isArray(panels)) return;
  S.panels = panels;
  const rows = watchesFromPanels(panels);
  if (rows !== null) {
    S.watches = rows;
    watchesLoaded = true;
    if (S.tab === 'library' && S.libraryView === 'watches') renderLibrary();
    hooks.drawer?.();
  }
}
export async function loadWatches(force = false) {
  if (!force && Date.now() - watchFetch < 3000) return S.watches;
  watchFetch = Date.now();
  const pr = await getJSON('api/panels');
  if (pr && Array.isArray(pr.panels)) setPanels(pr.panels);
  return S.watches;
}

function ahead(t) {
  const s = t - Date.now() / 1000;
  if (s <= 0) return 'due';
  return `in ${s < 3600 ? `${Math.max(1, Math.round(s / 60))}m` : s < 86400 ? `${Math.round(s / 3600)}h` : `${Math.round(s / 86400)}d`}`;
}

function watchRow(w) {
  const top = h('span', { class: 'top' }, h('b', null, w.title));
  if (w.group === 'time' && w.at) top.append(h('span', { class: 'wtime' }, h('time', null, clock(w.at)), h('small', null, ahead(w.at))));
  else if (w.at && w.group !== 'ping') top.append(h('time', null, ago(w.at)));
  const sub = h('span', { class: 'sub' });
  if (w.sub) sub.append(h('span', { class: 'line' }, w.sub));
  if (w.group === 'time' && w.every) sub.append(h('span', { class: 'wmeta' }, `Every ${w.every}`));
  const tile = h('span', { class: w.running ? 'tile sh work' : 'tile done', style: w.running ? { '--me': 'var(--shape-cookie9)' } : null },
    svg(WATCH_ICON[w.group] || WATCH_ICON.ping, 20));
  return h('button', { class: `agent sl ${w.running ? 'work' : 'done'}`, type: 'button', dataset: { key: `w:${w.id}`, watch: w.id } },
    tile, h('span', { class: 'txt' }, top, sub));
}

function watchMenu(w) {
  sheetMenu(w.title, [{
    icon: ICON.trash, label: 'Remove', hint: `${brand()} will be notified.`,
    run: async () => {
      const r = await postJSON('api/panels/watches/remove', { id: w.id });
      if (!r.ok) return snack(r.error);
      S.watches = S.watches.filter((x) => x.id !== w.id);
      renderLibrary();
      hooks.drawer?.();
      snack('Removed');
    },
  }]);
}

function renderWatches() {
  if (!watchesLoaded && !S.watches.length) return [loader('Loading watches…')];
  const parts = [];
  for (const [g, title] of GROUPS) {
    const rows = S.watches.filter((w) => w.group === g);
    if (!rows.length) continue;
    parts.push(h('section', { class: 'agroup', dataset: { key: `wg:${g}`, patch: '' } }, h('h2', null, title), ...rows.map(watchRow)));
  }
  if (!parts.length) parts.push(empty('No watches', 'Timers and active triggers appear here.'));
  return parts;
}

function renderFiles() {
  const parts = [];
  const days = new Map();
  for (const it of gallery) {
    const k = dayKey(it.t);
    if (!days.has(k)) days.set(k, { t: it.t, images: [], files: [] });
    days.get(k)[it.type === 'image' ? 'images' : 'files'].push(it);
  }
  for (const d of days.values()) {
    parts.push(h('h2', { class: 'fday' }, dayLabel(d.t)));
    if (d.images.length) {
      parts.push(h('div', { class: 'fgrid' }, ...d.images.map((it) => h('img', {
        src: `api/files/${it.file}?w=thumb`, loading: 'lazy', alt: it.caption || '', dataset: { file: it.file },
      }))));
    }
    if (d.files.length) {
      parts.push(h('div', { class: 'flist' }, ...d.files.map((it) => fileChip({ id: it.file, name: it.name, size: it.bytes, kind: it.kind }, it.t, it.from))));
    }
  }
  if (!parts.length) parts.push(empty('No files yet', 'Images and files shared in chat appear here.'));
  return parts;
}

function ensureLibrary() {
  if (libUI) return libUI;
  const page = $('library');
  const seg = segmented({
    values: ['files', 'watches'], value: S.libraryView, labelOf: (v) => (v === 'files' ? 'Files' : 'Watches'),
    ariaLabel: 'Library view', cls: 'tview',
    onChange: (v) => { S.libraryView = v; renderLibrary(); if (v === 'files') loadFiles(); else loadWatches(true); },
  });
  const content = h('div', { class: 'lib-content' });
  page.replaceChildren(seg, content);
  libUI = { seg, content };
  return libUI;
}
function syncSeg() {
  if (!libUI) return;
  for (const b of libUI.seg.children) {
    const on = b.textContent.toLowerCase() === S.libraryView;
    b.classList.toggle('on', on);
    b.setAttribute('aria-checked', String(on));
  }
}
function renderLibrary() {
  const ui = ensureLibrary();
  syncSeg();
  if (S.libraryView === 'files') {
    if (gallery) patch(ui.content, renderFiles(), 'key');
    else ui.content.replaceChildren(loader('Loading files…'));
  } else patch(ui.content, renderWatches(), 'key');
}
async function loadFiles() {
  if (gallery) { renderLibrary(); return; }
  renderLibrary();
  const r = await getJSON('api/gallery');
  if (!r) return;
  gallery = r.items;
  S.filesCount = gallery.length;
  hooks.drawer?.();
  if (S.tab === 'library' && S.libraryView === 'files') renderLibrary();
}
export function showLibrary(view = S.libraryView || 'files') {
  S.libraryView = view;
  ensureLibrary();
  renderLibrary();
  if (view === 'files') loadFiles();
  else loadWatches(true);
}

$('library').addEventListener('click', (e) => {
  const w = e.target.closest('[data-watch]');
  if (w) {
    const item = S.watches.find((x) => x.id === w.dataset.watch);
    if (item) watchMenu(item);
    return;
  }
  const img = e.target.closest('img[data-file]');
  if (img) view(img.src, { full: `api/files/${img.dataset.file}`, save: `api/files/${img.dataset.file}?download=1` });
});
