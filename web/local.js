// Preview and download handler for file:// links and inline local images across all web views.
import { h } from './dom.js';
import { view } from './core.js';
import { sheet, showSheet } from './ui.js';

const rawUrl = (path, dl = false) => `api/local?raw=1${dl ? '&download=1' : ''}&path=${encodeURIComponent(path)}`;

function downloadFile(path, name) {
  const a = h('a', { href: rawUrl(path, true), download: name || path.split('/').pop() || 'file' });
  document.body.append(a);
  a.click();
  a.remove();
}

function showTextSheet(info, start, end) {
  const copy = h('button', { class: 'btn local-btn', type: 'button' }, 'Copy path');
  copy.addEventListener('click', () => {
    navigator.clipboard?.writeText(info.path);
    copy.textContent = 'Copied';
    setTimeout(() => { copy.textContent = 'Copy path'; }, 1400);
  });
  const dl = h('a', { class: 'btn local-btn', href: rawUrl(info.path, true), download: info.name }, 'Download');
  const head = h('div', { class: 'local-head' },
    h('div', { class: 'local-title' }, h('div', { class: 'local-name' }, info.name), h('div', { class: 'local-path' }, info.path)),
    h('div', { class: 'local-actions' }, copy, dl));
  const code = h('div', { class: 'local-code' });
  let target = null;
  const lo = start || 0, hi = end >= lo ? end : lo;
  info.lines.forEach((line, idx) => {
    const n = idx + 1;
    const hit = lo > 0 && n >= lo && n <= hi;
    const row = h('div', { class: hit ? 'local-line hl' : 'local-line' }, h('span', { class: 'local-ln' }, String(n)), h('span', { class: 'local-txt' }, line || ' '));
    if (hit && !target) target = row;
    code.append(row);
  });
  const children = [head, code];
  if (info.truncated) children.push(h('p', { class: 'local-note' }, 'Showing the first 512 KB. Use Download for the full file.'));
  sheet.body.replaceChildren(...children);
  showSheet('file');
  if (target) requestAnimationFrame(() => target.scrollIntoView({ block: 'center' }));
}

function showError(path, msg) {
  const box = h('div', { class: 'local-head' }, h('div', { class: 'local-name' }, path.split('/').pop() || 'File'), h('div', { class: 'local-path' }, path));
  sheet.body.replaceChildren(box, h('p', { class: 'local-note' }, msg));
  showSheet('file');
}

async function openLocalFile(path, start = 0, end = 0) {
  if (!path) return;
  let res;
  try { res = await fetch(`api/local?path=${encodeURIComponent(path)}`); }
  catch { return showError(path, 'Could not reach the server.'); }
  if (!res.ok) {
    const msg = (await res.text().catch(() => '')) || `Error ${res.status}`;
    return showError(path, msg);
  }
  const info = await res.json();
  if (info.kind === 'image') {
    const src = rawUrl(info.path);
    return view(src, { full: src, save: rawUrl(info.path, true) });
  }
  if (info.kind === 'text') return showTextSheet(info, start, end);
  downloadFile(info.path, info.name);
}

document.addEventListener('click', (e) => {
  const link = e.target.closest('a.file-link');
  if (link) {
    e.preventDefault();
    openLocalFile(link.dataset.filePath, +(link.dataset.fileStart || 0), +(link.dataset.fileEnd || 0));
    return;
  }
  const pic = e.target.closest('img.local-pic');
  if (pic?.dataset.localPath) {
    e.preventDefault();
    const src = rawUrl(pic.dataset.localPath);
    view(src, { full: src, save: rawUrl(pic.dataset.localPath, true) });
  }
});
