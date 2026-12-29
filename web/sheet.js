// One bottom sheet, filled with a details view, a picker, or a menu.
import { $, el, reduced } from './util.js';

export const sheet = { wrap: $('sheet-wrap'), body: $('sheet-body'), view: null, beforeClose: null };
const panel = $('sheet');
const CLOSE_FALLBACK_MS = 220;
const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
let closeTimer = null;
let onEnd = null;
let backing = false;
let reopened = false;
let opener = null;

export const sheetOpen = () => !sheet.wrap.hidden && !sheet.wrap.classList.contains('closing');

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
  const target = textForm
    ? sheet.body.querySelector('input:not([disabled]):not([type="hidden"]):not([type="checkbox"]), textarea:not([disabled])')
    : null;
  if (target) {
    target.focus({ preventScroll: true });
  } else {
    panel.setAttribute('tabindex', '-1');
    panel.focus({ preventScroll: true });
  }
}

panel.addEventListener('keydown', (e) => {
  if (e.key !== 'Tab' || !sheetOpen()) return;
  const items = [...panel.querySelectorAll(FOCUSABLE)].filter((n) => n.offsetParent !== null);
  if (!items.length) return;
  const first = items[0], last = items[items.length - 1];
  if (e.shiftKey && document.activeElement === first) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault();
    first.focus();
  }
});

function cancelClose() {
  if (onEnd) {
    panel.removeEventListener('animationend', onEnd);
    onEnd = null;
  }
  if (closeTimer) {
    clearTimeout(closeTimer);
    closeTimer = null;
  }
  sheet.wrap.classList.remove('closing');
}

function finishClose() {
  cancelClose();
  sheet.wrap.hidden = true;
  sheet.body.replaceChildren();
  panel.removeAttribute('aria-labelledby');
  if (opener?.isConnected) opener.focus({ preventScroll: true });
  opener = null;
}

export function showSheet(view) {
  const wasOpen = sheetOpen();
  const switched = !wasOpen || sheet.view !== view;
  if (!wasOpen) opener = document.activeElement;
  cancelClose();
  if (switched) sheet.beforeClose = null;
  sheet.view = view;
  sheet.body.classList.add('scroll');
  sheet.wrap.hidden = false;
  syncA11y(view);
  if (switched) {
    sheet.body.scrollTop = 0;
    requestAnimationFrame(() => { if (sheetOpen()) focusSheet(view); });
  }
  if (backing) {
    // A close's history.back() is still in flight; re-push once its popstate settles.
    reopened = true;
  } else if (!wasOpen && !history.state?.sheet) {
    history.pushState({ sheet: true }, '');
  }
}

export function closeSheet(fromHistory = false) {
  if (!sheetOpen()) return;
  if (!fromHistory && sheet.beforeClose) {
    const guard = sheet.beforeClose;
    Promise.resolve(guard()).then((ok) => {
      if (ok) {
        sheet.beforeClose = null;
        closeSheet(false);
      }
    });
    return;
  }
  sheet.beforeClose = null;
  sheet.view = null;
  reopened = false;
  if (!fromHistory && !backing && history.state?.sheet) {
    backing = true;
    history.back();
  }
  if (reduced()) {
    finishClose();
    return;
  }
  cancelClose();
  sheet.wrap.classList.add('closing');
  onEnd = (e) => {
    if (e.target === panel && e.animationName === 'sheetDown') finishClose();
  };
  panel.addEventListener('animationend', onEnd);
  closeTimer = setTimeout(finishClose, CLOSE_FALLBACK_MS);
}

// Consumes popstate from closeSheet()'s own history.back(), preserving a 0ms reopen.
export function sheetPop() {
  if (!backing) return false;
  backing = false;
  if (reopened) {
    reopened = false;
    if (sheetOpen() && !history.state?.sheet) history.pushState({ sheet: true }, '');
  }
  return true;
}

$('scrim').addEventListener('click', () => closeSheet());

// Mobile swipe-down to dismiss when scrolled to top of sheet body.
let dragY = null;
let dragging = false;
panel.addEventListener('touchstart', (e) => {
  if (matchMedia('(min-width: 720px)').matches) return;
  if (sheet.body.scrollTop > 0) return;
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

export function sheetSeg(values, pick, set, labelOf) {
  const box = el('div', 'seg');
  box.setAttribute('role', 'radiogroup');
  for (const v of values) {
    const b = el('button', `sl${pick === v ? ' on' : ''}`, labelOf(v));
    b.type = 'button';
    b.setAttribute('role', 'radio');
    b.setAttribute('aria-checked', String(pick === v));
    b.addEventListener('click', () => {
      set(v);
      box.querySelectorAll('button').forEach((x) => {
        const on = x === b;
        x.classList.toggle('on', on);
        x.setAttribute('aria-checked', String(on));
      });
    });
    box.append(b);
  }
  return box;
}

export function sheetForm({ view, title, parts, cancelLabel = 'Cancel', okLabel = 'Apply', disabled = false, canSubmit = null, onCancel, onOk }) {
  const err = el('p', 'snote error');
  err.hidden = true;
  const fail = (text) => {
    err.textContent = text;
    err.hidden = false;
  };
  const cancel = el('button', 'btn text sl', cancelLabel);
  const ok = el('button', 'btn filled sl', okLabel);
  cancel.type = ok.type = 'button';
  ok.disabled = disabled;
  cancel.addEventListener('click', () => (onCancel ? onCancel() : closeSheet()));
  ok.addEventListener('click', async () => {
    if (ok.disabled) return;
    ok.disabled = true;
    try {
      await onOk({ fail, ok });
    } finally {
      if (ok.isConnected) ok.disabled = canSubmit ? !canSubmit() : false;
    }
  });
  const btns = el('div', 'dbtns');
  btns.append(cancel, ok);
  sheet.body.replaceChildren(el('h2', 'change-h', title), ...parts, err, btns);
  showSheet(view);
  return { ok, err, fail };
}
