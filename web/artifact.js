// Sandboxed HTML/SVG artifact cards and modal viewer.
// Chat renders only static collapsed cards; at most one iframe exists while the viewer is open and visible.
import { el, svg } from './util.js';

const ICON_ARTIFACT = 'M9 8l-4 4 4 4M15 8l4 4-4 4';
const ICON_CLOSE = 'M6 6l12 12M18 6 6 18';

function formatBytes(n) {
  const bytes = Number(n) || 0;
  if (bytes >= 1 << 20) return `${(bytes / (1 << 20)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${bytes} B`;
}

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

let modal = null;
let titleEl = null;
let pillEl = null;
let copyBtn = null;
let dlLink = null;
let stageEl = null;
let frame = null;
let active = null;
let copyTimer = 0;

function ensureModal() {
  if (modal) return;
  modal = el('div', 'art-modal');
  modal.hidden = true;
  modal.setAttribute('role', 'dialog');
  modal.setAttribute('aria-modal', 'true');
  modal.setAttribute('aria-labelledby', 'art-modal-title');

  const scrim = el('button', 'art-scrim');
  scrim.type = 'button';
  scrim.setAttribute('aria-label', 'Close artifact');
  scrim.addEventListener('click', () => closeArtifact());

  const panel = el('section', 'art-panel');
  const head = el('header', 'art-head');
  const info = el('div', 'art-info');
  titleEl = el('h2', 'art-title');
  titleEl.id = 'art-modal-title';
  pillEl = el('span', 'art-pill');
  info.append(titleEl, pillEl);

  const actions = el('div', 'art-actions');
  copyBtn = el('button', 'btn art-btn sl', 'Copy');
  copyBtn.type = 'button';
  copyBtn.addEventListener('click', copySource);

  dlLink = el('a', 'btn art-btn sl', 'Download');

  const closeBtn = el('button', 'icon-btn art-close sl');
  closeBtn.type = 'button';
  closeBtn.setAttribute('aria-label', 'Close');
  closeBtn.append(svg(ICON_CLOSE, 20));
  closeBtn.addEventListener('click', () => closeArtifact());

  actions.append(copyBtn, dlLink, closeBtn);
  head.append(info, actions);

  stageEl = el('div', 'art-stage');
  panel.append(head, stageEl);
  modal.append(scrim, panel);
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
  // Opaque-origin sandbox: allows inline scripts for HTML artifacts while blocking cookies, storage, and network.
  const f = document.createElement('iframe');
  f.className = 'art-frame';
  f.setAttribute('sandbox', 'allow-scripts');
  f.setAttribute('referrerpolicy', 'no-referrer');
  f.title = active.title || 'Artifact';
  f.src = url;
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
    const source = await res.text();
    await navigator.clipboard.writeText(source);
    copyBtn.textContent = 'Copied';
  } catch {
    copyBtn.textContent = 'Copy failed';
  }
  copyTimer = setTimeout(() => {
    if (copyBtn) copyBtn.textContent = 'Copy';
  }, 1400);
}

export const artifactOpen = () => Boolean(modal && !modal.hidden);

export function openArtifact(ev) {
  const url = artifactUrl(ev);
  if (!url) return;
  ensureModal();
  const wasOpen = artifactOpen();
  active = {
    artifact: artifactId(ev),
    title: ev.title || 'Artifact',
    kind: ev.kind === 'svg' ? 'svg' : 'html',
    size: ev.size || 0,
    url,
  };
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

// Immediately tear down any active iframe when the tab goes hidden so animated artifacts burn 0% idle CPU.
document.addEventListener('visibilitychange', () => {
  if (document.hidden) teardownFrame();
  else if (active && artifactOpen() && !frame) mountFrame();
});

// Lightweight static collapsed preview card for the chat stream; never mounts an iframe inline.
export function artifactCard(ev) {
  const kind = ev.kind === 'svg' ? 'SVG' : 'HTML';
  const card = el('div', 'acard sl');
  card.setAttribute('role', 'button');
  card.tabIndex = 0;

  const ic = el('span', 'ic');
  ic.append(svg(ICON_ARTIFACT, 20));

  const txt = el('span', 'txt');
  txt.append(el('b', null, ev.title || 'Artifact'));
  const meta = el('span', 'meta');
  meta.append(el('span', 'art-pill', kind), el('small', null, formatBytes(ev.size)));
  txt.append(meta);

  const openBtn = el('button', 'btn tonal art-open sl', 'Open');
  openBtn.type = 'button';
  openBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    openArtifact(ev);
  });

  card.addEventListener('click', () => openArtifact(ev));
  card.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      openArtifact(ev);
    }
  });
  card.append(ic, txt, openBtn);
  return card;
}
