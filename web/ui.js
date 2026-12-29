// Shared M3E primitives: overlay, sheet, form, segmented, rows, groups, empty, loader, snack, confirm, archive.
import { $, h, svg, svgEl, ICON } from './dom.js';
import { reduced } from './core.js';

// Shared overlay history/close mechanics for sheet and drawer.
export function overlay({ wrap, panel, stateKey, animOut, onFinish, onOpen }) {
  let backing = false, reopen = false, closeTimer = 0, onEnd = null;
  const isOpen = () => !wrap.hidden && !wrap.classList.contains('closing');
  function cancelClose() {
    if (onEnd) { panel.removeEventListener('animationend', onEnd); onEnd = null; }
    if (closeTimer) { clearTimeout(closeTimer); closeTimer = 0; }
    wrap.classList.remove('closing');
  }
  function finishClose() { cancelClose(); wrap.hidden = true; onFinish?.(); }
  function open() {
    const was = isOpen();
    cancelClose();
    wrap.hidden = false;
    if (backing) reopen = true;
    else if (!was && !history.state?.[stateKey]) history.pushState({ [stateKey]: true }, '');
    onOpen?.(was);
  }
  function close(fromHistory = false) {
    if (!isOpen()) return;
    reopen = false;
    if (!fromHistory && !backing && history.state?.[stateKey]) { backing = true; history.back(); }
    if (reduced()) { finishClose(); return; }
    cancelClose();
    wrap.classList.add('closing');
    onEnd = (e) => { if (e.target === panel && e.animationName === animOut) finishClose(); };
    panel.addEventListener('animationend', onEnd);
    closeTimer = setTimeout(finishClose, 220);
  }
  function pop() {
    if (backing) {
      backing = false;
      if (reopen) {
        reopen = false;
        if (isOpen() && !history.state?.[stateKey]) history.pushState({ [stateKey]: true }, '');
      }
      return true;
    }
    if (isOpen() && !history.state?.[stateKey]) { finishClose(); return true; }
    return false;
  }
  return { isOpen, open, close, pop, cancelClose, finishClose };
}

// ---------- bottom sheet ----------
export const sheet = { wrap: $('sheet-wrap'), body: $('sheet-body'), view: null, beforeClose: null };
const panel = $('sheet');
const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
let opener = null;
const ov = overlay({
  wrap: sheet.wrap, panel, stateKey: 'sheet', animOut: 'sheetDown',
  onFinish: () => {
    sheet.body.replaceChildren();
    panel.removeAttribute('aria-labelledby');
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    opener = null;
  },
});
export const sheetOpen = () => ov.isOpen();
export const sheetPop = () => ov.pop();

function syncA11y(view) {
  const heading = sheet.body.querySelector('h2, h3, .mwho, .local-name');
  if (heading) {
    if (!heading.id) heading.id = 'sheet-title';
    panel.setAttribute('aria-labelledby', heading.id);
    panel.removeAttribute('aria-label');
  } else {
    panel.removeAttribute('aria-labelledby');
    panel.setAttribute('aria-label', view || 'Dialog');
  }
}
function focusSheet(view) {
  const textForm = view === 'tsend' || view === 'tshiki';
  const target = textForm ? sheet.body.querySelector('input:not([disabled]):not([type="hidden"]):not([type="checkbox"]), textarea:not([disabled])') : null;
  if (target) target.focus({ preventScroll: true });
  else { panel.setAttribute('tabindex', '-1'); panel.focus({ preventScroll: true }); }
}
panel.addEventListener('keydown', (e) => {
  if (e.key !== 'Tab' || !sheetOpen()) return;
  const items = [...panel.querySelectorAll(FOCUSABLE)].filter((n) => n.offsetParent !== null);
  if (!items.length) return;
  const first = items[0], last = items[items.length - 1];
  if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
  else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
});
export function showSheet(view) {
  const wasOpen = sheetOpen();
  const switched = !wasOpen || sheet.view !== view;
  if (!wasOpen) opener = document.activeElement;
  if (switched) sheet.beforeClose = null;
  sheet.view = view;
  sheet.body.classList.add('scroll');
  ov.open();
  syncA11y(view);
  if (switched) {
    sheet.body.scrollTop = 0;
    requestAnimationFrame(() => { if (sheetOpen()) focusSheet(view); });
  }
}
export function closeSheet(fromHistory = false) {
  if (!sheetOpen()) return;
  if (!fromHistory && sheet.beforeClose) {
    const guard = sheet.beforeClose;
    Promise.resolve(guard()).then((ok) => { if (ok) { sheet.beforeClose = null; closeSheet(false); } });
    return;
  }
  sheet.beforeClose = null;
  sheet.view = null;
  ov.close(fromHistory);
}
$('scrim').addEventListener('click', () => closeSheet());

// Mobile swipe-down to dismiss when scrolled to top of sheet body.
let dragY = null, dragging = false;
panel.addEventListener('touchstart', (e) => {
  if (matchMedia('(min-width: 720px)').matches || sheet.body.scrollTop > 0) return;
  dragY = e.touches[0].clientY;
  dragging = false;
}, { passive: true });
panel.addEventListener('touchmove', (e) => {
  if (dragY == null) return;
  const dy = e.touches[0].clientY - dragY;
  if (dy > 8 && sheet.body.scrollTop <= 0) {
    dragging = true;
    panel.style.transform = `translateY(${Math.min(dy, 260)}px)`;
    panel.style.transition = 'none';
  }
}, { passive: true });
panel.addEventListener('touchend', (e) => {
  if (dragY == null) return;
  const dy = (e.changedTouches[0]?.clientY ?? dragY) - dragY;
  dragY = null;
  panel.style.transform = '';
  panel.style.transition = '';
  if (dragging && dy > 72) closeSheet();
  dragging = false;
}, { passive: true });

export function sheetSeg(values, pick, set, labelOf = (v) => v) {
  const box = h('div', { class: 'seg', role: 'radiogroup' });
  for (const v of values) {
    const on = pick === v;
    const b = h('button', { class: `sl${on ? ' on' : ''}`, type: 'button', role: 'radio', 'aria-checked': String(on) }, labelOf(v));
    b.addEventListener('click', () => {
      set(v);
      for (const x of box.children) {
        const isOn = x === b;
        x.classList.toggle('on', isOn);
        x.setAttribute('aria-checked', String(isOn));
      }
    });
    box.append(b);
  }
  return box;
}

export function sheetForm({ view, title, parts, cancelLabel = 'Cancel', okLabel = 'Apply', disabled = false, canSubmit = null, onCancel, onOk }) {
  const err = h('p', { class: 'snote error', hidden: true });
  const fail = (text) => { err.textContent = text; err.hidden = false; };
  const cancel = h('button', { class: 'btn text sl', type: 'button' }, cancelLabel);
  const ok = h('button', { class: 'btn filled sl', type: 'button', disabled }, okLabel);
  cancel.addEventListener('click', () => (onCancel ? onCancel() : closeSheet()));
  ok.addEventListener('click', async () => {
    if (ok.disabled) return;
    ok.disabled = true;
    try { await onOk({ fail, ok }); }
    finally { if (ok.isConnected) ok.disabled = canSubmit ? !canSubmit() : false; }
  });
  sheet.body.replaceChildren(h('h2', { class: 'change-h' }, title), ...parts, err, h('div', { class: 'dbtns' }, cancel, ok));
  showSheet(view);
  return { ok, err, fail };
}

export function sheetMenu(title, items, { html = false } = {}) {
  const nodes = [];
  if (title) nodes.push(h('div', { class: 'mwho', ...(html ? { html: title } : { text: title }) }));
  for (const it of items) {
    const b = h('button', { class: 'mopt sl', type: 'button' },
      it.icon ? svg(it.icon, 22) : null,
      h('span', null, it.label, it.hint ? h('small', null, it.hint) : null));
    b.addEventListener('click', () => { closeSheet(); it.run(); });
    nodes.push(b);
  }
  sheet.body.replaceChildren(...nodes);
  showSheet('rowmenu');
}

// ---------- confirm dialog ----------
export function ask({ headline, body, confirm: yesLabel, danger = false }) {
  return new Promise((done) => {
    const d = h('dialog', { class: 'dlg', 'aria-labelledby': 'dlg-h' });
    const no = h('button', { class: 'btn text sl', type: 'button' }, 'Cancel');
    const yes = h('button', { class: `btn text sl${danger ? ' danger' : ''}`, type: 'button' }, yesLabel);
    d.append(h('h2', { id: 'dlg-h' }, headline), h('p', null, body), h('div', { class: 'acts' }, no, yes));
    const back = document.activeElement;
    const close = (v) => { d.close(); d.remove(); back?.focus?.(); done(v); };
    no.addEventListener('click', () => close(false));
    yes.addEventListener('click', () => close(true));
    d.addEventListener('cancel', (e) => { e.preventDefault(); close(false); });
    d.addEventListener('click', (e) => { if (e.target === d) close(false); });
    document.body.append(d);
    d.showModal();
    no.focus();
  });
}
export const confirm = ask;

// ---------- snackbar ----------
let snackTimer = 0;
function snackPlace() {
  const s = $('snack');
  const page = document.querySelector('#spage:not([hidden]) .scomposer');
  const bottom = document.querySelector('body > .bottom');
  const bottomStyle = bottom ? getComputedStyle(bottom) : null;
  const bottomShown = bottomStyle && bottomStyle.display !== 'none';
  const base = page || (bottomShown ? (bottomStyle.display === 'contents' ? $('composer') : bottom) : null);
  const top = base && (base.offsetParent !== null || base === bottom) ? base.getBoundingClientRect().top : innerHeight;
  const gap = page || (bottomShown && $('composer').offsetParent) ? 44 : bottomShown ? 32 : 16;
  s.style.bottom = `${Math.max(16, innerHeight - top + gap)}px`;
}
addEventListener('resize', () => { if (!$('snack').hidden) snackPlace(); });
new ResizeObserver(() => { if (!$('snack').hidden) snackPlace(); }).observe(document.querySelector('body > .bottom'));
function unsnack() {
  $('snack').hidden = true;
  document.body.classList.remove('snacked');
}
export function snack(text, action = null) {
  const s = $('snack');
  s.replaceChildren(h('span', null, text));
  if (action) {
    const b = h('button', { class: 'sl', type: 'button' }, action.label);
    b.addEventListener('click', () => { unsnack(); action.run(); });
    s.append(b);
  }
  s.hidden = false;
  const log = $('log');
  const end = log.scrollHeight - log.scrollTop - log.clientHeight < 80;
  document.body.classList.add('snacked');
  if (end) log.scrollTop = log.scrollHeight;
  snackPlace();
  clearTimeout(snackTimer);
  if (!action) snackTimer = setTimeout(unsnack, 4000);
}

// ---------- shared M3E primitives ----------
export function segmented({ values, value, onChange, labelOf = (v) => v, ariaLabel = '', cls = '' }) {
  const box = h('div', { class: `seg ${cls}`.trim(), role: 'radiogroup', 'aria-label': ariaLabel });
  for (const v of values) {
    const on = v === value;
    const b = h('button', { class: `sl${on ? ' on' : ''}`, type: 'button', role: 'radio', 'aria-checked': String(on) }, labelOf(v));
    b.addEventListener('click', () => {
      if (v === value) return;
      value = v;
      for (const x of box.children) {
        const isOn = x === b;
        x.classList.toggle('on', isOn);
        x.setAttribute('aria-checked', String(isOn));
      }
      onChange(v);
    });
    box.append(b);
  }
  return box;
}

export function row({ icon, title, sub, trail, onClick, cls = '', selected = false, key = null, dataset = null }) {
  const b = h('button', {
    class: `mopt sl${selected ? ' on' : ''}${cls ? ` ${cls}` : ''}`, type: 'button',
    dataset: { ...(key ? { key } : {}), ...(dataset || {}) },
  }, icon || null, h('span', { class: 'row-txt' }, h('b', null, title), sub ? h('small', null, sub) : null), trail || null);
  if (onClick) b.addEventListener('click', onClick);
  return b;
}

export function group(title, items, { cls = '', key = null } = {}) {
  return h('section', { class: `agroup ${cls}`.trim(), dataset: { key: key || `g:${title}:${cls}`, patch: '' } },
    title ? h('h2', null, title) : null, ...items);
}

export function empty(title, sub) {
  return h('div', { class: 'empty' }, title ? h('b', null, title) : null, sub ? h('span', null, sub) : null);
}

export function loader(label = '') {
  const l = h('span', { class: 'loader' }, h('i'));
  return label ? h('div', { class: 'empty' }, l, h('span', null, label)) : l;
}

export function badge(n, cls = '') {
  if (!n) return null;
  return h('span', { class: `dcount${cls ? ` ${cls}` : ''}` }, n > 99 ? '99+' : String(n));
}

export function ring(pct, size = 24) {
  const r = size / 2 - 2;
  return svgEl('svg', { width: size, height: size, viewBox: `0 0 ${size} ${size}`, 'aria-hidden': 'true', class: 'ring-ico' },
    svgEl('circle', { class: 't', cx: size / 2, cy: size / 2, r }),
    svgEl('circle', { class: 'f', cx: size / 2, cy: size / 2, r, pathLength: 100, 'stroke-dasharray': `${pct.toFixed(2)} 100` }));
}

export function tile({ icon, cls = '', shape = null, color = null }) {
  const t = h('span', { class: `tile ${cls}`.trim() }, icon);
  if (shape) t.style.setProperty('--me', `var(--shape-${shape})`);
  if (color) t.style.setProperty('--c', color);
  return t;
}

// Searchable archive sub-view shared by Agents, Tasks, and Side threads.
export function createArchiveView({ stateKey, backLabel, searchLabel = 'Search the archive', container, scrollEl, items, match, renderBody, onOpen, onChange }) {
  let open = false, query = '', ui = null;
  const boxOf = () => (typeof container === 'function' ? container() : container);
  const scrollerOf = () => (typeof scrollEl === 'function' ? scrollEl() : scrollEl || boxOf());
  function ensureUI() {
    if (ui) return ui;
    const back = h('button', { class: 'back sl', type: 'button', 'aria-label': backLabel }, svg(ICON.back, 22));
    back.addEventListener('click', () => history.back());
    const count = h('span', { class: 'count' });
    const head = h('div', { class: 'ahead' }, back, h('h2', null, 'Archived'), count);
    const input = h('input', { type: 'search', placeholder: 'Search', 'aria-label': searchLabel });
    input.addEventListener('input', () => { query = input.value; render(); });
    const search = h('label', { class: 'asearch' }, svg(ICON.search, 20), input);
    ui = { head, count, search, input };
    return ui;
  }
  function render(box = boxOf()) {
    const u = ensureUI();
    const list = items();
    const q = query.trim().toLowerCase();
    const hits = q ? list.filter((x) => match(x, q)) : list;
    u.count.textContent = q ? `${hits.length} of ${list.length}` : `${list.length}`;
    if (u.input.value !== query) u.input.value = query;
    if (box.firstElementChild !== u.head) box.replaceChildren(u.head, u.search);
    while (u.search.nextSibling) u.search.nextSibling.remove();
    box.append(...renderBody(hits, q));
  }
  function reset() { open = false; query = ''; if (ui) ui.input.value = ''; }
  function openView() {
    open = true;
    history.pushState({ [stateKey]: true }, '');
    onChange();
    const sc = scrollerOf();
    if (sc) sc.scrollTop = 0;
    onOpen?.();
  }
  function row(sub) {
    const b = h('button', { class: 'archrow sl', type: 'button' },
      h('span', { class: 'tile done' }, svg(ICON.arch, 20)),
      h('span', { class: 'txt' }, h('b', null, 'Archived'), h('span', null, sub)),
      svg(ICON.chev, 20));
    b.addEventListener('click', openView);
    return b;
  }
  return {
    isOpen: () => open, open: openView,
    close: () => { reset(); onChange(); },
    sync: () => { if (open && !history.state?.[stateKey]) reset(); },
    render, row,
  };
}
