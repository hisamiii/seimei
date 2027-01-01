// Markdown/math, UI primitives, Chat, Trajectory, Approvals, Composer, Agents, Threads, and Subpages.
import {
  $, h, setKids, button, btn, ibtn, svg, svgEl, onActivate, groupHead, ICON, S, api, post, req, keep, brand,
  hooks, enc, ls, harnessList, harnessOf, relTime, when, fmtTime, dur, formatBytes, fmtUsd, fmtTok,
  reduced, finePointer, passkey, setPresence, harnessClean, harnessCap, harnessMonogram, harnessAccounts,
} from './core.js';
import { reportDictationEdit } from './voice.js';

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ESC[c]);
const SYM = Object.fromEntries((
  'alpha:α beta:β gamma:γ delta:δ epsilon:ε zeta:ζ eta:η theta:θ lambda:λ mu:μ nu:ν xi:ξ pi:π rho:ρ '
  + 'sigma:σ tau:τ phi:φ chi:χ psi:ψ omega:ω Gamma:Γ Delta:Δ Theta:Θ Lambda:Λ Pi:Π Sigma:Σ Phi:Φ Psi:Ψ '
  + 'Omega:Ω infty:∞ partial:∂ nabla:∇ emptyset:∅ pm:± times:× div:÷ cdot:∙ dots:... ldots:... le:≤ '
  + 'leq:≤ ge:≥ geq:≥ ne:≠ neq:≠ approx:≈ equiv:≡ subset:⊂ in:∈ notin:∉ forall:∀ exists:∃ neg:¬ '
  + 'land:∧ lor:∨ to:→ rightarrow:→ leftarrow:← leftrightarrow:↔ Rightarrow:⇒ sum:∑ prod:∏ int:∫ sqrt:√'
).split(' ').map((p) => p.split(':')));

function renderMath(src, display = false) {
  const out = esc(String(src || '').trim()
    .replace(/\\(?:left|right|bigl|bigr)\s*/g, '')
    .replace(/\\frac\{([^{}]+)\}\{([^{}]+)\}/g, '($1)/($2)')
    .replace(/\\sqrt\{([^{}]+)\}/g, '√($1)')
    .replace(/\\text\{([^{}]*)\}/g, '$1')
    .replace(/\\([A-Za-z]+)\b/g, (m, n) => (Object.hasOwn(SYM, n) ? SYM[n] : m))
    .replace(/\\([{}%$&_#])/g, '$1'))
    .replace(/\^\{([^{}]+)\}|\^([A-Za-z0-9])/g, (_, a, b) => `<sup>${a || b}</sup>`)
    .replace(/_\{([^{}]+)\}|_([A-Za-z0-9])/g, (_, a, b) => `<sub>${a || b}</sub>`);
  return display ? `<div class="math-block">${out}</div>` : `<span class="math-i">${out}</span>`;
}
const link = (href, txt) => `<a href="${esc(href)}" target="_blank" rel="noopener noreferrer">${txt}</a>`;
function fileRef(label, raw, isImg) {
  const [body, frag = ''] = raw.split('#');
  let p = body.replace(/^file:\/\//, '');
  try { p = decodeURIComponent(p); } catch {}
  if (isImg && /\.(png|jpe?g|webp|gif)$/i.test(p)) {
    const src = `api/local?raw=1&w=thumb&path=${enc(p)}`;
    return `<img class="pic local-pic" src="${esc(src)}" data-local-path="${esc(p)}"`
      + ` alt="${esc(label)}" loading="lazy">`;
  }
  const m = frag.match(/^L(\d+)(?:-L?(\d+))?$/i);
  const [st, en] = [m ? +m[1] : 0, m ? +(m[2] || m[1]) : 0];
  const shown = st && !/[:#]L?\d/.test(label) ? `${label}:${st}${en > st ? `-${en}` : ''}` : label;
  const rng = st ? ` data-file-start="${st}" data-file-end="${en}"` : '';
  return `<a class="file-link" href="#file" data-file-path="${esc(p)}"${rng} title="${esc(p)}">${esc(shown)}</a>`;
}
export function mdInline(src) {
  const slots = [];
  const put = (html) => `\u0000${slots.push(html) - 1}\u0000`;
  let s = String(src || '').replace(/\u0000/g, '').replace(/`([^`\n]+)`/g, (_, c) => put(`<code>${esc(c)}</code>`));
  s = s.replace(/(?<!\\)\$\$((?:\\\$|[^\n$])+?)(?<!\\)\$\$/g, (_, m) => put(renderMath(m)))
    .replace(/\\\(((?:[^\\\n]|\\[^)\n])+?)\\\)/g, (_, m) => put(renderMath(m)))
    .replace(/(?<![\\$])\$(?!\s)((?:\\\$|[^\n$])+?)(?<![\s\\])\$(?![0-9$])/g, (_, m) => put(renderMath(m)))
    .replace(/!\[([^\]\n]*)\]\((file:\/\/\/[^\s)]+)\)/g, (_, a, u) => put(fileRef(a, u, true)))
    .replace(/\[([^\]\n]+)\]\((file:\/\/\/[^\s)]+)\)/g, (_, t, u) => put(fileRef(t, u, false)))
    .replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, t, u) => put(link(u, esc(t))))
    .replace(/https?:\/\/[^\s<>()]*[^\s<>().,;:!?'"]/g, (u) => put(link(u, esc(u))));
  s = esc(s)
    .replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>')
    .replace(/(^|[^\w*])\*([^*\s](?:[^*\n]*[^*\s])?)\*(?![\w*])/g, '$1<em>$2</em>')
    .replace(/(^|\W)_([^_\n]+)_(?!\w)/g, '$1<em>$2</em>')
    .replace(/~~([^~\n]+)~~/g, '<del>$1</del>');
  const res = (t) => t.replace(/\u0000(\d+)\u0000/g, (_, i) => res(slots[i]));
  return res(s);
}
const FENCE = /^\s*(```|~~~)/;
const ITEM = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
const TSEP = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
const ind = (l) => l.match(/^\s*/)[0].length;
const isTable = (ls, i) => ls[i].includes('|') && i + 1 < ls.length && TSEP.test(ls[i + 1]);
const isMath = (l) => /^\s*(\$\$|\\\[)/.test(l);
const cells = (r) => r.trim().replace(/^\|/, '').replace(/\|$/, '').split(/(?<!\\)\|/).map((c) => mdInline(c.trim()));

function md(src) {
  const ls = String(src || '').replace(/\r\n?/g, '\n').split('\n');
  const out = [];
  let [i, m] = [0, null];
  while (i < ls.length) {
    const l = ls[i];
    if (!l.trim()) i++;
    else if ((m = l.match(FENCE))) {
      const b = [];
      for (i++; i < ls.length && !ls[i].trim().startsWith(m[1]); i++) b.push(ls[i]);
      i++;
      out.push(`<pre><code>${esc(b.join('\n'))}</code></pre>`);
    } else if (isMath(l)) {
      const [t, close, b] = [l.trim(), l.trim().startsWith('$$') ? '$$' : '\\]', []];
      const rest = t.slice(2).trim();
      if (rest.endsWith(close) && rest.length > close.length) {
        b.push(rest.slice(0, -close.length));
        i++;
      } else {
        if (rest) b.push(rest);
        for (i++; i < ls.length; i++) {
          const cur = ls[i].trim();
          if (cur.endsWith(close)) {
            if (cur.length > close.length) b.push(cur.slice(0, -close.length).trim());
            i++;
            break;
          }
          b.push(ls[i]);
        }
      }
      out.push(`<div class="math">${renderMath(b.join('\n'), true)}</div>`);
    } else if ((m = l.match(/^(#{1,6})\s+(.*)$/))) {
      const lv = Math.min(m[1].length + 2, 6);
      out.push(`<h${lv}>${mdInline(m[2])}</h${lv}>`);
      i++;
    } else if (RULE.test(l)) {
      out.push('<hr>');
      i++;
    } else if (l.startsWith('>')) {
      const b = [];
      while (i < ls.length && ls[i].startsWith('>')) b.push(ls[i++].replace(/^>\s?/, ''));
      out.push(`<blockquote>${md(b.join('\n'))}</blockquote>`);
    } else if (isTable(ls, i)) {
      const [head, rows] = [cells(ls[i]), []];
      for (i += 2; i < ls.length && ls[i].includes('|') && ls[i].trim(); i++) rows.push(cells(ls[i]));
      const tr = (cs, t) => `<tr>${cs.map((c) => `<${t}>${c}</${t}>`).join('')}</tr>`;
      out.push(`<div class="table"><table><thead>${tr(head, 'th')}</thead>`
        + `<tbody>${rows.map((r) => tr(r, 'td')).join('')}</tbody></table></div>`);
    } else if (ITEM.test(l)) {
      const [base, tag] = [ind(l), /^\s*\d/.test(l) ? 'ol' : 'ul'];
      const [start, items] = [tag === 'ol' ? parseInt(l.trim(), 10) : 1, []];
      while (i < ls.length) {
        const [cur, im] = [ls[i], ls[i].match(ITEM)];
        if (im && im[1].length === base && (/^\s*\d/.test(cur)) === (tag === 'ol')) items.push([im[3]]);
        else if (!cur.trim()) { if (i + 1 >= ls.length || ind(ls[i + 1]) < base) break; }
        else if (ind(cur) > base && items.length) items[items.length - 1].push(cur.slice(Math.min(ind(cur), base + 4)));
        else break;
        i++;
      }
      const lis = items.map(([hd, ...rs]) => `<li>${mdInline(hd)}${rs.length ? md(rs.join('\n')) : ''}</li>`);
      out.push(`<${tag}${start > 1 ? ` start="${start}"` : ''}>${lis.join('')}</${tag}>`);
    } else {
      const p = [l];
      for (i++; i < ls.length && ls[i].trim() && !FENCE.test(ls[i]) && !isMath(ls[i])
        && !/^#{1,6}\s/.test(ls[i]) && !ls[i].startsWith('>') && !ITEM.test(ls[i])
        && !RULE.test(ls[i]) && !isTable(ls, i); i++) p.push(ls[i]);
      out.push(`<p>${p.map(mdInline).join('<br>')}</p>`);
    }
  }
  return out.join('');
}

const SHAPES = ['cookie9', 'clover4', 'sunny', 'flower'];
const on = (el, map) => Object.entries(map).forEach(
  ([k, fn]) => el.addEventListener(k, fn, k.startsWith('touch') ? { passive: true } : undefined),
);
const copyBtn = (label, getText) => {
  const b = btn('tonal sm', label, async () => {
    try { await navigator.clipboard.writeText(await getText()); b.textContent = 'Copied'; }
    catch { b.textContent = 'Copy failed'; }
    setTimeout(() => (b.textContent = label), 1400);
  });
  return b;
};
export const imgEl = (file, alt = 'Image', cls = 'pic') => {
  const full = `api/files/${enc(file)}`;
  return h(`img${cls ? `.${cls}` : ''}`, {
    src: `${full}?w=thumb`, alt, loading: 'lazy',
    onClick: () => view(`${full}?w=thumb`, { full, save: `${full}?download=1` }),
  });
};
export const fileEl = (id, name, meta = '', ds = {}) => h('a.fchip.sl', {
  href: `api/uploads/${enc(id)}`, download: name || id, dataset: ds,
}, h('span.ic', svg(ICON.doc, 18)), h('span.col.grow', h('b.trunc', name || id),
  meta && h('small.trunc', meta)), meta && svg(ICON.save, 18));

export function wearShape(seed) {
  let n = 0;
  for (const c of String(seed || '0')) n = ((n << 5) - n + c.charCodeAt(0)) | 0;
  return `var(--shape-${SHAPES[Math.abs(n) % 4]})`;
}
function flash(el) {
  if (!el) return;
  el.classList.remove('flash');
  void el.offsetWidth;
  el.classList.add('flash');
  setTimeout(() => el.classList.remove('flash'), 1200);
}
function bindLongPress(el, fn, sel = null) {
  const hit = (t) => (sel ? t.closest?.(sel) : el);
  let t = 0;
  const clr = () => clearTimeout(t);
  on(el, {
    contextmenu: (e) => { const x = hit(e.target); if (x && finePointer()) (e.preventDefault(), fn(x)); },
    touchstart: (e) => { const x = hit(e.target); if (x) t = setTimeout(() => (navigator.vibrate?.(15), fn(x)), 500); },
    touchend: clr, touchmove: clr, touchcancel: clr,
  });
}

export function overlay({ wrap, panel, stateKey, animOut, onClosed }) {
  let [open, closing] = [false, false];
  const finishClose = () => {
    closing = open = false;
    wrap.classList.remove('closing');
    wrap.hidden = true;
    onClosed?.();
  };
  const close = (h0 = false) => {
    if (!open || closing) return;
    if (!h0 && stateKey && history.state?.[stateKey]) return history.back();
    if (reduced() || !animOut) return finishClose();
    closing = true;
    wrap.classList.add('closing');
    setTimeout(() => closing && finishClose(), 260);
  };
  panel?.addEventListener('animationend', () => closing && finishClose());
  return {
    isOpen: () => open && !closing, close, finishClose,
    open() {
      closing = false;
      open = true;
      wrap.classList.remove('closing');
      wrap.hidden = false;
      if (stateKey && !history.state?.[stateKey]) history.pushState({ [stateKey]: true }, '');
    },
    pop: () => (open && !(stateKey && history.state?.[stateKey]) ? (close(true), true) : false),
  };
}

const [shPanel, shBody] = [$('sheet'), $('sheet-body')];
const sh = { focus: null, scroll: false, y: null };
export const sheet = { view: '', body: shBody, beforeClose: null };
const sheetOv = overlay({
  wrap: $('sheet-wrap'), panel: shPanel, stateKey: 'sheet', animOut: true,
  onClosed() {
    Object.assign(sheet, { view: '', beforeClose: null });
    shBody.classList.remove('scroll');
    shBody.replaceChildren();
    sh.focus?.focus?.({ preventScroll: true });
    sh.focus = null;
  },
});
export const sheetOpen = () => sheetOv.isOpen();
export function showSheet(view, { scroll = false } = {}) {
  if (!sheetOpen()) sh.focus = document.activeElement;
  Object.assign(sheet, { view, beforeClose: null });
  sh.scroll = scroll;
  shBody.classList.toggle('scroll', scroll);
  const heading = shBody.querySelector('.sheet-title');
  if (heading) {
    heading.id = 'sheet-title';
    shPanel.setAttribute('aria-labelledby', 'sheet-title');
    shPanel.removeAttribute('aria-label');
  } else {
    shPanel.removeAttribute('aria-labelledby');
    shPanel.setAttribute('aria-label',
      shBody.querySelector('.sheet-sub')?.textContent?.trim() || sheet.view || 'Details');
  }
  sheetOv.open();
  shPanel.setAttribute('tabindex', '-1');
  requestAnimationFrame(() => (shBody.querySelector(
    'input:not([hidden]),textarea:not([hidden]),button:not([disabled])',
  ) || shPanel).focus({ preventScroll: true }));
}
export async function closeSheet(fromHist = false) {
  if (!sheetOpen()) return;
  if (sheet.beforeClose && !(await sheet.beforeClose())) {
    if (fromHist && !history.state?.sheet) history.pushState({ sheet: true }, '');
    return;
  }
  sheet.beforeClose = null;
  sheetOv.close(fromHist);
}
export const sheetPop = () => (!sheetOpen() || history.state?.sheet ? false : (closeSheet(true), true));

$('scrim').onclick = () => closeSheet();
setKids($('sheet-close'), svg(ICON.close, 20));
$('sheet-close').onclick = () => closeSheet();
on(shPanel, {
  keydown(e) {
    if (e.key !== 'Tab' || !sheetOpen()) return;
    const els = [...shPanel.querySelectorAll('a[href],button,input,textarea,select')]
      .filter((el) => !el.disabled && el.offsetParent !== null);
    if (!els.length || document.activeElement !== els[e.shiftKey ? 0 : els.length - 1]) return;
    e.preventDefault();
    els[e.shiftKey ? els.length - 1 : 0].focus();
  },
  touchstart: (e) => !matchMedia('(min-width: 720px)').matches && e.touches.length === 1
    && (!sh.scroll || shBody.scrollTop <= 0) && (sh.y = e.touches[0].clientY),
  touchmove: (e) => sh.y != null && (
    shPanel.style.transform = Math.max(0, e.touches[0].clientY - sh.y)
      ? `translateY(${Math.max(0, e.touches[0].clientY - sh.y)}px)` : ''),
  touchend(e) {
    if (sh.y == null) return;
    const dy = e.changedTouches[0].clientY - sh.y;
    sh.y = null;
    shPanel.style.transform = '';
    if (dy > 72) closeSheet();
  },
});

export function segmented({ values, value, onChange, labelOf = (v) => v, ariaLabel = '', cls = 'seg' }) {
  let cur = value;
  const wrap = h(`div.${cls}`, { role: 'radiogroup', 'aria-label': ariaLabel || undefined });
  const sync = () => btns.forEach((b, i) => (b.classList.toggle('on', values[i] === cur),
    b.setAttribute('aria-checked', String(values[i] === cur))));
  const btns = values.map((v) => button(`sl${v === cur ? ' on' : ''}`, {
    role: 'radio', 'aria-checked': String(v === cur), onClick: () => v !== cur && ((cur = v), sync(), onChange(v)),
  }, labelOf(v)));
  wrap.append(...btns);
  wrap.setValue = (v) => ((cur = v), sync());
  return wrap;
}
export function sheetMenu(title, items) {
  setKids(shBody, title && h('div.sheet-sub', title),
    h('div.grp', items.map((it) => button(`mopt sl${it.danger ? ' danger' : ''}`, {
      onClick: () => (closeSheet(), it.onClick()),
    }, it.icon && svg(it.icon, 22), h('span', it.label, it.sub && h('small', it.sub))))));
  showSheet('menu');
}
function sheetSeg({ title, sub, values, value, labelOf = (v) => v, onPick }) {
  setKids(shBody, h('h2.sheet-title', title), sub && h('p.sheet-sub', sub), segmented({
    values, value, labelOf, ariaLabel: title, onChange: (v) => (closeSheet(), onPick(v)),
  }));
  showSheet('seg');
}
export const archRow = (sub, onClick) => button('archrow sl', { onClick },
  h('span.tile.done', svg(ICON.arch, 20)), h('span.tx', h('b', 'Archived'), h('span', sub)), svg(ICON.chev, 20));
export function m3Switch(checked, onChange, ariaLabel = '') {
  const inp = h('input', {
    type: 'checkbox', checked, role: 'switch', 'aria-label': ariaLabel || undefined,
    onChange: () => onChange(inp.checked),
  });
  return h('label.m3sw', inp, h('span.m3sw-track', h('span.m3sw-thumb')));
}
export const ring = (pct = 0, size = 24) => svgEl('svg', {
  class: 'ring-ico', width: size, height: size, viewBox: '0 0 24 24', 'aria-hidden': 'true',
}, svgEl('circle', { class: 't', cx: 12, cy: 12, r: 8.5 }), svgEl('circle', {
  class: 'f', cx: 12, cy: 12, r: 8.5, pathLength: 100,
  'stroke-dasharray': `${Math.max(0, Math.min(100, Number(pct || 0))).toFixed(2)} 100`,
}));
export const emptyCard = (icon, title, sub = '') => h('div.empty',
  icon && h('span.empty-ic', svg(icon, 26)), h('b', title), sub && h('span', sub));

export const ask = ({ title, body = '', ok = 'Confirm', cancel = 'Cancel', danger = false }) => new Promise((res) => {
  let done = false;
  const fin = (v) => !done && ((done = true), dlg.close(), dlg.remove(), res(v));
  const dlg = h('dialog.dlg', h('h3', title), body && h('p', body),
    h('div.dlg-acts.row', btn('text', cancel, () => fin(false)),
      btn(`text${danger ? ' danger' : ''}`, ok, () => fin(true))));
  dlg.oncancel = (e) => (e.preventDefault(), fin(false));
  dlg.onclick = (e) => e.target === dlg && fin(false);
  document.body.append(dlg);
  dlg.showModal();
});

const snackEl = $('snack');
let snackT = 0;
export function snack(text, { action, onAction, ms = 4000 } = {}) {
  clearTimeout(snackT);
  setKids(snackEl, h('span', text), action && button('sl', {
    onClick: () => ((snackEl.hidden = true), clearTimeout(snackT), onAction?.()),
  }, action));
  snackEl.hidden = false;
  snackT = setTimeout(() => (snackEl.hidden = true), action ? Math.max(ms, 6000) : ms);
}

const [viewer, vImg, vSave, vClose] = ['viewer', 'viewer-img', 'viewer-save', 'viewer-close'].map($);
setKids(vSave, svg(ICON.save, 20));
setKids(vClose, svg(ICON.close, 20));
const vst = { s: 1, x: 0, y: 0, drag: null, pinch: null };
const BLANK_IMG = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==';
const viewOv = overlay({ wrap: viewer, stateKey: 'viewer', onClosed: () => { vImg.src = BLANK_IMG; } });
const zoom = () => {
  if (vst.s <= 1.02) Object.assign(vst, { s: 1, x: 0, y: 0 });
  vImg.style.transform = `translate(${vst.x}px,${vst.y}px) scale(${vst.s})`;
};
export const viewing = () => viewOv.isOpen();
export const closeView = (h0) => viewOv.close(h0);
export const viewPop = () => viewOv.pop();
function view(src, { full, save } = {}) {
  Object.assign(vst, { s: 1, x: 0, y: 0 });
  zoom();
  vImg.src = src;
  if (full && full !== src) Object.assign(new Image(), { onload: () => viewing() && (vImg.src = full), src: full });
  vSave.href = save || full || src;
  viewOv.open();
  vClose.focus({ preventScroll: true });
}
const [vEv, pdist] = [
  { click: (e) => e.target === viewer && vst.s <= 1.02 && closeView() },
  (e) => Math.hypot(e.touches[0].clientX - e.touches[1].clientX, e.touches[0].clientY - e.touches[1].clientY),
];
vClose.onclick = () => closeView();
vImg.ondblclick = () => ((vst.s = vst.s > 1.5 ? 1 : 2.5), zoom());
on(viewer, {
  ...vEv,
  pointerdown: (e) => e.target === vImg && vst.s > 1.02 && (vst.drag = { x: e.clientX - vst.x, y: e.clientY - vst.y }),
  pointermove: (e) => vst.drag && (
    Object.assign(vst, { x: e.clientX - vst.drag.x, y: e.clientY - vst.drag.y }), zoom()),
  pointerup: () => (vst.drag = null),
  touchstart: (e) => e.touches.length === 2 && (vst.pinch = { d: pdist(e), s: vst.s }),
  touchmove: (e) => e.touches.length === 2 && vst.pinch
    && ((vst.s = Math.max(1, Math.min(8, (vst.pinch.s * pdist(e)) / vst.pinch.d))), zoom()),
  touchend: () => (vst.pinch = null),
});
viewer.addEventListener('wheel', (e) => viewing() && (e.preventDefault(),
  (vst.s = Math.max(1, Math.min(8, vst.s * (e.deltaY < 0 ? 1.18 : 0.85)))), zoom()), { passive: false });

const artId = (ev) => String(ev.artifact || String(ev.url || '').split('/').pop() || '');
const artUrl = (ev) => (artId(ev) ? `api/artifacts/${enc(artId(ev))}` : '');
const ast = { ov: null, title: null, pill: null, dl: null, stage: null, frame: null, active: null };
const dropArt = () => ast.frame && ((ast.frame.src = 'about:blank'), ast.frame.remove(), (ast.frame = null));
const mountArt = () => ast.active && ast.stage && !document.hidden && (dropArt(),
  ast.stage.replaceChildren(ast.frame = h('iframe.art-frame', {
    sandbox: 'allow-scripts', referrerpolicy: 'no-referrer', title: ast.active.title, src: artUrl(ast.active),
  })));
export const artifactOpen = () => !!ast.ov?.isOpen();
export const closeArtifact = (h0) => ast.ov?.close(h0);
export const artifactPop = () => !!ast.ov?.pop();
function openArtifact(ev) {
  const url = artUrl(ev);
  if (!url) return;
  if (!ast.ov) {
    Object.assign(ast, {
      title: h('h2.trunc'), pill: h('span.tag'), dl: h('a.btn.tonal.sm.sl', 'Download'), stage: h('div.art-stage'),
    });
    const modal = h('div.art-modal', { hidden: true, role: 'dialog', 'aria-modal': 'true' },
      button('scrim', { 'aria-label': 'Close', onClick: () => closeArtifact() }),
      h('section.art-panel.col', h('header.art-head.row.between', h('div.row', ast.title, ast.pill),
        h('div.row', copyBtn('Copy', () => fetch(artUrl(ast.active)).then((r) => r.text())), ast.dl,
          ibtn('', ICON.close, 'Close', () => closeArtifact()))), ast.stage));
    document.body.append(modal);
    ast.ov = overlay({ wrap: modal, stateKey: 'artifact', onClosed: () => (dropArt(), (ast.active = null)) });
  }
  const kind = ev.kind === 'svg' ? 'svg' : 'html';
  const raw = String(ev.title || 'artifact').trim().replace(/[^a-zA-Z0-9._ -]+/g, '_') || 'artifact';
  ast.active = { artifact: artId(ev), title: ev.title || 'Artifact', kind };
  ast.title.textContent = ast.active.title;
  ast.pill.textContent = kind.toUpperCase();
  ast.dl.href = `${url}?download=1&name=${enc(ast.active.title)}`;
  ast.dl.download = raw.toLowerCase().endsWith(`.${kind}`) ? raw : `${raw}.${kind}`;
  ast.ov.open();
  mountArt();
}
document.addEventListener('visibilitychange', () => (document.hidden
  ? dropArt() : ast.active && artifactOpen() && !ast.frame && mountArt()));
const artifactCard = (ev) => h('div.fchip.sl', {
  role: 'button', tabIndex: 0, onClick: () => openArtifact(ev), onKeydown: onActivate(() => openArtifact(ev)),
}, h('span.ic', svg(ICON.artifact, 20)),
h('span.col.grow', h('b.trunc', ev.title || 'Artifact'),
  h('span.row', h('span.tag', ev.kind === 'svg' ? 'SVG' : 'HTML'), h('small', formatBytes(ev.size)))),
btn('tonal sm', 'Open', (e) => (e.stopPropagation(), openArtifact(ev))));

const localUrl = (p, dl = false) => `api/local?raw=1${dl ? '&download=1' : ''}&path=${enc(p)}`;
async function openLocalFile(path, start = 0, end = 0) {
  if (!path) return;
  const leaf = path.split('/').pop() || 'file';
  const err = (m) => (setKids(shBody, h('h2.sheet-title', leaf), h('p', m)), showSheet('file'));
  const res = await fetch(`api/local?path=${enc(path)}`).catch(() => null);
  if (!res) return err("Couldn't reach the server.");
  if (!res.ok) return err((await res.text().catch(() => '')) || `Couldn't open file (${res.status})`);
  const info = await res.json();
  const [u, dl] = [localUrl(info.path), localUrl(info.path, true)];
  if (info.kind === 'image') return view(u, { full: u, save: dl });
  if (info.kind !== 'text') return h('a', { href: dl, download: info.name || leaf }).click();
  let target = null;
  const [lo, hi] = [start || 0, Math.max(start || 0, end || 0)];
  const code = h('div.local-code', (info.lines || []).map((line, i) => {
    const hit = lo > 0 && i + 1 >= lo && i + 1 <= hi;
    const row = h(`div.local-line.row${hit ? '.hl' : ''}`, h('span.local-ln', String(i + 1)), h('span', line || ' '));
    return (hit && !target && (target = row), row);
  }));
  setKids(shBody, h('div.row.between.wrap',
    h('div', h('h2.sheet-title', info.name), h('div.sheet-sub', info.path)),
    h('div.row', copyBtn('Copy path', () => info.path),
      h('a.btn.tonal.sm.sl', { href: dl, download: info.name }, 'Download'))),
  code, info.truncated && h('p.sheet-sub', 'Showing first 512 KB. Use Download for full file.'));
  showSheet('file', { scroll: true });
  if (target) requestAnimationFrame(() => target.scrollIntoView({ block: 'center' }));
}
document.addEventListener('click', (e) => {
  const link = e.target.closest('a.file-link');
  if (link) {
    e.preventDefault();
    return openLocalFile(link.dataset.filePath, +(link.dataset.fileStart || 0), +(link.dataset.fileEnd || 0));
  }
  const pic = e.target.closest('img.local-pic');
  if (pic?.dataset.localPath) {
    e.preventDefault();
    const u = localUrl(pic.dataset.localPath);
    view(u, { full: u, save: localUrl(pic.dataset.localPath, true) });
  }
});

export function createArchiveView({ stateKey, title, placeholder, fetchItems, renderItems, onExit }) {
  const st = { open: false, q: '', items: [], loading: false, error: false };
  const [body, sIn] = [h('div'), h('input', {
    type: 'search', placeholder, 'aria-label': placeholder, onInput: () => ((st.q = sIn.value), draw()),
  })];
  const close = (h0 = false) => st.open && ((st.open = false),
    (!h0 && history.state?.[stateKey] && history.back()), onExit());
  const root = h('div', h('div.arch-bar', ibtn('', ICON.back, 'Back', () => close()), h('h2', title)),
    h('div.asearch', svg(ICON.search, 18), sIn), body);
  const draw = () => {
    if (st.loading) return setKids(body, h('div.empty', h('span.loader', h('i')), h('span', 'Loading...')));
    if (st.error) return setKids(body, emptyCard(ICON.alert, "Couldn't load", 'Check your connection and try again.'));
    const q = st.q.trim().toLowerCase();
    renderItems(body, q ? st.items.filter((it) => it._search?.includes(q)) : st.items, st.q);
  };
  const load = async () => {
    try { st.items = await fetchItems(); st.error = false; } catch { st.items = []; st.error = true; }
    st.loading = false;
    draw();
  };
  return {
    root, isOpen: () => st.open, close,
    open: () => (Object.assign(st, { open: true, loading: true, error: false, q: '' }), (sIn.value = ''),
      (!history.state?.[stateKey] && history.pushState({ [stateKey]: true }, '')), draw(), load()),
    pop: () => (st.open && !history.state?.[stateKey] ? (close(true), true) : false),
    refresh: () => st.open && load(),
  };
}

const TOOL_IC = [['bash', ICON.bash], ['shell', ICON.bash], ['read', ICON.doc], ['edit', ICON.edit],
  ['write', ICON.edit], ['web', ICON.web], ['search', ICON.search]];
const toolIcon = (n = '') => TOOL_IC.find(([k]) => String(n).toLowerCase().includes(k))?.[1] || ICON.tool;
const wcard = (cls, ds, badge, title, sub, trail, ...rest) => h(`section.wcard.${cls}.replyable`, { dataset: ds },
  h('div.head', badge, h('div.tx', title,
    sub && h('span.sub', typeof sub === 'string' ? { html: mdInline(sub) } : sub)), trail), ...rest);
const quoteChip = (txt, onClick) => button('re sl', { onClick }, svg(ICON.reply, 13), h('span.trunc', txt));
const mdEl = (t) => h('div.md', { html: md(t || '') });
const postSnack = (url, msg, close = false) => () => post(url)
  .then(() => (snack(msg), close && closeSheet())).catch(() => snack("Couldn't do that"));
const shFoot = (...bs) => h('div.sheet-foot.wide.row.wrap', ...bs);
const listItem = (title, { sub = '', trail = null, onClick = null, mono = false, cls = '', after = '' } = {}) => {
  const node = h(onClick ? 'button' : 'div', {
    class: `mopt listitem${onClick ? ' sl' : ''}${cls ? ` ${cls}` : ''}`,
    ...(onClick && after ? { 'aria-label': after } : {}),
    ...(onClick ? { onClick } : {}),
  }, h('span.col.grow.listtext', h('span.li-title', title),
    sub && (mono ? h('span.li-sub.mono', String(sub)) : h('span.li-sub', { html: mdInline(String(sub)) }))), trail);
  return node;
};
const OPTION_LBL = { plan: 'Plan', default: 'Ask', acceptEdits: 'Accept edits', bypassPermissions: 'Bypass' };
const modeLabel = (v) => OPTION_LBL[v] || v || 'Ask';

export const navCallbacks = { openLane: null };

function createRun(compact = false) {
  const s = {
    tools: 0, thoughts: 0, hops: 0, done: 0, failed: 0, started: 0,
    open: false, err: false, firstId: 0, lastId: 0,
  };
  const [calls, body, lbl] = [new Map(), h('div.col'), h('span')];
  const drawer = h('div.calls.col', { hidden: true }, body, compact && btn('text sm', 'Trajectory', (e) => {
    e.stopPropagation();
    s.firstId ? goToEvent(s.firstId, 't') : navCallbacks.openLane?.('t');
  }));
  const toggle = button('runpill sl', {
    'aria-expanded': 'false',
    onClick: () => (toggle.setAttribute('aria-expanded', String(s.open = !s.open)), (drawer.hidden = !s.open)),
  }, svg(ICON.tool, 15), lbl, svg(ICON.chev, 14));
  const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
  const label = () => {
    const parts = [];
    if (s.done) parts.push(`${count(s.done, 'agent', 'agents')} finished`);
    if (s.failed) parts.push(`${count(s.failed, 'agent', 'agents')} failed`);
    if (!s.done && !s.failed && s.started) parts.push(`${count(s.started, 'agent', 'agents')} started`);
    if (s.tools) parts.push(count(s.tools, 'tool', 'tools'));
    if (s.hops) parts.push(count(s.hops, 'handoff', 'handoffs'));
    if (!parts.length && s.thoughts) parts.push(count(s.thoughts, 'thought', 'thoughts'));
    return parts.join(', ') || 'Activity';
  };
  return {
    el: h('div.col.run', toggle, drawer),
    feed(ev) {
      if (!s.firstId && ev.id) s.firstId = ev.id;
      if (ev.id) s.lastId = ev.id;
      const t = ev.type;
      if (t === 'tool') {
        s.tools++;
        const out = h('pre.out', { hidden: true });
        const det = h('div.col', { hidden: true }, ev.command && h('pre.out', `$ ${ev.command}`), out);
        const row = h('div.col', button('call sl', { onClick: () => (det.hidden = !det.hidden) },
          svg(toolIcon(ev.name), 15), h('b', ev.name || 'tool'), h('span.trunc', ev.summary || '')), det);
        if (ev.tool_id) calls.set(ev.tool_id, { row, out });
        body.append(row);
      } else if (t === 'tool_result') {
        const c = ev.tool_id && calls.get(ev.tool_id);
        if (ev.error) s.err = true;
        if (c) {
          c.row.firstElementChild.classList.toggle('err', !!ev.error);
          if (ev.text) Object.assign(c.out, { textContent: ev.text, hidden: false });
        }
      } else if (t === 'update' || t === 'reasoning') {
        s.thoughts++;
        body.append(h('div.run-thought.row', svg(ICON.think, 14), mdEl(ev.text)));
      } else if (t === 'worker') {
        if (ev.event === 'done') s.done++;
        else if (ev.event === 'failed') s.failed++;
        else if (ev.event === 'summoned') s.started++;
        if (ev.event === 'failed') s.err = true;
        const n = ev.name || ev.worker || 'agent';
        body.append(h('div.col.run-worker',
          button(`call sl${ev.event === 'failed' ? ' err' : ''}`, {
            onClick: () => ev.worker && openWorker(ev.worker),
          }, svg(ICON.agents, 15), h('b', n), h('span', stLbl(ev.event) || ev.event || '')),
          ev.text && ev.event !== 'summoned' && h('div.run-note.md', { html: md(ev.text) })));
      } else if (t === 'peer_message' || t === 'channel_message') {
        s.hops++;
        body.append(hopCard(ev));
      }
      lbl.textContent = label();
      toggle.classList.toggle('err', s.err);
    },
  };
}

function hopCard(ev) {
  const to = ev.channel ? `#${ev.channel}` : (ev.to_name || ev.to_worker || '');
  const meta = [ev.hop && ev.cap && `${ev.hop}/${ev.cap}`, ev.rotated && 'rotated',
    Array.isArray(ev.recipients) && ev.recipients.join(', ')].filter(Boolean).join(', ');
  const det = h('div.hop-body.md', { hidden: true, html: md(ev.text || '') });
  const chip = button('hop-chip sl', {
    'aria-expanded': 'false',
    onClick: () => {
      const open = (det.hidden = !det.hidden, !det.hidden);
      chip.setAttribute('aria-expanded', String(open));
    },
  },
  svg(ev.channel ? ICON.channel : ICON.open, 16),
  button('sl', { onClick: (e) => (e.stopPropagation(), ev.from_worker && openWorker(ev.from_worker)) },
    h('b', ev.from_name || ev.from_worker || 'agent')),
  h('span', '->'), h('b', to), meta && h('span.tag', meta), svg(ICON.down, 16));
  return h('div.hop', chip, det);
}

const OUTCOME = { expired: 'Timed out (denied)', cancelled: 'Cancelled', restart: 'Server restarted' };
const outcomeText = (ev) => (ev.outcome === 'approved' ? (ev.chosen ? `Allowed (${ev.chosen})` : 'Allowed')
  : ev.outcome === 'denied' ? (ev.note ? `Denied: "${ev.note}"` : 'Denied')
    : (OUTCOME[ev.outcome] || ev.note || ev.outcome || 'Settled'));
const NO_AF = {
  autocomplete: 'new-password', 'data-1p-ignore': 'true', 'data-lpignore': 'true',
  'data-bwignore': 'true', 'data-form-type': 'other',
};
const ACT_IC = { secret: ICON.key, edit: ICON.lock, plan: ICON.plan, question: ICON.ask, command: ICON.bash };

function renderApproval(ev, reg) {
  const { aid, action: act = 'command' } = ev;
  const body = !ev.detail ? null
    : act === 'edit' ? h('pre.out', String(ev.detail).split('\n')
      .map((l) => h('span', { class: l[0] === '+' ? 'add' : l[0] === '-' ? 'del' : '' }, `${l}\n`)))
      : act === 'plan' || act === 'question' ? mdEl(ev.detail) : h('pre.out', ev.detail);
  const foot = h('div.col');
  const who = [ev.who || brand(), ev.subagent].filter(Boolean).join(' / ');
  const title = act === 'secret' ? (ev.target || 'Secret requested') : `${who} wants to ${ev.target || act}`;
  const card = wcard(`approval.${act}`, { aid, id: ev.id || '' },
    h('span.badge', svg(ACT_IC[act] || ICON.lock, 20)), h('b', title), ev.sub, null, body, foot);
  const settle = (d) => (card.classList.add('settled'), setKids(foot, h('span.settled-txt', outcomeText(d))));
  const decide = async (decision, extra = {}) => {
    const bs = [...foot.querySelectorAll('button')];
    bs.forEach((b) => (b.disabled = true));
    try {
      await post(`api/approvals/${enc(aid)}`, { decision, ...extra });
      settle({ outcome: decision === 'approve' ? 'approved' : 'denied', chosen: extra.option, note: extra.note });
    } catch (e) {
      if (e.status === 409) return settle({ outcome: 'cancelled', note: 'Already answered' });
      bs.forEach((b) => (b.disabled = false));
      snack(e.message || "Couldn't send", { action: 'Retry', onAction: () => decide(decision, extra) });
    }
  };
  if (act === 'secret') {
    const sc = ev.secret || {};
    const inp = h(`${sc.multiline ? 'textarea' : 'input'}.sfield`, {
      ...NO_AF, placeholder: sc.label || 'Secret value', ...(sc.multiline ? { rows: 4 } : { type: 'password' }),
    });
    const give = async () => {
      if (!inp.value) return;
      inp.disabled = true;
      try {
        await post(`api/approvals/${enc(aid)}/secret`, { value: inp.value });
        inp.value = '';
        settle({ outcome: 'approved', note: sc.name ? `Saved as ${sc.name}` : 'Saved' });
      } catch (e) { (inp.disabled = false, snack(e.message || "Couldn't save secret")); }
    };
    if (!sc.multiline) inp.onkeydown = (e) => e.key === 'Enter' && (e.preventDefault(), give());
    setKids(foot, sc.reason && h('span.sub', { html: mdInline(sc.reason) }),
      sc.replaces && h('p.sec-warn', `Replaces ${sc.name || 'existing secret'}`), inp,
      h('div.foot', btn('tonal morph', 'Refuse', () => decide('deny', { note: 'Refused' })),
        btn('filled morph', 'Give', give)));
  } else {
    const noteIn = h('textarea.sfield', { rows: 2, placeholder: 'Add a note or answer...' });
    const nLbl = { question: 'Answer', plan: 'Keep planning' }[act] || 'Deny with note';
    const noteWrap = h('div.col', { hidden: true }, noteIn, btn('filled sm', nLbl,
      () => decide(act === 'question' ? 'approve' : 'deny', { note: noteIn.value.trim() })));
    const opts = (ev.options || []).filter((o) => o.id !== 'once' && o.id !== 'deny' && o.kind !== 'deny')
      .map((o) => button('choice sl', {
        title: o.where || o.rule || '', onClick: () => decide('approve', { option: o.id }),
      }, o.label || o.id));
    setKids(foot, opts.length > 0 && h('div.choices', ...opts), h('div.foot',
      button('btn icon sl', {
        'aria-label': 'Add note', onClick: () => (!(noteWrap.hidden = !noteWrap.hidden) && noteIn.focus()),
      }, svg(ICON.edit, 18)),
      btn('tonal morph', act === 'question' ? 'Skip' : 'Deny', () => decide('deny')),
      button('btn filled sl morph', { onClick: () => decide('approve') },
        svg(ICON.check, 18), act === 'plan' ? 'Approve' : 'Allow')), noteWrap);
  }
  reg?.set(aid, { card, settle });
  return card;
}

function renderEvent(ev, { approvals, onReply, onQuoteClick, showTrajReply = false } = {}) {
  const [t, ds] = [ev.type, { id: ev.id || '' }];
  if (t === 'user') {
    const [imgs, files] = [ev.images || [], ev.files || ev.attachments || []];
    const att = (imgs.length || files.length) ? h('div.row.wrap',
      ...imgs.map((im) => imgEl(typeof im === 'string' ? im : im.file || im.name, 'attachment')),
      ...files.map((f) => fileEl(typeof f === 'string' ? f : f.id || f.file,
        typeof f === 'string' ? f : f.name || f.file || 'file'))) : null;
    return h('article.msg.user', { dataset: { ...ds, cid: ev.cid || '' } },
      ev.quote && quoteChip(ev.quote, () => ev.quote_id && onQuoteClick?.(ev.quote_id, ev.quote_lane)),
      att, ev.text && mdEl(ev.text), !!ev.t && h('time.time', fmtTime(ev.t)));
  }
  if (t === 'assistant') {
    return h('article.msg.assistant.replyable', {
      dataset: { ...ds, text: (ev.text || '').slice(0, 160), kind: 'assistant' },
    }, ev.re_text && quoteChip(ev.re_text, () => ev.re && onQuoteClick?.(ev.re)), mdEl(ev.text),
    onReply && button('rbtn sl', {
      'aria-label': 'Reply', onClick: (e) => (e.stopPropagation(), onReply(ev, showTrajReply)),
    }, svg(ICON.reply, 16)), !!ev.t && h('time.time', fmtTime(ev.t)));
  }
  if (t === 'approval') return renderApproval(ev, approvals);
  if (t === 'worker' && ev.event === 'asking') {
    const id = ev.worker;
    const card = wcard('asking', { ...ds, worker: id || '' },
      h('span.badge', { style: { '--me': wearShape(ev.name || id) } }, svg(ICON.ask, 20)),
      h('b', ev.name || id || 'Agent'), null, null, mdEl(ev.text || 'Needs your input'),
      h('div.foot', btn('filled morph', 'Answer', () => openWorker(id, { focus: true }))));
    return card;
  }
  if (t === 'worker' && ev.event === 'cohort_settled' && ev.text) {
    return wcard('done', { ...ds, cohort: ev.cohort || '' },
      h('span.badge', svg(ICON.agents, 20)),
      h('b', `Cohort ${ev.cohort || ''}`),
      `${ev.done || 0}/${ev.total || 0} done${ev.failed ? `, ${ev.failed} failed` : ''}`,
      null, mdEl(ev.text));
  }
  if (t === 'worker' && ev.event === 'done' && ev.text) {
    return wcard('done', { ...ds, worker: ev.worker || '', text: ev.text.slice(0, 160) },
      h('span.badge', svg(ICON.check, 20)),
      button('sl', { onClick: () => ev.worker && openWorker(ev.worker) }, h('b', ev.name || ev.worker)),
      'Done', null, mdEl(ev.text));
  }
  if (t === 'system' && ev.kind === 'workspace_archive' && ev.text) {
    return wcard('done', { ...ds, workspace: ev.workspace_id || '' },
      h('span.badge', svg(ICON.thread, 20)),
      button('sl', { onClick: () => ev.workspace_id && openThread(ev.workspace_id) },
        h('b', ev.workspace_name || 'Project')),
      'Archived', null, mdEl(ev.text));
  }
  const simple = {
    image: () => h('figure.col', { dataset: ds }, imgEl(ev.file, ev.caption || 'image'),
      ev.caption && h('figcaption', ev.caption)),
    file: () => fileEl(ev.file, ev.name || ev.file, [formatBytes(ev.size), ev.caption].filter(Boolean).join(', '), ds),
    artifact: () => h('div', { dataset: ds }, artifactCard(ev)),
    system: () => h(`div.sys${ev.level ? `.${ev.level}` : ''}`, { dataset: ds },
      h('span', { html: mdInline(ev.text || '') })),
    rate_limit: () => h('div.sys.warn', { dataset: ds },
      `${ev.window || 'Quota'} ${Math.round((ev.utilization || 0) * 100)}% (${ev.status || 'limited'})`),
    peer_message: () => hopCard(ev),
    channel_message: () => hopCard(ev),
    offer: () => button('offerpill tonal sl', { dataset: ds, onClick: () => openDraftThread(ev.re) },
      svg(ICON.thread, 15), 'Ask on the side'),
  };
  return simple[t]?.() || null;
}

async function uploadFile(file) {
  if (file.size > 50 * 1024 * 1024) throw new Error(`${file.name} exceeds 50 MB`);
  const r = await req(`api/upload?name=${enc(file.name)}`, {
    method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: file,
  });
  if (!r.ok) throw new Error(`Upload failed (${r.status})`);
  return r.json();
}
async function resizeImage(file) {
  let url;
  if (file.type === 'image/gif' && file.size <= 5 * 1024 * 1024) {
    url = await new Promise((res, rej) => Object.assign(new FileReader(), { onload: (e) => res(e.target.result),
      onerror: rej }).readAsDataURL(file));
  } else {
    const bmp = await createImageBitmap(file);
    const sc = Math.min(1, 1568 / Math.max(bmp.width, bmp.height));
    const cv = Object.assign(document.createElement('canvas'), {
      width: Math.round(bmp.width * sc), height: Math.round(bmp.height * sc),
    });
    cv.getContext('2d').drawImage(bmp, 0, 0, cv.width, cv.height);
    bmp.close?.();
    url = cv.toDataURL('image/jpeg', 0.85);
  }
  return { name: file.name, data: String(url).split(',')[1], preview: url };
}

function wireComposer({ form, input, fileInput, attBar, sendBtn, stopBtn, allowImages, isBusy, onInput, onSubmit }) {
  let [images, files] = [[], []];
  const sync = () => {
    const has = !!input.value.trim() || images.length > 0 || files.length > 0;
    const stop = !!isBusy() && !has;
    stopBtn.hidden = !stop;
    sendBtn.hidden = stop;
    sendBtn.disabled = !has;
  };
  const resize = () => (
    (input.style.height = 'auto'),
    (input.style.height = `${Math.min(168, input.scrollHeight)}px`),
    sync()
  );
  const rm = (a, i) => button('att-x', { 'aria-label': 'Remove', onClick: () => (a.splice(i, 1), drawAtt()) },
    svg(ICON.close, 12));
  const drawAtt = () => {
    setKids(attBar,
      ...images.map((im, i) => h('div.att-item.img', h('img', { src: im.preview, alt: im.name }), rm(images, i))),
      ...files.map((f, i) => h('div.chip.att-item', svg(ICON.doc, 14), h('span', f.name), rm(files, i))));
    attBar.hidden = !images.length && !files.length;
    sync();
  };
  const addFiles = async (list) => {
    for (const f of [...list]) {
      const isImg = allowImages && /^image\/(jpeg|png|webp|gif)$/.test(f.type);
      if (isImg ? images.length >= 6 : files.length >= 10) snack(`Up to ${isImg ? '6 images' : '10 files'}`);
      else try { (isImg ? images : files).push(await (isImg ? resizeImage : uploadFile)(f)); } catch (e) {
        snack(e.message || `Couldn't attach ${f.name}`);
      }
    }
    drawAtt();
  };
  fileInput.onchange = () => (addFiles(fileInput.files), (fileInput.value = ''));
  input.onpaste = (e) => e.clipboardData?.files?.length && addFiles(e.clipboardData.files);
  input.oninput = () => (resize(), onInput?.());
  input.addEventListener('keydown', (e) => e.key === 'Enter' && !e.shiftKey && !e.isComposing
    && finePointer() && !e.defaultPrevented && (e.preventDefault(), form.requestSubmit()));
  form.onsubmit = async (e) => {
    e.preventDefault();
    const text = input.value.trim();
    if (!text && !images.length && !files.length) return;
    const payload = { text, images, files };
    [images, files, input.value] = [[], [], ''];
    drawAtt();
    resize();
    await onSubmit(payload);
  };
  return { resize, sync, addFiles };
}

const [logEl, threadEl, trajEl, olderBtn, olderTBtn, input, slashMenu, helloEl, trajEmpty,
  workEl, awayEl, connEl, quoteEl, fpCard, agEl, thrEl, spage] = [
  'log', 'thread', 'traj', 'older', 'older-t', 'input', 'slash-menu', 'hello', 'traj-empty',
  'working', 'away', 'connecting', 'quote', 'fp-card', 'agents', 'threads', 'spage',
].map($);
const C = {
  lastId: 0, firstId: 0, hasMore: false, replay: false, chatRun: null, trajRun: null,
  stream: null, delta: null, deltaT: 0, reply: null, slashIdx: 0, unread: 0, awayT: 0,
  cached: [], approvals: new Map(),
};
const jumpBtn = button('jump row sl', { onClick: jumpToLatest }, svg(ICON.down, 18), h('b.jcnt'));
const jumpRow = h('div.jump-row', { hidden: true }, jumpBtn);
$('bottom').prepend(jumpRow);
export const nearEnd = () => logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 96;
export const toEnd = () => { logEl.scrollTop = logEl.scrollHeight; };

function updateJump() {
  const show = S.tab === 'chat' && S.lane !== 'k'
    && logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight >= logEl.clientHeight * 0.5;
  jumpRow.hidden = !show;
  if (!show) C.unread = 0;
  const cnt = jumpBtn.querySelector('.jcnt');
  cnt.textContent = C.unread ? String(C.unread) : '';
  cnt.hidden = !C.unread;
}
function jumpToLatest() {
  const open = [...threadEl.querySelectorAll('.approval:not(.settled), .asking:not(.settled)')]
    .find((c) => c.getBoundingClientRect().top < 0);
  if (S.lane === 'c' && open) return open.scrollIntoView({ behavior: 'smooth', block: 'center' });
  logEl.scrollTo({ top: logEl.scrollHeight, behavior: 'smooth' });
  C.unread = 0;
  updateJump();
}
logEl.addEventListener('scroll', updateJump, { passive: true });

const clearStream = () => (clearTimeout(C.deltaT), C.stream?.node.remove(),
  Object.assign(C, { deltaT: 0, delta: null, stream: null }));
const resetChat = () => {
  clearStream();
  C.approvals.clear();
  Object.assign(C, { chatRun: null, trajRun: null, cached: [], lastId: 0, firstId: 0 });
  setKids(threadEl, olderBtn);
  setKids(trajEl, olderTBtn, trajEmpty);
  trajEmpty.hidden = false;
};
const feedRun = (o, k, box, compact, ev) => (o[k] || box.append((o[k] = createRun(compact)).el), o[k].feed(ev));
function flushDelta() {
  C.deltaT = 0;
  if (!C.delta) return;
  const [{ text, lane, re }, stick] = [C.delta, nearEnd()];
  if (!C.stream || C.stream.lane !== lane) {
    C.chatRun = null;
    if (lane === 't') C.trajRun = null;
    const body = h('div.md');
    C.stream = { lane, body, node: h('article.msg.assistant.streaming', { dataset: { re: re || '' } }, body) };
    (lane === 't' ? trajEl : threadEl).append(C.stream.node);
  }
  C.stream.body.innerHTML = md(text);
  if (stick) toEnd();
}

const rmPending = (box, cid) => cid && box.querySelector(`.msg.user.pending[data-cid="${CSS.escape(cid)}"]`)?.remove();
const ACT_EVS = new Set(['tool', 'tool_result', 'update', 'reasoning', 'peer_message', 'channel_message']);
const isRunItem = (ev) => ACT_EVS.has(ev.type)
  || (ev.type === 'worker' && ev.event !== 'asking' && ev.event !== 'cohort_settled');
function appendEvent(ev, { prepend = false, save = true } = {}) {
  if (ev.id) {
    C.lastId = Math.max(C.lastId, ev.id);
    if (!C.firstId || ev.id < C.firstId) C.firstId = ev.id;
    if (save) {
      C.cached.push(ev);
      if (C.cached.length > 300) C.cached.splice(0, C.cached.length - 300);
      keep.set('chat', { t: Date.now(), lastId: C.lastId, firstId: C.firstId, events: C.cached });
    }
  }
  if (ev.type === 'approval_done') return C.approvals.get(ev.aid)?.settle(ev);
  if (ev.type === 'assistant') clearStream();
  if (ev.type === 'user') rmPending(threadEl, ev.cid);
  const [isTraj, stick] = [ev.lane === 't', nearEnd()];
  if (isRunItem(ev)) {
    if (!prepend) {
      feedRun(C, 'chatRun', threadEl, true, ev);
      if (ACT_EVS.has(ev.type) || (ev.type === 'worker' && !['done', 'failed'].includes(ev.event))) {
        feedRun(C, 'trajRun', trajEl, false, ev);
      } else {
        C.trajRun = null;
        const tNode = renderEvent(ev, { approvals: C.approvals, onReply: setReply, onQuoteClick: goToEvent, showTrajReply: true });
        if (tNode) (trajEmpty.hidden = true, trajEl.append(tNode));
      }
      trajEmpty.hidden = true;
    }
    return stick && toEnd();
  }
  const opts = {
    approvals: C.approvals, onReply: setReply, onQuoteClick: goToEvent, showTrajReply: isTraj,
  };
  C.chatRun = null;
  C.trajRun = null;
  if (!isTraj) {
    const node = renderEvent(ev, opts);
    if (node) {
      prepend ? olderBtn.after(node) : threadEl.append(node);
      helloEl.hidden = true;
      if (!prepend) stick ? toEnd() : C.unread++;
    }
  }
  const tNode = renderEvent(ev, { ...opts, showTrajReply: true });
  if (tNode) {
    trajEmpty.hidden = true;
    prepend ? olderTBtn.after(tNode) : trajEl.append(tNode);
    if (!prepend && stick && S.lane === 't') toEnd();
  }
  updateJump();
}

function setReply(ev, switchToChat = false) {
  C.reply = { id: ev.id, text: String(ev.text || ev.target || '').replace(/\s+/g, ' ').slice(0, 120) };
  $('quote-text').textContent = C.reply.text || 'Message';
  quoteEl.hidden = false;
  if (switchToChat) navCallbacks.openLane?.('c');
  input.focus();
}
[['quote-ic', ICON.reply, 16], ['quote-x', ICON.close, 16], ['fp-badge', ICON.passkey, 22],
  ['attach', ICON.attach, 22], ['send', ICON.send, 20]].forEach(([id, ic, sz]) => setKids($(id), svg(ic, sz)));
$('quote-x').onclick = () => ((C.reply = null), (quoteEl.hidden = true));
$('attach').onclick = () => $('file').click();
bindLongPress(threadEl, (el) => {
  const [id, text] = [Number(el.dataset.id || 0), el.dataset.text || el.innerText?.slice(0, 160) || ''];
  sheetMenu('Message', [
    { label: 'Reply', icon: ICON.reply, onClick: () => setReply({ id, text }) },
    ...(el.dataset.kind === 'assistant'
      ? [{ label: 'New project from message', icon: ICON.thread, onClick: () => openDraftThread(id) }] : []),
    { label: 'Fork chat to project', icon: ICON.newthread, onClick: () => forkWorkspace() },
    {
      label: 'Copy', icon: ICON.copy,
      onClick: () => (navigator.clipboard?.writeText(el.querySelector('.md')?.innerText || text), snack('Copied')),
    },
  ]);
}, '.replyable');
threadEl.onclick = (e) => {
  const msg = e.target.closest('.msg');
  if (msg && !e.target.closest('a,button,img,pre')) msg.classList.toggle('show-time');
};

export async function goToEvent(id, lane = 'c') {
  navCallbacks.openLane?.(lane === 't' ? 't' : 'c');
  const box = lane === 't' ? trajEl : threadEl;
  let el = box.querySelector(`[data-id="${id}"]`);
  for (let i = 0; !el && C.hasMore && i < 5; i++) {
    await loadOlder();
    el = box.querySelector(`[data-id="${id}"]`);
  }
  if (el) (el.scrollIntoView({ behavior: 'smooth', block: 'center' }), flash(el));
}
async function loadOlder() {
  if (!C.firstId) return;
  olderBtn.disabled = olderTBtn.disabled = true;
  try {
    const list = (await api(`api/history?before=${C.firstId}&limit=200`)).events || [];
    C.hasMore = list.length >= 200;
    olderBtn.hidden = olderTBtn.hidden = !C.hasMore;
    for (let i = list.length - 1; i >= 0; i--) appendEvent(list[i], { prepend: true, save: false });
  } catch { snack("Couldn't load earlier messages"); }
  olderBtn.disabled = olderTBtn.disabled = false;
}
olderBtn.onclick = olderTBtn.onclick = loadOlder;

function renderSlashMenu() {
  const val = input.value;
  const list = /^\/[^\s]*$/.test(val)
    ? S.commands.filter((c) => c.name.toLowerCase().startsWith(val.slice(1).toLowerCase())) : [];
  if (!list.length) return (slashMenu.hidden = true);
  C.slashIdx = Math.max(0, Math.min(C.slashIdx, list.length - 1));
  setKids(slashMenu, ...list.map((c, i) => button(`slash-item sl${i === C.slashIdx ? ' on' : ''}`, {
    role: 'option', 'aria-selected': String(i === C.slashIdx),
    onMouseDown(e) {
      e.preventDefault();
      slashMenu.hidden = true;
      input.value = c.args ? `/${c.name} ` : `/${c.name}`;
      if (!c.args) return $('composer').requestSubmit();
      mainComp.resize();
      input.focus();
    },
  }, h('span.slash-head', h('b', `/${c.name}`), c.args && h('code', c.args),
    c.kind === 'skill' && h('span.slash-kind', 'skill')),
  c.summary && h('span.slash-summary', c.summary))));
  slashMenu.hidden = false;
}
input.addEventListener('keydown', (e) => {
  if (slashMenu.hidden) return;
  const items = slashMenu.querySelectorAll('.slash-item');
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault();
    C.slashIdx = (C.slashIdx + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
    renderSlashMenu();
  } else if (e.key === 'Tab' || e.key === 'Enter') {
    e.preventDefault();
    items[C.slashIdx]?.dispatchEvent(new MouseEvent('mousedown'));
  } else if (e.key === 'Escape') slashMenu.hidden = true;
});

async function sendPayload(payload, pending) {
  try {
    const r = await post('api/send', payload);
    if (r.mode === 'command' && r.reply) (pending?.remove(), r.event && appendEvent(r.event), appendEvent(r.reply));
    return true;
  } catch {
    if (!pending) return false;
    pending.classList.add('failed');
    pending.append(h('div.row',
      btn('text sm', 'Retry', () => (pending.classList.remove('failed'), sendPayload(payload, pending))),
      btn('text sm', 'Edit', () => ((input.value = payload.text || ''), mainComp.resize(),
        pending.remove(), input.focus())),
      btn('text sm danger', 'Delete', () => pending.remove())));
    return false;
  }
}

let draftT = 0;
const mainComp = wireComposer({
  form: $('composer'), input, fileInput: $('file'), attBar: $('attachments'),
  sendBtn: $('send'), stopBtn: $('stop'), allowImages: true, isBusy: () => S.session.busy,
  onInput: () => (renderSlashMenu(), clearTimeout(draftT),
    (draftT = setTimeout(() => ls.set('seimei.draft', input.value), 300))),
  async onSubmit({ text, images, files }) {
    slashMenu.hidden = true;
    const cid = `c_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
    const payload = {
      text, cid, ...(C.reply && { reply: C.reply.id }),
      ...(images.length && { images: images.map((im) => ({ data: im.data })) }),
      ...(files.length && { files: files.map((f) => f.id) }),
    };
    reportDictationEdit(text);
    const pending = h('article.msg.user.pending', { dataset: { cid } }, mdEl(text || '(attachment)'));
    threadEl.append(pending);
    helloEl.hidden = quoteEl.hidden = true;
    C.reply = null;
    toEnd();
    ls.set('seimei.draft', '');
    if (!S.connected && !payload.images && !payload.files) {
      ls.set('seimei.outbox', [...ls.get('seimei.outbox', []), payload]);
      return snack('Queued until reconnected');
    }
    await sendPayload(payload, pending);
  },
});

const savedDraft = ls.get('seimei.draft', '');
if (savedDraft) ((input.value = savedDraft), mainComp.resize());
logEl.ondragover = (e) => e.preventDefault();
logEl.ondrop = (e) => (e.preventDefault(), e.dataTransfer?.files?.length && mainComp.addFiles(e.dataTransfer.files));
window.addEventListener('seimei:voice-note', (e) => e.detail && mainComp.addFiles([e.detail]));

$('stop').onclick = async () => {
  const b = $('stop');
  const end = () => (b.classList.remove('stopping'), (b.disabled = false));
  b.classList.add('stopping');
  b.disabled = true;
  const t = setTimeout(end, 3000);
  try { await post('api/interrupt'); } catch { snack("Couldn't stop"); } finally { clearTimeout(t); end(); }
};
$('fp-yes').onclick = async () => {
  const r = await passkey.register(passkey.deviceName());
  if (r.ok) ((fpCard.hidden = true), S.passkeys++, snack('Passkey added'));
  else if (!r.cancelled) snack(r.exists ? 'Passkey already exists' : "Couldn't add passkey");
};
$('fp-no').onclick = () => ((fpCard.hidden = true), ls.set('seimei.fp-card', 'no'));
export const syncFpCard = () => {
  fpCard.hidden = !(S.auth && S.passkeys === 0 && passkey.supported() && ls.get('seimei.fp-card') !== 'no');
};

export function setOnlineState(up, reconnectFn) {
  clearTimeout(C.awayT);
  if (up) {
    awayEl.hidden = connEl.hidden = true;
    const list = ls.get('seimei.outbox', []);
    if (list.length) {
      ls.set('seimei.outbox', []);
      list.forEach((it) => sendPayload(it, threadEl.querySelector(`.msg.user.pending[data-cid="${it.cid}"]`)));
    }
  } else {
    C.awayT = setTimeout(() => {
      if (S.connected) return;
      const msg = S.offlineSince ? `Offline since ${fmtTime(S.offlineSince)}` : 'Reconnects on its own';
      $('away-since').textContent = msg;
      awayEl.hidden = false;
    }, 4000);
  }
  $('retry').onclick = () => ((awayEl.hidden = true), (connEl.hidden = false), reconnectFn?.());
}

export function handleChatSse(ev) {
  if (ev.type === 'reset') return ((C.replay = true), resetChat());
  if (ev.type === 'delta') return ((C.delta = ev), !C.deltaT && (C.deltaT = setTimeout(flushDelta, 60)));
  if (ev.type === 'state') {
    C.replay = false;
    S.session = ev;
    if (ev.cwd) S.cwd = ev.cwd;
    workEl.hidden = !S.session.busy || !!C.stream;
    mainComp.sync();
    return hooks.status();
  }
  appendEvent(ev, { save: !C.replay });
}

export function bootChat() {
  const cached = keep.get('chat');
  const fresh = cached && Date.now() - cached.t < 4 * 3600 * 1000 && cached.events?.length;
  if (fresh) (cached.events.forEach((ev) => appendEvent(ev, { save: false })),
    (C.cached = cached.events.slice(-300)), toEnd());
  else connEl.hidden = false;
  return api('api/history?limit=200').then((d) => {
    connEl.hidden = true;
    Object.assign(S, {
      ...(d.name && { name: d.name }), ...(d.harnesses && { harnesses: d.harnesses }),
      ...(Array.isArray(d.commands) && { commands: d.commands }),
      ...(Array.isArray(d.workers) && { workers: d.workers }),
      ...(d.state && { session: d.state, ...(d.state.cwd && { cwd: d.state.cwd }) }),
      ...(d.threads?.list && { threads: d.threads.list, threadsArchived: d.threads.archived || 0 }),
    });
    if (!fresh || Number(d.last || 0) < C.lastId || Number(d.last || 0) - C.lastId > 300) {
      resetChat();
      const evs = d.events || [];
      olderBtn.hidden = olderTBtn.hidden = !(C.hasMore = evs.length >= 200);
      evs.forEach((ev) => appendEvent(ev));
      if (!evs.length) helloEl.hidden = false;
      toEnd();
    }
    workEl.hidden = !S.session.busy || !!C.stream;
    mainComp.sync();
    return d;
  }).catch(() => ((connEl.hidden = true), null));
}

export const getLastId = () => C.lastId;
export const resizeInput = () => mainComp.resize();
export const dismissSlash = () => (slashMenu.hidden ? false : ((slashMenu.hidden = true), true));

// Agents, Side threads, full-screen conversation subpages, and Info/Promote/Send sheets.
const BASE = { worker: 'api/workers', thread: 'api/threads', session: 'api/sessions' };
const ACT = new Set(['running', 'working', 'starting', 'asking']);
const LBL = {
  asking: 'Needs you', running: 'Running', working: 'Running', starting: 'Starting', failed: 'Failed',
  stopped: 'Stopped', interrupted: 'Interrupted', done: 'Done', idle: 'Idle',
  released: 'In terminal', laptop: 'In terminal', summoned: 'Summoned',
};
const stLbl = (s) => LBL[s] || s || 'Idle';
const nameOf = (it) => {
  const n = it.name || it.title || '';
  return n && !/^(vibe|dsh|\d+)$/i.test(n) ? n : (it.project || it.cwd?.split('/').pop() || it.id || `Session ${it.pid}`);
};
function norm(x, kind) {
  const isS = kind === 'session';
  const card = !isS && !!x.card;
  const str = (v) => (typeof v === 'string' ? v : '');
  const askText = str(x.ask) || str(x.question_text) || str(x.waiting_text);
  const state = isS
    ? (x.question || x.ask || x.status === 'waiting' ? 'ask' : x.status === 'busy' || x.busy ? 'work' : 'idle')
    : (x.state === 'asking' || card ? 'ask' : ACT.has(x.state) ? 'work' : 'done');
  const line = isS
    ? (str(x.line) || askText || (state === 'idle' ? 'Idle in terminal' : state === 'ask' ? 'Waiting on the server' : 'Working'))
    : state === 'ask' ? (str(x.question) || str(x.card) || str(x.line) || '')
      : state === 'work' ? (x.doing?.summary || x.doing?.text || x.line || 'Working')
        : (x.summary || x.line || stLbl(x.state));
  return {
    kind, id: isS ? x.pid : x.id, name: nameOf(x), project: x.project || '', state,
    since: isS ? (x.since || x.active || 0) : (x.updated || x.started || 0), line,
    bad: !isS && x.state === 'failed', end: isS ? '' : x.state, archived: !!x.archived, quiet: !isS && !!x.quiet,
    cohort: !isS ? (x.cohort || '') : '',
    workspaceId: !isS ? (x.workspace_id || '') : '',
    workspaceName: !isS ? (x.workspace_name || '') : '',
    card: card ? String(x.card || '') : '', role: (!isS && x.role) || '',
    parentId: (!isS && x.parent_id) || '', threadId: (!isS && x.thread_id) || '',
    raw: x, summary: !isS ? str(x.summary) : '', question: isS ? askText : str(x.question),
    doing: x.doing || null, cwd: x.cwd || '', model: x.model || '', harness: x.harness || '',
    effort: x.effort || '', mode: x.mode || '',
  };
}
const shortPath = (p) => String(p || '').replace(/^\/(?:home|Users)\/[^/]+/, '~');
const projectOf = (x) => x.workspaceName || x.project || 'General';
export function tile(x, mini = false) {
  const live = x.state !== 'done';
  const ic = x.icon || { work: ICON.pulse, ask: ICON.ask, idle: ICON.time }[x.state]
    || (x.bad ? ICON.alert : { stopped: ICON.end, interrupted: ICON.interrupted }[x.end] || ICON.check);
  return h(`span.tile${live ? '.sh' : ''}.${x.state}${x.bad ? '.bad' : ''}${mini ? '.mini' : ''}`, {
    style: live ? { '--me': wearShape(x.name || x.id) } : undefined,
  }, svg(ic, mini ? 16 : 20));
}

const A = {
  showAll: false, sub: null, pollT: 0, backoff: 4000, seenT: 0,
  view: ['project', 'swarm', 'status'].includes(ls.get('seimei.agents-view', 'project'))
    ? ls.get('seimei.agents-view', 'project') : 'project',
  collapsed: ls.get('seimei.agents-collapsed', {}) || {},
  selected: new Set(), peek: new Set(), selecting: false, rows: [],
};
export const pageOpen = () => !!A.sub;
export const activePage = () => A.sub;
const mkArch = (stateKey, title, url, key, fields, rowFn, onExit) => createArchiveView({
  stateKey, title, placeholder: `Search ${title.toLowerCase()}...`,
  async fetchItems() {
    return ((await api(url))[key] || []).filter((x) => x.archived).map((x) => ({
      ...x, _search: fields.map((f) => x[f] || '').join(' ').toLowerCase(),
    }));
  },
  renderItems: (body, list) => setKids(body, list.length
    ? h('div.grp.done', ...list.map(rowFn)) : emptyCard(ICON.arch, `No ${title.toLowerCase()}`)),
  onExit,
});
const archAgents = mkArch('arch', 'Archived agents', 'api/workers', 'workers',
  ['name', 'project', 'task', 'summary'], (w) => agentRow(norm(w, 'worker'), true), () => renderAgents());
const archThreads = mkArch('tarchive', 'Archived projects', 'api/threads', 'threads',
  ['name', 'preview', 'last'], (t) => threadRow(t), () => renderThreads());
export const openThreadsArch = () => (archThreads.open(), renderThreads());
export const agentsPop = () => archAgents.pop() || archThreads.pop();

const agentKey = (x) => `${x.kind}:${x.id}`;
const agentApi = (x) => `${BASE[x.kind]}/${enc(x.id)}`;
const agentRank = (x) => (x.state === 'ask' || x.card ? 0 : x.bad ? 1 : x.state === 'work' ? 2 : x.state === 'idle' ? 3 : 4);
const agentOrder = (a, b) => {
  const d = agentRank(a) - agentRank(b);
  if (d) return d;
  return agentRank(a) === 0 ? (a.since || 0) - (b.since || 0) : (b.since || 0) - (a.since || 0);
};
const agentHealth = (rows) => {
  const h = { ask: 0, failed: 0, run: 0, idle: 0, done: 0, total: rows.length };
  for (const x of rows) {
    if (x.state === 'ask' || x.card) h.ask++;
    else if (x.bad) h.failed++;
    else if (x.state === 'work') h.run++;
    else if (x.state === 'idle') h.idle++;
    else h.done++;
  }
  return h;
};
const openAgent = (x) => (x.kind === 'session' ? openSession(x.id) : openWorker(x.id));
const stopAgent = (x) => post(`${agentApi(x)}/stop`).catch(() => snack("Couldn't stop"));
const quietAgent = (x, quiet) => post(`${agentApi(x)}/tune`, { quiet })
  .catch(() => snack("Couldn't update"));
const retryAgent = (x) => post(`${agentApi(x)}/send`, { text: 'Please retry.', files: [] })
  .then(() => snack('Retrying…')).catch(() => snack("Couldn't retry"));

function healthStrip(rows) {
  const hc = agentHealth(rows);
  const bar = h('div.ag-health', { role: 'img', 'aria-label':
    `${hc.ask} asks, ${hc.failed} failed, ${hc.run} running, ${hc.idle} idle, ${hc.done} done` });
  for (const [n, cls] of [[hc.ask, 'ask'], [hc.failed, 'bad'], [hc.run, 'run'], [hc.idle, 'idle'], [hc.done, 'done']]) {
    if (n > 0) bar.append(h(`span.h-${cls}`, { style: { flex: `${n} 1 0` } }));
  }
  return bar;
}

function healthPills(rows) {
  const hc = agentHealth(rows);
  const defs = [[hc.ask, 'ask', 'ask'], [hc.failed, 'bad', 'fail'], [hc.run, 'run', 'run'],
    [hc.idle, 'idle', 'idle'], [hc.done, 'done', 'ok']];
  return h('span.ag-pills', ...defs.filter(([n]) => n > 0)
    .map(([n, cls, label]) => h(`span.ag-pill.${cls}`, `${n} ${label}`)));
}

function agentTree(rows) {
  const byId = new Map(rows.map((r) => [r.id, r]));
  const parentOf = new Map();
  for (const r of rows) {
    let p = r.parentId ? byId.get(r.parentId) : null;
    if (!p || p.id === r.id) continue;
    if (p.parentId && byId.has(p.parentId)) p = byId.get(p.parentId);
    parentOf.set(r.id, p.id);
  }
  const children = new Map();
  for (const r of rows) {
    const pid = parentOf.get(r.id);
    if (!pid) continue;
    if (!children.has(pid)) children.set(pid, []);
    children.get(pid).push(r);
  }
  return { roots: rows.filter((r) => !parentOf.has(r.id)), children };
}

function toggleSelect(x, on) {
  const key = agentKey(x);
  const next = on ?? !A.selected.has(key);
  if (next) {
    A.selected.add(key);
    A.selecting = true;
  } else {
    A.selected.delete(key);
    if (!A.selected.size) A.selecting = false;
  }
}
function togglePeek(x) {
  const key = agentKey(x);
  if (A.peek.has(key)) A.peek.delete(key);
  else A.peek.add(key);
  renderAgents();
}

function agentPeek(x) {
  const stop = x.state !== 'done' || x.kind === 'session'
    ? btn('tonal sm', 'Stop', () => stopAgent(x).then(() => renderAgents())) : null;
  const quiet = x.kind === 'worker'
    ? btn('tonal sm', x.quiet ? 'Wake' : 'Quiet', () => {
      const next = !x.quiet;
      if (x.raw) x.raw.quiet = next;
      x.quiet = next;
      quietAgent(x, next).then(renderAgents);
    }) : null;
  const retry = x.bad && x.kind === 'worker' ? btn('tonal sm', 'Retry', () => retryAgent(x)) : null;
  const open = btn('tonal sm', 'Open', () => openAgent(x));
  const latest = x.doing && typeof x.doing === 'object'
    ? [x.doing.name, x.doing.summary || x.doing.text].filter(Boolean).join(': ') : '';
  return h('div.agent-peek',
    h('div.peek-meta', h(`span.ag-pill.${x.bad ? 'bad' : x.state}`,
      x.state === 'ask' ? 'Needs you' : stLbl(x.end || x.state)),
    h('span.peek-time', x.since ? `Seen ${relTime(x.since)} ago` : '')),
    x.card && h('div.peek-card', mdEl(x.card)),
    x.question && x.question !== x.line && h('div.peek-line', { html: mdInline(x.question) }),
    x.summary && x.summary !== x.line && h('div.peek-line', { html: mdInline(x.summary) }),
    latest && h('div.peek-tool', latest),
    x.cwd && h('div.peek-tool', shortPath(x.cwd)),
    h('div.peek-actions', retry, stop, quiet, open));
}

function agentRow(x, isArch = false, grouped = false, opts = {}) {
  const key = agentKey(x);
  const open = () => openAgent(x);
  const selected = !isArch && A.selected.has(key);
  const selecting = !isArch && (A.selecting || A.selected.size > 0);
  const peekOpen = !isArch && A.peek.has(key);
  const rowClick = () => {
    if (selecting) {
      toggleSelect(x);
      renderAgents();
    } else {
      open();
    }
  };
  const parts = [];
  const proj = x.workspaceName || x.project;
  if (!grouped && proj && proj !== x.name) parts.push(h('span.proj', proj));
  if (x.line) parts.push(h('span.line', { html: mdInline(x.line) }));
  const meta = [x.quiet && 'Quiet', x.cohort && `Cohort ${x.cohort}`,
    opts.childrenCount > 0 && `${opts.childrenCount} ${opts.childrenCount === 1 ? 'child' : 'children'}`]
    .filter(Boolean);
  if (meta.length) parts.push(h('span.meta', meta.join(', ')));
  const sub = parts.flatMap((p, i) => (i ? [' - ', p] : [p]));
  const actions = [];
  if (!isArch) {
    actions.push(button('peek-btn sl', {
      'aria-expanded': String(peekOpen), 'aria-label': `Peek at ${x.name}`,
      onClick: (e) => { e.stopPropagation(); togglePeek(x); },
    }, h('span', 'Peek'), svg(ICON.eye, 15)));
    if (x.bad && x.kind === 'worker') {
      actions.push(btn('tonal sm retry-btn', 'Retry', (e) => { e.stopPropagation(); retryAgent(x); }));
    }
  }
  const lead = x.role === 'lead' || opts.childrenCount > 0;
  const row = h(`div.agent.sl.${x.state}${x.bad ? ' bad' : ''}${selected ? ' sel' : ''}`, {
    role: 'button', tabIndex: 0, 'aria-selected': selecting ? String(selected) : undefined,
    onClick: rowClick, onKeydown: onActivate(rowClick),
  },
  selecting && button(`ag-check sl${selected ? ' on' : ''}`, {
    'aria-label': `${selected ? 'Deselect' : 'Select'} ${x.name}`,
    onClick: (e) => { e.stopPropagation(); toggleSelect(x); renderAgents(); },
  }, selected && svg(ICON.check, 14)),
  tile(x),
  h('span.tx', h('span.top', h('b', x.name), lead && h('span.ag-lead', 'Lead'),
    h('time.rel', { dataset: { ts: x.since, fmt: x.state === 'done' ? 'when' : 'rel' } },
      x.state === 'done' ? when(x.since) : relTime(x.since))), h('span.sub', ...sub)),
  actions.length > 0 && h('span.ag-actions', ...actions));
  if (!isArch && (x.state === 'done' || x.state === 'idle')) {
    const path = `${agentApi(x)}/archive`;
    bindLongPress(row, () => sheetMenu(x.name, [
      { label: 'Open', icon: ICON.open, onClick: open },
      {
        label: isArch ? 'Unarchive' : 'Archive', icon: ICON.arch,
        async onClick() {
          await post(path, { archived: !isArch }).catch(() => {});
          snack(`${isArch ? 'Unarchived' : 'Archived'} ${x.name}`, {
            action: 'Undo',
            onAction: () => post(path, { archived: isArch })
              .then(() => (isArch ? archAgents.refresh() : renderAgents())),
          });
          if (isArch) archAgents.refresh();
        },
      },
    ]));
  }
  return peekOpen
    ? h(`div.ag-item${selected ? '.sel' : ''}${opts.child ? '.child' : ''}`, row, agentPeek(x))
    : h(`div.ag-item${selected ? '.sel' : ''}${opts.child ? '.child' : ''}`, row);
}

function agentToolbar(rows) {
  const selected = rows.filter((x) => A.selected.has(agentKey(x)));
  if (!selected.length) return null;
  const workers = selected.filter((x) => x.kind === 'worker');
  const allQuiet = workers.length > 0 && workers.every((x) => x.quiet);
  const stoppable = selected.filter((x) => x.state !== 'done' || x.kind === 'session');
  const idle = selected.filter((x) => x.state === 'idle');
  const leadKey = selected.find((x) => x.role === 'lead');
  const mainStop = (idle.length ? idle : stoppable).filter((x) => x.state !== 'done' || x.kind === 'session');
  const stopMany = (list, label) => {
    if (!list.length) return snack('Nothing to stop');
    Promise.all(list.map(stopAgent)).then(() => snack(`${label} ${list.length}`));
  };
  const toggleQuiet = () => {
    const next = !allQuiet;
    if (!workers.length) return snack('Select a worker to quiet');
    workers.forEach((w) => {
      if (w.raw) w.raw.quiet = next;
      w.quiet = next;
      quietAgent(w, next);
    });
    snack(next ? 'Quiet on' : 'Quiet off');
    renderAgents();
  };
  const more = () => sheetMenu('Stop selected', [
    { label: 'Stop idle', sub: `${idle.length || stoppable.length} selected`, icon: ICON.end,
      onClick: () => stopMany(mainStop, 'Stopped') },
    { label: `Stop all ${stoppable.length}`, sub: 'Stop every active agent in the selection', icon: ICON.end,
      danger: true, onClick: () => stopMany(stoppable, 'Stopped') },
    ...(leadKey ? [{ label: 'Open lead', icon: ICON.open, onClick: () => openWorker(leadKey.id) }] : []),
  ]);
  return h('div.m3-floating-toolbar', { role: 'toolbar', 'aria-label': 'Selected agent actions' },
    button(`ft-btn sl${allQuiet ? ' on' : ''}`, { 'aria-pressed': String(allQuiet), onClick: toggleQuiet },
      svg(ICON.mute, 18), h('span', 'Quiet')),
    button('ft-btn sl', {
      onClick: () => {
        selected.forEach((x) => A.peek.add(agentKey(x)));
        renderAgents();
      },
    }, svg(ICON.eye, 18), h('span', 'Peek all')),
    h('div.ft-split',
      button('ft-btn danger sl ft-main', { onClick: () => stopMany(mainStop, 'Stopped') },
        svg(ICON.end, 16), h('span', 'Stop idle')),
      button('ft-btn danger sl ft-trail', { 'aria-label': 'More stop actions', onClick: more }, svg(ICON.down, 16))),
    leadKey && button('ft-btn sl', { onClick: () => openWorker(leadKey.id) }, h('span', 'Open lead')),
    button('ft-btn sl ft-close', {
      'aria-label': 'Clear selection',
      onClick: () => { A.selected.clear(); A.selecting = false; renderAgents(); },
    }, svg(ICON.close, 16)));
}

function agentGroup(title, rows, mode, sub = '') {
  const hc = agentHealth(rows);
  const auto = hc.ask > 0 || hc.failed > 0;
  const key = `${mode}:${title}`;
  const open = key in A.collapsed ? !A.collapsed[key] : auto;
  const tree = agentTree(rows);
  const nodes = tree.roots.flatMap((r) => {
    const kids = tree.children.get(r.id) || [];
    return [agentRow(r, false, true, { childrenCount: kids.length }),
      ...kids.map((c) => agentRow(c, false, true, { child: true }))];
  });
  const head = h('div.ag-head-wrap',
    button('ag-head sl', {
      'aria-expanded': String(open),
      onClick: () => {
        A.collapsed[key] = open;
        ls.set('seimei.agents-collapsed', A.collapsed);
        renderAgents();
      },
    }, svg(ICON.chev, 18, 'ag-chev'), h('span.ag-title', h('b', title), sub && h('small.ag-sub', sub)), healthPills(rows)),
    button('ag-sel-btn sl', {
      'aria-label': `Select group ${title}`, title: 'Select group',
      onClick: () => {
        A.selecting = true;
        rows.forEach((x) => A.selected.add(agentKey(x)));
        renderAgents();
      },
    }, svg(ICON.select, 18)));
  const body = h(`div.ag-body${open ? '.open' : ''}`, { inert: open ? null : true },
    h('div.ag-body-in', h('div.grp', ...nodes)));
  return h('section.ag-group', { dataset: { key } }, head, healthStrip(rows), body);
}

export function renderAgents() {
  if (archAgents.isOpen()) return setKids(agEl, archAgents.root);
  const live = [
    ...S.workers.filter((w) => ACT.has(w.state)).map((w) => norm(w, 'worker')),
    ...S.sessions.map((s) => norm(s, 'session')),
  ].filter((x) => !x.archived);
  const done = S.workers.filter((w) => !ACT.has(w.state) && !w.archived && w.state !== 'released')
    .sort((a, b) => (b.updated || 0) - (a.updated || 0)).map((w) => norm(w, 'worker'));
  const shown = A.showAll ? done : done.slice(0, 15);
  const all = [...live, ...shown].sort(agentOrder);
  A.rows = all;
  const parts = [h('div.agents-head',
    segmented({
      values: ['project', 'swarm', 'status'], value: A.view, ariaLabel: 'Agents view', cls: 'seg sm fill',
      labelOf: (v) => (v === 'project' ? 'Project' : v === 'swarm' ? 'Swarm' : 'Status'),
      onChange: (v) => ((A.view = v), ls.set('seimei.agents-view', v), renderAgents()),
    }),
    button(`ag-sel-btn sl${A.selecting ? ' on' : ''}`, {
      'aria-label': A.selecting ? 'Done selecting' : 'Select agents',
      title: A.selecting ? 'Done selecting' : 'Select agents',
      onClick: () => {
        A.selecting = !A.selecting;
        if (!A.selecting) A.selected.clear();
        renderAgents();
      },
    }, svg(ICON.select, 18)))];
  if (A.view === 'status') {
    parts.push(h('div.ag-status-head', healthPills(all), healthStrip(all)));
    if (all.length) parts.push(h('div.grp', ...all.map((x) => agentRow(x, false, true))));
  } else {
    const keyOf = A.view === 'swarm'
      ? (x) => x.cohort || x.workspaceName || x.workspaceId || projectOf(x)
      : projectOf;
    const groups = new Map();
    for (const x of all) {
      const name = keyOf(x);
      if (!groups.has(name)) groups.set(name, { name, rows: [] });
      groups.get(name).rows.push(x);
    }
    const rankOf = (g) => {
      const hc = agentHealth(g.rows);
      return hc.ask ? 0 : hc.failed ? 1 : hc.run ? 2 : hc.idle ? 3 : 4;
    };
    const oldestAsk = (g) => Math.min(...g.rows.filter((x) => x.state === 'ask' || x.card).map((x) => x.since || 0));
    const latest = (g) => Math.max(...g.rows.map((x) => x.since || 0));
    [...groups.values()].sort((a, b) => {
      const [ra, rb] = [rankOf(a), rankOf(b)];
      const general = Number(a.name === 'General') - Number(b.name === 'General');
      return general || ra - rb || (ra === 0 ? oldestAsk(a) - oldestAsk(b) : latest(b) - latest(a));
    }).forEach((g) => {
      const title = A.view === 'swarm' && !g.name.startsWith('#') ? `#${g.name}` : g.name;
      parts.push(agentGroup(title, g.rows, A.view, A.view === 'swarm' ? `${g.rows.length} agents` : ''));
    });
    if (!all.length) parts.push(emptyCard(ICON.agents, 'No agents or sessions yet', 'Spawn an agent from a project to get started.'));
  }
  if (done.length > shown.length) {
    parts.push(button('older sl', { onClick: () => ((A.showAll = true), renderAgents()) }, `Show all ${done.length}`));
  }
  const archN = S.workers.filter((w) => w.archived).length + S.sessions.filter((s) => s.archived).length;
  if (archN) {
    parts.push(archRow(`${archN} ${archN === 1 ? 'agent' : 'agents'}`, () => (archAgents.open(), renderAgents())));
  }
  const toolbar = agentToolbar(all);
  if (toolbar) parts.push(toolbar);
  setKids(agEl, ...parts);
}

async function forkWorkspace(title = '') {
  try {
    const r = await post('api/threads/fork', title ? { title } : {});
    if (r.thread?.id) {
      if (!S.threads.some((t) => t.id === r.thread.id)) S.threads = [r.thread, ...S.threads];
      renderThreads();
      hooks.drawer();
      openThread(r.thread.id);
    }
  } catch (e) { snack(e.message || "Couldn't fork chat"); }
}

function threadRow(t) {
  const [work, unread, wc, aw] = [
    ACT.has(t.state) || Number(t.active_workers || 0) > 0,
    Number(t.unread || t.attn || 0),
    Number(t.worker_count || 0),
    Number(t.active_workers || 0),
  ];
  const x = {
    kind: 'thread', id: t.id, name: t.name || 'Project', state: work ? 'work' : 'idle',
    since: t.updated || t.started || 0, line: t.last || t.preview || (work ? 'Working' : ''), icon: ICON.thread,
  };
  if (t.archived) Object.assign(x, { state: 'idle', line: t.last || t.preview || '' });
  const agentTag = !t.archived && wc > 0 ? (aw > 0 ? `${aw}/${wc} active` : `${wc} agent${wc === 1 ? '' : 's'}`) : '';
  return button(`agent sl ${x.state}`, { onClick: () => openThread(t.id) }, tile(x),
    h('span.tx', h('span.top', h('b', x.name),
      h('time.rel', { dataset: { ts: x.since, fmt: 'rel' } }, relTime(x.since)),
      unread > 0 && h('i.nbadge', unread > 99 ? '99+' : String(unread))),
    h('span.sub', agentTag && h('span.meta', agentTag), agentTag && x.line && ' - ',
      x.line && h('span.line', { html: mdInline(x.line) }))));
}

const THR = { closed: ls.get('seimei.thr.closed', {}) || {}, arch: { open: false, loading: false, items: null } };
function threadGroup(key, title, rows) {
  const open = THR.closed[key] !== true;
  const body = h(`div.thr-body${open ? ' open' : ''}`, { inert: open ? null : true, 'aria-hidden': String(!open) },
    h('div.thr-inner', h('div.grp', ...rows.map(threadRow))));
  const head = button('pgh-toggle sl', {
    'aria-expanded': String(open),
    onClick: () => {
      const next = !body.classList.contains('open');
      body.classList.toggle('open', next);
      body.inert = !next;
      body.setAttribute('aria-hidden', String(!next));
      head.setAttribute('aria-expanded', String(next));
      THR.closed[key] = !next;
      ls.set('seimei.thr.closed', THR.closed);
    },
  }, h('h2.shd', title), h('span.pmeta', String(rows.length)), svg(ICON.down, 18));
  return [head, body];
}
function archivedThreadsGroup(count) {
  const open = THR.arch.open;
  const inner = h('div.thr-inner', h('div',
    THR.arch.loading ? h('div.empty', h('span.loader', h('i')), h('span', 'Loading...'))
      : THR.arch.items?.length ? h('div.grp.done', ...THR.arch.items.map(threadRow))
        : THR.arch.items ? emptyCard(ICON.thread, 'No archived projects', 'Archived projects appear here.') : null));
  const body = h(`div.thr-body${open ? ' open' : ''}`, { inert: open ? null : true, 'aria-hidden': String(!open) }, inner);
  const head = button('pgh-toggle sl', {
    'aria-expanded': String(open),
    onClick: async () => {
      const next = !body.classList.contains('open');
      THR.arch.open = next;
      body.classList.toggle('open', next);
      body.inert = !next;
      body.setAttribute('aria-hidden', String(!next));
      head.setAttribute('aria-expanded', String(next));
      if (next && !THR.arch.items && !THR.arch.loading) {
        THR.arch.loading = true;
        inner.replaceChildren(h('div.empty', h('span.loader', h('i')), h('span', 'Loading...')));
        try {
          const d = await api('api/threads').catch(() => null);
          THR.arch.items = d ? (d.threads || d.workspaces || []).filter((t) => t.archived) : [];
        } catch { THR.arch.items = []; }
        THR.arch.loading = false;
        renderThreads();
      }
    },
  }, h('h2.shd', 'Archived'), h('span.pmeta', String(count)), svg(ICON.down, 18));
  return [head, body];
}

export function renderThreads() {
  if (archThreads.isOpen()) return setKids(thrEl, archThreads.root);
  const live = S.threads.filter((t) => !t.archived);
  const isWork = (t) => ACT.has(t.state) || Number(t.active_workers || 0) > 0;
  const [work, idle] = [live.filter(isWork), live.filter((t) => !isWork(t))];
  const parts = [];
  if (work.length) parts.push(...threadGroup('active', 'Active', work));
  if (idle.length) parts.push(...threadGroup('idle', 'Idle', idle));
  if (!live.length) {
    parts.push(emptyCard(ICON.thread, 'No projects', 'Start a project to keep side work out of Chat.'));
  }
  if (S.threadsArchived) parts.push(...archivedThreadsGroup(S.threadsArchived));
  setKids(thrEl, ...parts);
}

export function closeActiveSubpage(fromHist = false) {
  if (!A.sub) return;
  clearTimeout(A.pollT);
  clearTimeout(A.seenT);
  A.sub = null;
  spage.hidden = true;
  spage.replaceChildren();
  setPresence(S.tab);
  hooks.drawer();
  if (!fromHist && history.state?.spage) history.back();
  else if (/^#(thread=|worker\/|session\/)/.test(location.hash)) history.replaceState(null, '', `#${S.tab}`);
}
export const subpagePop = () => (!A.sub || history.state?.spage ? false : (closeActiveSubpage(true), true));
export const openDraftThread = (quoteId = null) => mountSub({ kind: 'draft', id: 'new', quoteId });
export const openWorker = (id, opts = {}) => mountSub({ kind: 'worker', id, ...opts });
export const openSession = (pid, opts = {}) => mountSub({ kind: 'session', id: String(pid), ...opts });
export const openThread = (id, opts = {}) => mountSub({ kind: 'thread', id, ...opts });

async function mountSub({ kind, id, quoteId = null, focus = false, targetEvent = 0 }) {
  clearTimeout(A.pollT);
  clearTimeout(A.seenT);
  const [approvals, url, isDraft, st] = [new Map(), BASE[kind] ? `${BASE[kind]}/${enc(id)}` : '',
    kind === 'draft', { meta: {}, lastEv: 0, run: null, next: 0 }];
  const [titleEl, subEl, actBtn] = [
    h('h1.trunc', isDraft ? 'New project' : 'Loading...'), h('span.sub.trunc'),
    button('btn tonal sm sl', { hidden: true }),
  ];
  const infoBtn = ibtn('', ICON.info, 'Details', () => openInfoSheet(kind, id, st.meta, (u) => {
    Object.assign(st.meta, u);
    syncHead();
  }), { hidden: isDraft });
  const tlInner = h('div.thread');
  const [banner, wsBar, tl, qWrap, attBar, fileIn] = [
    h('div.sbanner.row.between', { hidden: true }), h('div.sbanner.row.wrap', { hidden: true }),
    h('div.stl', tlInner), h('div', { hidden: true }),
    h('div.attachments', { hidden: true }), h('input', { type: 'file', multiple: true, hidden: true }),
  ];
  const inp = h('textarea', {
    rows: 1, placeholder: isDraft ? 'Start a project...' : 'Send a message...', autocomplete: 'off',
  });
  const sendB = button('fab sl', { type: 'submit', 'aria-label': 'Send', disabled: true }, svg(ICON.send, 20));
  const stopB = button('fab tonal sl morph', {
    'aria-label': 'Stop', hidden: true, onClick: postSnack(`${url}/stop`, 'Stopped'),
  }, h('span.square'));
  const form = h('form.composer', attBar, h('div.composer-inner',
    h('div.field', button('icon-btn sl', { 'aria-label': 'Attach', onClick: () => fileIn.click() },
      svg(ICON.attach, 20)), inp), fileIn, sendB, stopB));

  setKids(spage, h('header.sbar', ibtn('', ICON.back, 'Back', () => closeActiveSubpage()),
    h('div.tx', titleEl, subEl), actBtn, infoBtn), banner, wsBar, tl, h('div.bottom', qWrap, form));
  spage.setAttribute('aria-label',
    kind === 'thread' ? 'Project' : kind === 'session' ? 'Session' : kind === 'draft' ? 'New project' : 'Agent');
  spage.hidden = false;
  if (!history.state?.spage) history.pushState({ spage: true }, '');
  if (!isDraft) {
    history.replaceState({ spage: true }, '', kind === 'thread' ? `#thread=${enc(id)}` : `#${kind}/${enc(id)}`);
  }
  A.sub = {
    kind, id,
    onWorkerEvent: (ev) => (kind === 'worker' || kind === 'thread') && push(ev),
    onSessionNudge: () => kind === 'session' && poll(),
  };
  setPresence(kind);
  hooks.drawer();

  const comp = wireComposer({
    form, input: inp, fileInput: fileIn, attBar, sendBtn: sendB, stopBtn: stopB,
    isBusy: () => !isDraft && (ACT.has(st.meta.state) || !!st.meta.busy),
    async onSubmit({ text, files }) {
      const [cid, fids] = [`s_${Date.now().toString(36)}`, files.map((f) => f.id)];
      if (isDraft) {
        return post('api/threads', { text, files: fids, ...(quoteId && { quote: quoteId }), cid })
          .then((r) => r.thread?.id && openThread(r.thread.id))
          .catch((e) => snack(e.message || "Couldn't start project"));
      }
      tlInner.append(h('article.msg.user.pending', { dataset: { cid } }, mdEl(text)));
      tl.scrollTop = tl.scrollHeight;
      await post(`${url}/send`, { text, files: fids, cid }).catch((e) => snack(e.message || 'Send failed'));
    },
  });

  function push(ev) {
    if (ev.id && ev.id <= st.lastEv) return;
    if (ev.id) st.lastEv = ev.id;
    const stick = tl.scrollHeight - tl.scrollTop - tl.clientHeight < 96;
    if (ev.type === 'approval_done') return approvals.get(ev.aid)?.settle(ev);
    if (ev.type === 'user') rmPending(tlInner, ev.cid);
    if (ACT_EVS.has(ev.type)) feedRun(st, 'run', tlInner, false, ev);
    else {
      st.run = null;
      const n = renderEvent(ev, { approvals });
      if (n) tlInner.append(n);
    }
    if (stick) tl.scrollTop = tl.scrollHeight;
    if (kind === 'thread' && st.lastEv) {
      clearTimeout(A.seenT);
      A.seenT = setTimeout(() => post(`${url}/seen`, { last: st.lastEv }).catch(() => {}), 800);
    }
  }

  function syncHead() {
    const m = st.meta;
    titleEl.textContent = nameOf(m);
    const wc = Number(m.worker_count || (Array.isArray(m.workers) ? m.workers.length : 0));
    subEl.textContent = [stLbl(m.state || (m.busy ? 'running' : 'idle')), m.project,
      kind === 'thread' && wc > 0 && `${wc} agent${wc === 1 ? '' : 's'}`,
      m.cohort && `Cohort ${m.cohort}`,
      m.quiet && 'Quiet', relTime(m.active || m.updated || m.started)].filter(Boolean).join(', ');
    const pct = m.context || Math.round((m.ctx || 0) * 100);
    setKids(infoBtn, pct ? ring(pct, 24) : svg(ICON.info, 20));
    const act = kind === 'worker' && m.state !== 'released' && m.state !== 'laptop'
      ? ['Hand off', postSnack(`${url}/release`, 'Handed off')]
      : kind === 'session' ? ['Take over', postSnack(`${url}/adopt`, 'Takeover requested')]
        : kind === 'thread' ? [`Send to ${brand()}`, () => openSendSheet(id)] : null;
    actBtn.hidden = !act;
    if (act) Object.assign(actBtn, { textContent: act[0], onclick: act[1] });
    const ban = m.archived ? ['Archived', 'Unarchive', async () => (
      await post(`${url}/archive`, { archived: false }), (m.archived = false), syncHead()
    )] : null;
    banner.hidden = !ban;
    if (ban) setKids(banner, h('span', ban[0]), btn('text sm', ban[1], ban[2]));
    const kids = kind === 'thread' && Array.isArray(m.workers) ? m.workers : [];
    wsBar.hidden = kids.length === 0;
    if (kids.length > 0) {
      setKids(wsBar, h('div.cbg',
        ...kids.map((cw) => button('btn tonal sm sl', { onClick: () => openWorker(cw.id) },
          svg(ICON.agents, 14), h('span', `${cw.name} (${stLbl(cw.state)})`),
          cw.cohort && h('span.tag.ws-cohort', cw.cohort))),
        button('btn filled sm sl', {
          onClick: () => openPromoteSheet(id, m, (t) => {
            Object.assign(st.meta, t);
            syncHead();
          }),
        }, '+ New agent')));
    }
    comp.sync();
  }

  async function poll() {
    clearTimeout(A.pollT);
    if (A.sub?.kind !== 'session' || A.sub.id !== id) return;
    try {
      const d = await api(`${url}?from=${st.next}`);
      A.backoff = 4000;
      if (d.reset) (tlInner.replaceChildren(), Object.assign(st, { lastEv: 0, run: null }));
      if (d.session) {
        st.meta = d.session;
        ls.set('seimei.seen', { ...ls.get('seimei.seen', {}), [st.meta.session_id || id]: st.meta.active || 0 });
      }
      if (typeof d.next === 'number') st.next = d.next;
      (d.events || []).forEach(push);
      qWrap.hidden = !d.ask;
      if (d.ask) {
        setKids(qWrap, h('div.wcard.asking', h('b', d.ask.question || 'The session needs your input'),
          h('div.row.wrap', ...(d.ask.options || []).map((o, i) => btn('tonal sm', o.label || String(o), () => post(
            `${url}/answer`, { tool_id: d.ask.tool_id, option: i + 1 },
          ).then(() => (qWrap.hidden = true)).catch(() => {}))))));
      }
      syncHead();
      A.pollT = setTimeout(poll, st.meta.busy ? 2500 : 15000);
    } catch { (A.pollT = setTimeout(poll, A.backoff), (A.backoff = Math.min(30000, A.backoff * 1.6))); }
  }
  if (isDraft) return inp.focus();
  if (kind === 'session') return poll();
  try {
    const d = await api(url);
    st.meta = d.thread || d.worker || {};
    (d.events || []).forEach(push);
    syncHead();
    tl.scrollTop = tl.scrollHeight;
    const hit = targetEvent && tlInner.querySelector(`[data-id="${targetEvent}"]`);
    if (hit) (hit.scrollIntoView({ behavior: 'smooth', block: 'center' }), flash(hit));
    if (focus) inp.focus();
  } catch {
    const what = kind === 'thread' ? 'project' : kind === 'session' ? 'session' : 'agent';
    titleEl.textContent = what[0].toUpperCase() + what.slice(1);
    subEl.textContent = '';
    setKids(tlInner, emptyCard(ICON.alert, `Couldn't load ${what}`, 'Check your connection and try again.'));
    snack(`Couldn't load ${what}`);
  }
}

function openInfoSheet(kind, id, m, onUpdate) {
  const [url, isW, isS] = [`${BASE[kind]}/${enc(id)}`, kind === 'worker', kind === 'session'];
  const hs = harnessOf(kind === 'thread' ? (S.harnesses?.thread || S.harnesses?.default) : m.harness);
  const harnessText = (hs?.label || String(m.harness || '').replace(/^acp:/, '') || '').trim();
  const name = nameOf(m);
  const tune = async (p) => {
    try {
      const r = await post(`${url}/tune`, p);
      onUpdate(r);
      Object.assign(m, r || {});
      snack('Updated');
      openInfoSheet(kind, id, m, onUpdate);
    } catch (e) { snack(e.message || "Couldn't update"); }
  };
  const pick = (label, v, vs, k, labelOf = (x) => x) => listItem(label, {
    sub: k === 'mode' ? modeLabel(v) : v,
    trail: svg(ICON.chev, 18, 'chev'),
    onClick: () => sheetSeg({ title: label, values: vs, value: v, labelOf, onPick: (x) => tune({ [k]: x }) }),
  });

  const state = m.state || (m.busy ? 'running' : kind === 'thread' ? 'project' : 'idle');
  const statusWord = stLbl(state);
  const stateTone = state === 'asking' || state === 'failed'
    ? (state === 'failed' ? 'bad' : 'warn')
    : (['running', 'working', 'starting'].includes(state) ? 'pri' : 'ok');
  const pills = [h(`span.info-pill.${stateTone}`, statusWord)];
  if (harnessText) pills.push(h('span.info-pill.pri', harnessText));
  if (!isW && !isS) pills.push(h('span.info-pill', 'Project'));
  if (isS) pills.push(h('span.info-pill', 'Session'));
  const pct = m.context || Math.round((m.ctx || 0) * 100);
  const hero = h('div.info-hero',
    h('span.info-shape', { style: { '--me': wearShape(name) }, 'aria-hidden': 'true' },
      svg(isW ? ICON.agents : isS ? ICON.bash : ICON.thread, 22)),
    h('div.col.grow.info-id', h('h2.sheet-title', name), h('div.info-pills', ...pills)),
    pct > 0 && h('div.ctx-ring', {
      style: { '--pct': `${Math.max(0, Math.min(100, pct))}%` }, role: 'img', 'aria-label': `Context ${pct}%`,
    }, h('span', `${pct}%`)));

  const statV = { cost: h('span.stat-v', '--'), tokens: h('span.stat-v', '--'), time: h('span.stat-v', '--') };
  const statS = {
    cost: h('span.stat-s', isW ? 'Session total' : 'No session data'),
    tokens: h('span.stat-s', isW ? 'Loading' : 'No session data'),
    time: h('span.stat-s', m.started ? `Since ${fmtTime(m.started)}` : relTime(m.updated || m.active || m.started)),
  };
  const trio = isW ? h('div.stat-trio',
    h('div.stat-card', h('span.stat-k', 'Cost'), statV.cost, statS.cost),
    h('div.stat-card', h('span.stat-k', 'Tokens'), statV.tokens, statS.tokens),
    h('div.stat-card', h('span.stat-k', 'Time'), statV.time, statS.time)) : null;

  const taskTitle = m.now?.title || m.task || '';
  const taskHead = m.now?.id ? `Now on ${m.now.id}` : 'Task';
  const taskPrompt = m.now && m.task && m.task !== m.now.title ? m.task : '';
  const taskCard = taskTitle ? h('section.task-card.col',
    h('div.task-head.row.between', h('span.task-k', taskHead)),
    mdEl(taskTitle),
    taskPrompt && h('div.task-prompt', h('span.task-prompt-k', 'Task prompt'), mdEl(taskPrompt))) : null;

  const ctrls = [];
  if (isW && m.state !== 'released' && m.state !== 'laptop') {
    const model = m.model || hs?.default_model || 'default';
    if (hs?.models?.length) {
      ctrls.push(pick('Harness and model', [harnessText, model].filter(Boolean).join(', '), hs.models, 'model'));
    } else if (harnessText) {
      ctrls.push(listItem('Harness', { sub: harnessText }));
    }
    if (hs?.efforts?.length) {
      ctrls.push(pick('Effort', m.effort || hs.default_effort || 'default', hs.efforts, 'effort'));
    }
    ctrls.push(pick('Permissions', modeLabel(m.mode || 'default'), ['plan', 'default', 'acceptEdits', 'bypassPermissions'],
      'mode', modeLabel));
    ctrls.push(listItem('Wakeups', {
      sub: m.quiet ? 'Muted' : 'Notify on asks and finish',
      trail: m3Switch(!m.quiet, (on) => tune({ quiet: !on }), 'Wakeups'),
    }));
  } else if (kind === 'thread' && hs?.models?.length) {
    ctrls.push(pick('Harness and model',
      [harnessText, m.model || hs.default_model || 'default'].filter(Boolean).join(', '), hs.models, 'model'));
  }

  const detailsPairs = [
    ['Harness', harnessText],
    ['Project', isW && (m.workspace_name || m.workspace_id)],
    ['Cohort', isW && m.cohort],
    ['Project', isS && (m.project || 'General')],
    ['Model', isS && (m.model || 'Unknown')],
    ['Forked', kind === 'thread' && !!m.forked_count && `${m.forked_count} messages from chat`],
    ['Agents', kind === 'thread' && (Array.isArray(m.workers) && m.workers.length
      ? `${m.workers.length} (${m.active_workers || 0} active)` : 'Solo')],
    ['Compacts at', m.context_cap],
    ['Subagents', m.subagents],
    ['Channels', Array.isArray(m.channels) && m.channels.map((c) => `#${c}`).join(', ')],
    ['Linked peers', Array.isArray(m.peers) && m.peers.length ? `${m.peers.length} linked` : ''],
    ['Context', pct > 0 && `${pct}% used`],
    ['Started', m.started && fmtTime(m.started)],
    ['Last active', isS && m.updated && fmtTime(m.updated)],
    ['PID', isS && String(id)],
  ].filter(([, v]) => v);
  const detailRows = [];
  if (isW && m.cwd) {
    detailRows.push(listItem('Folder', {
      sub: m.cwd, mono: true,
      trail: copyBtn('Copy', () => m.cwd),
    }));
  }
  if (isW && m.worktree) {
    const wt = typeof m.worktree === 'object' ? m.worktree : { branch: String(m.worktree), repo: '' };
    detailRows.push(listItem('Worktree', {
      sub: `${wt.branch || ''} of ${wt.repo || ''}${wt.removed ? ' (removed)' : ''}`.trim(), mono: true,
    }));
  }
  for (const [k, v] of detailsPairs) {
    if (isW && k === 'Harness') continue;
    detailRows.push(listItem(k, { sub: String(v), mono: ['Folder', 'Worktree', 'Channels'].includes(k) }));
  }
  const detailsWrap = h('div.col', { hidden: true }, h('div.grp', ...detailRows));
  const detailsToggle = button('grp-toggle sl', {
    'aria-expanded': 'false',
    onClick: () => {
      const open = detailsWrap.hidden = !detailsWrap.hidden;
      detailsToggle.setAttribute('aria-expanded', String(open));
    },
  }, h('span.grp-toggle-lbl', 'Details and environment'), svg(ICON.down, 18));
  const details = detailRows.length ? h('section.info-section',
    detailsToggle, detailsWrap) : null;

  const wsKids = kind === 'thread' && Array.isArray(m.workers) ? m.workers : [];
  const childGrp = wsKids.length > 0 ? h('section.info-section',
    groupHead('Agents', wsKids.length),
    h('div.grp', ...wsKids.map((cw) => listItem(cw.name || 'Agent', {
      sub: [stLbl(cw.state), cw.cohort && `Cohort ${cw.cohort}`].filter(Boolean).join(', '),
      trail: svg(ICON.chev, 18, 'chev'),
      onClick: () => (closeSheet(), openWorker(cw.id)),
    })))) : null;

  const archive = async () => {
    const r = await post(`${url}/archive`, { archived: !m.archived, ...(kind === 'thread' && { summary: true }) })
      .catch(() => null);
    if (!r) return snack("Couldn't archive");
    onUpdate({ archived: !m.archived });
    closeSheet();
    if (r?.archive_summary) snack('Project archived; summary posted in Chat');
  };
  const archiveItem = { label: m.archived ? 'Unarchive' : 'Archive', icon: ICON.arch, onClick: archive };
  const moreMenu = () => sheetMenu(name, [
    ...(isW ? [{ label: 'Open in terminal', icon: ICON.laptop, onClick: () =>
      post(`${url}/laptop`).then(() => (snack('Opened in terminal'), closeSheet())).catch(() => snack("Couldn't open terminal")) }] : []),
    ...(!isS ? [archiveItem] : []),
  ]);
  const splitStop = (disabled) => h('div.split-btn',
    btn('danger stop-lead', 'Stop', postSnack(`${url}/stop`, 'Stopped', true), { disabled }),
    button('btn danger split-trail sl', {
      'aria-label': 'More actions', onClick: () => moreMenu(),
    }, svg(ICON.down, 18)));
  const foot = [];
  if (isW) {
    let armed = false;
    const tb = button('btn tonal sl', {
      onClick: () => (ACT.has(m.state) && !armed
        ? ((armed = true), tb.replaceChildren(svg(ICON.laptop, 18), h('span', 'Confirm terminal')))
        : postSnack(`${url}/laptop`, 'Opened in terminal', true)()),
    }, svg(ICON.laptop, 18), h('span', 'Terminal'));
    foot.push(tb, splitStop(!ACT.has(m.state)));
  } else if (isS) {
    foot.push(btn('tonal', 'Take over', postSnack(`${url}/adopt`, 'Takeover requested', true)),
      splitStop(false));
  } else {
    foot.push(btn('filled morph', 'Spawn agent', () => openPromoteSheet(id, m, onUpdate)));
  }

  setKids(sheet.body, hero, trio, taskCard,
    ctrls.length > 0 && h('section.info-section', groupHead('Controls'), h('div.grp', ...ctrls)),
    childGrp, details, shFoot(...foot));
  showSheet('info', { scroll: true });
  if (isW) {
    api(`${url}/metrics`).then(({ metrics: mt }) => {
      if (!mt || sheet.view !== 'info') { trio?.remove(); return; }
      const tok = mt.tokens || {};
      const total = Number(tok.input || 0) + Number(tok.output || 0)
        + Number(tok.cache_read || 0) + Number(tok.cache_write || 0);
      const cached = Number(tok.cache_read || 0) + Number(tok.cache_write || 0);
      statV.cost.textContent = fmtUsd(mt.usd);
      statV.tokens.textContent = fmtTok(total);
      statS.tokens.textContent = total ? `${Math.round((cached / total) * 100)}% cached` : 'No tokens yet';
      statV.time.textContent = dur(mt.busy || mt.wall || 0);
      statS.time.textContent = m.started ? `Since ${fmtTime(m.started)}` : `Wall ${dur(mt.wall || 0)}`;
    }).catch(() => {
      trio?.remove();
    });
  }
}

async function openSendSheet(id) {
  const ta = h('textarea.sfield', { rows: 6, placeholder: 'Generating summary...' });
  setKids(sheet.body, h('h2.sheet-title', `Send to ${brand()}`), ta, shFoot(
    btn('text', 'Cancel', () => closeSheet()),
    btn('filled morph', `Send to ${brand()}`, async () => {
      if (!ta.value.trim()) return;
      await post(`api/threads/${enc(id)}/post`, { text: ta.value.trim() });
      closeSheet();
      snack(`Sent to ${brand()}`, { action: 'Open chat', onAction: () => closeActiveSubpage() });
    })));
  showSheet('thread-post');
  try { ta.value = (await post(`api/threads/${enc(id)}/summary`)).text || ''; } catch {
    ta.placeholder = 'Write a summary to post...';
  }
}

const hkAccts = new Map();
const effortLabel = (v) => (v === 'medium' ? 'Med' : String(v || '').replace(/^./, (c) => c.toUpperCase()));

export function harnessPicker({ value = '', ariaLabel = 'Harness', onChange = () => {} } = {}) {
  const list = harnessList();
  const clean = harnessClean(value);
  let cur = list.find((x) => x.id === clean || x.id === S.harnesses?.default) || list[0]
    || { id: clean || 'claude', label: clean || 'Claude', models: [], efforts: [], capabilities: {} };
  let model = '';
  let effort = '';
  let account = 'auto';
  let drawSeq = 0;
  const wrap = h('div.hk-picker');
  const reset = () => {
    const models = cur.models || [];
    model = cur.default_model && models.includes(cur.default_model) ? cur.default_model : (models[0] || '');
    const efforts = cur.efforts || [];
    effort = cur.default_effort && efforts.includes(cur.default_effort) ? cur.default_effort : (efforts[0] || '');
    account = 'auto';
  };
  const emit = () => onChange({ harness: cur.id, model, effort, account });
  const pick = (next) => {
    cur = next;
    reset();
    emit();
    draw();
  };
  const draw = () => {
    const token = ++drawSeq;
    const caps = cur.capabilities || {};
    const models = cur.models || [];
    if (!model || !models.includes(model)) model = cur.default_model || models[0] || '';
    const efforts = cur.efforts || [];
    if (efforts.length && !effort) effort = cur.default_effort || efforts[0] || '';
    if (effort && efforts.length && !efforts.includes(effort)) effort = cur.default_effort || efforts[0] || '';
    const selector = list.length <= 3
      ? segmented({
        values: list.map((x) => x.id), value: cur.id, ariaLabel,
        labelOf: (id) => harnessOf(id)?.label || list.find((x) => x.id === id)?.label || id,
        cls: 'seg sm fill', onChange: (id) => pick(list.find((x) => x.id === id) || cur),
      })
      : h('div.hk-cards', { role: 'radiogroup', 'aria-label': ariaLabel },
        ...list.map((h0) => button(`hk-card sl${h0.id === cur.id ? ' on' : ''}`, {
          role: 'radio', 'aria-checked': String(h0.id === cur.id), onClick: () => pick(h0),
        }, h('span.hk-badge', harnessMonogram(h0)),
        h('span.hk-meta', h('b.hk-label', harnessClean(h0.label || h0.id)),
          h('span.hk-sub', h0.default_model || h0.models?.[0] || (h0.id === 'claude' ? 'opus' : 'default'))))));
    const cascade = [];
    if (models.length) {
      cascade.push(h('div.hk-field.col', h('span.lab', 'Model'), h('div.hk-chips', ...models.map((m) => button(
        `hk-chip sl${m === model ? ' on' : ''}`, {
          'aria-pressed': String(m === model),
          onClick: () => { model = m; emit(); draw(); },
        }, m === model && svg(ICON.check, 14), h('span', m))))));
    }
    if (efforts.length) {
      cascade.push(h('div.hk-field.col', h('span.lab', 'Effort'), segmented({
        values: efforts, value: effort || efforts[0], labelOf: effortLabel,
        ariaLabel: `${cur.label || cur.id} effort`, cls: 'seg sm fill',
        onChange: (v) => { effort = v; emit(); draw(); },
      })));
    }
    if (harnessCap(cur, 'account') || caps.accounts) {
      const accounts = hkAccts.get(cur.id) || [];
      if (!hkAccts.has(cur.id)) {
        harnessAccounts(cur.id).then((rows) => {
          hkAccts.set(cur.id, Array.isArray(rows) ? rows : []);
          if (token === drawSeq) draw();
        });
      }
      const sel = h('select.sfield.hk-account', {
        'aria-label': `${cur.label || cur.id} account`,
        onChange: () => { account = sel.value; emit(); },
      }, h('option', { value: 'auto', selected: account === 'auto' }, 'Auto (best quota)'),
      ...accounts.map((a) => h('option', { value: a.id, selected: account === a.id }, a.label || a.id)));
      cascade.push(h('div.hk-field.col', h('span.lab', 'Account'), sel,
        h('small.hk-note', accounts.length
          ? `${accounts.length} ${accounts.length === 1 ? 'account' : 'accounts'} from account_command`
          : 'account_command')));
    }
    setKids(wrap, selector, cascade.length > 0 && h('div.hk-cascade', ...cascade));
  };
  reset();
  draw();
  return {
    el: wrap,
    get: () => ({ harness: cur.id, model, effort, account }),
    hasAccount: () => !!(harnessCap(cur, 'account') || cur.capabilities?.accounts),
    redraw: draw,
  };
}

function openPromoteSheet(id, t, onUpdate = null) {
  const [nameIn, cwdIn, taskIn] = [
    h('input.sfield', {
      value: (t.name || '').toLowerCase().replace(/[^a-z0-9-]+/g, '-').slice(0, 24), placeholder: 'agent-name',
    }),
    h('input.sfield', { value: S.cwd || '', placeholder: '/path/to/repo' }),
    h('textarea.sfield', { rows: 4, value: t.preview || t.last || '', placeholder: 'Task prompt...' }),
  ];
  const picker = harnessPicker({ value: S.harnesses?.default || harnessList()[0]?.id || 'claude' });
  const fld = (l, el, tag = 'label') => h(`${tag}.lab.col`, l, el);
  setKids(sheet.body, h('h2.sheet-title', 'Spawn agent'),
    fld('Name', nameIn), fld('Folder', cwdIn),
    fld('Harness', picker.el, 'div'), fld('Task', taskIn),
    shFoot(btn('text', 'Cancel', () => closeSheet()), btn('filled morph', 'Spawn agent', async () => {
      try {
        const picked = picker.get();
        const body = {
          name: nameIn.value.trim(), cwd: cwdIn.value.trim(), task: taskIn.value.trim(),
          harness: harnessClean(picked.harness),
        };
        if (picked.model) body.model = picked.model;
        if (picked.effort) body.effort = picked.effort;
        if (picker.hasAccount() && picked.account) body.account = picked.account;
        const r = await post(`api/threads/${enc(id)}/shikigami`, body);
        if (r.thread && onUpdate) onUpdate(r.thread);
        closeSheet();
        snack(`Spawned ${r.name || 'agent'}`, { action: 'Open', onAction: () => openWorker(r.worker) });
      } catch (e) { snack(e.message || "Couldn't spawn agent"); }
    })));
  showSheet('promote', { scroll: true });
}

hooks.workerEvent = ({ worker, ev }) => A.sub && (A.sub.kind === 'worker' || A.sub.kind === 'thread')
  && A.sub.id === worker && A.sub.onWorkerEvent(ev);
hooks.sessionNudge = ({ pid }) => A.sub?.kind === 'session' && A.sub.id === String(pid) && A.sub.onSessionNudge();
