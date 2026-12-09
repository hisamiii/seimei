// One bottom sheet, filled with a details view, a picker, or a menu.
import { $, el, reduced } from './util.js';

export const sheet = { wrap: $('sheet-wrap'), body: $('sheet-body'), view: null };
const panel = $('sheet');
const CLOSE_FALLBACK_MS = 220;
let closeTimer = null;
let onEnd = null;
let backing = false;
let reopened = false;

export const sheetOpen = () => !sheet.wrap.hidden && !sheet.wrap.classList.contains('closing');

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
}

export function showSheet(view) {
  const wasOpen = sheetOpen();
  const switched = !wasOpen || sheet.view !== view;
  cancelClose();
  sheet.view = view;
  sheet.body.classList.add('scroll');
  sheet.wrap.hidden = false;
  if (switched) sheet.body.scrollTop = 0;
  if (backing) {
    // A close's history.back() is still in flight; re-push once its popstate settles.
    reopened = true;
  } else if (!wasOpen && !history.state?.sheet) {
    history.pushState({ sheet: true }, '');
  }
}

export function closeSheet(fromHistory = false) {
  if (!sheetOpen()) return;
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
