// Sandboxed HTML/SVG artifact cards and modal viewer. At most one iframe exists while the viewer is open and visible.
import { h, svg, ICON } from './dom.js';
import { formatBytes } from './core.js';

function artifactId(ev) {
  if (ev.artifact) return String(ev.artifact);
  const url = String(ev.url || '');
  return url.split('/').pop() || '';
}
function artifactUrl(ev) {
  const id = artifactId(ev);
  return id ? `api/artifacts/${encodeURIComponent(id)}` : '';
}
function downloadFilename(ev) {
  const ext = ev.kind === 'svg' ? '.svg' : '.html';
  const raw = String(ev.title || 'artifact').trim().replace(/[^a-zA-Z0-9._ -]+/g, '_').replace(/^\.+/, '') || 'artifact';
  return raw.toLowerCase().endsWith(ext) ? raw : `${raw}${ext}`;
}

let modal = null, titleEl = null, pillEl = null, copyBtn = null, dlLink = null, stageEl = null, frame = null, active = null, copyTimer = 0;

function ensureModal() {
  if (modal) return;
  const scrim = h('button', { class: 'art-scrim', type: 'button', 'aria-label': 'Close artifact' });
  scrim.addEventListener('click', () => closeArtifact());
  titleEl = h('h2', { class: 'art-title', id: 'art-modal-title' });
  pillEl = h('span', { class: 'art-pill' });
  copyBtn = h('button', { class: 'btn art-btn sl', type: 'button' }, 'Copy');
  copyBtn.addEventListener('click', copySource);
  dlLink = h('a', { class: 'btn art-btn sl' }, 'Download');
  const closeBtn = h('button', { class: 'icon-btn art-close sl', type: 'button', 'aria-label': 'Close' }, svg(ICON.close, 20));
  closeBtn.addEventListener('click', () => closeArtifact());
  const head = h('header', { class: 'art-head' },
    h('div', { class: 'art-info' }, titleEl, pillEl),
    h('div', { class: 'art-actions' }, copyBtn, dlLink, closeBtn));
  stageEl = h('div', { class: 'art-stage' });
  modal = h('div', { class: 'art-modal', hidden: true, role: 'dialog', 'aria-modal': 'true', 'aria-labelledby': 'art-modal-title' },
    scrim, h('section', { class: 'art-panel' }, head, stageEl));
  document.body.append(modal);
}
function teardownFrame() {
  if (!frame) return;
  frame.src = 'about:blank';
  frame.remove();
  frame = null;
}
function mountFrame() {
  if (!active || !stageEl || document.hidden) return;
  teardownFrame();
  const url = artifactUrl(active);
  if (!url) return;
  const f = h('iframe', { class: 'art-frame', sandbox: 'allow-scripts', referrerpolicy: 'no-referrer', title: active.title || 'Artifact', src: url });
  stageEl.replaceChildren(f);
  frame = f;
}
async function copySource() {
  if (!active || !copyBtn) return;
  const url = artifactUrl(active);
  if (!url) return;
  clearTimeout(copyTimer);
  try {
    const res = await fetch(url);
    if (!res.ok) throw new Error('fetch failed');
    await navigator.clipboard.writeText(await res.text());
    copyBtn.textContent = 'Copied';
  } catch { copyBtn.textContent = 'Copy failed'; }
  copyTimer = setTimeout(() => { if (copyBtn) copyBtn.textContent = 'Copy'; }, 1400);
}
export const artifactOpen = () => Boolean(modal && !modal.hidden);
export function openArtifact(ev) {
  const url = artifactUrl(ev);
  if (!url) return;
  ensureModal();
  const wasOpen = artifactOpen();
  active = { artifact: artifactId(ev), title: ev.title || 'Artifact', kind: ev.kind === 'svg' ? 'svg' : 'html', size: ev.size || 0, url };
  titleEl.textContent = active.title;
  pillEl.textContent = active.kind.toUpperCase();
  copyBtn.textContent = 'Copy';
  clearTimeout(copyTimer);
  dlLink.href = `${url}?download=1&name=${encodeURIComponent(active.title)}`;
  dlLink.download = downloadFilename(active);
  modal.hidden = false;
  if (!wasOpen && !history.state?.artifact) history.pushState({ artifact: true }, '');
  mountFrame();
}
export function closeArtifact(fromHistory = false) {
  teardownFrame();
  active = null;
  clearTimeout(copyTimer);
  if (!modal || modal.hidden) return;
  modal.hidden = true;
  if (!fromHistory && history.state?.artifact) history.back();
}
document.addEventListener('visibilitychange', () => {
  if (document.hidden) teardownFrame();
  else if (active && artifactOpen() && !frame) mountFrame();
});
export function artifactCard(ev) {
  const kind = ev.kind === 'svg' ? 'SVG' : 'HTML';
  const openBtn = h('button', { class: 'btn tonal art-open sl', type: 'button' }, 'Open');
  openBtn.addEventListener('click', (e) => { e.stopPropagation(); openArtifact(ev); });
  const card = h('div', { class: 'acard sl', role: 'button', tabIndex: 0 },
    h('span', { class: 'ic' }, svg(ICON.artifact, 20)),
    h('span', { class: 'txt' }, h('b', null, ev.title || 'Artifact'),
      h('span', { class: 'meta' }, h('span', { class: 'art-pill' }, kind), h('small', null, formatBytes(ev.size)))),
    openBtn);
  card.addEventListener('click', () => openArtifact(ev));
  card.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); openArtifact(ev); }
  });
  return card;
}
