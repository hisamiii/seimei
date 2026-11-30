// Preview and download handler for `file://` links and inline local images across all web views.
import { el, view } from './util.js';
import { sheet, showSheet } from './sheet.js';

const rawUrl = (path, dl = false) => `api/local?raw=1${dl ? '&download=1' : ''}&path=${encodeURIComponent(path)}`;

function downloadFile(path, name) {
  const a = document.createElement('a');
  a.href = rawUrl(path, true);
  a.download = name || path.split('/').pop() || 'file';
  document.body.append(a);
  a.click();
  a.remove();
}

function showTextSheet(info, start, end) {
  const head = el('div', 'local-head');
  const titleBox = el('div', 'local-title');
  titleBox.append(el('div', 'local-name', info.name), el('div', 'local-path', info.path));
  const actions = el('div', 'local-actions');
  const copy = el('button', 'btn local-btn', 'Copy path');
  copy.type = 'button';
  copy.addEventListener('click', () => {
    navigator.clipboard?.writeText(info.path);
    copy.textContent = 'Copied';
    setTimeout(() => { copy.textContent = 'Copy path'; }, 1400);
  });
  const dl = el('a', 'btn local-btn', 'Download');
  dl.href = rawUrl(info.path, true);
  dl.download = info.name;
  actions.append(copy, dl);
  head.append(titleBox, actions);

  const code = el('div', 'local-code');
  let target = null;
  const lo = start || 0;
  const hi = end >= lo ? end : lo;
  info.lines.forEach((line, idx) => {
    const n = idx + 1;
    const hit = lo > 0 && n >= lo && n <= hi;
    const row = el('div', hit ? 'local-line hl' : 'local-line');
    row.append(el('span', 'local-ln', String(n)), el('span', 'local-txt', line || ' '));
    if (hit && !target) target = row;
    code.append(row);
  });
  const children = [head, code];
  if (info.truncated) children.push(el('p', 'local-note', 'Showing the first 512 KB. Use Download for the full file.'));
  sheet.body.replaceChildren(...children);
  showSheet('file');
  if (target) requestAnimationFrame(() => target.scrollIntoView({ block: 'center' }));
}

function showError(path, msg) {
  const box = el('div', 'local-head');
  box.append(el('div', 'local-name', path.split('/').pop() || 'File'), el('div', 'local-path', path));
  sheet.body.replaceChildren(box, el('p', 'local-note', msg));
  showSheet('file');
}

export async function openLocalFile(path, start = 0, end = 0) {
  if (!path) return;
  let res;
  try {
    res = await fetch(`api/local?path=${encodeURIComponent(path)}`);
  } catch {
    return showError(path, 'Could not reach the server.');
  }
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

// One listener handles chat, trajectory, shikigami logs, and side threads.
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
