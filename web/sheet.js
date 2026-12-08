// One bottom sheet, filled with a details view, a picker, or a menu.
import { $, reduced } from './util.js';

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
  cancelClose();
  sheet.view = view;
  sheet.body.classList.add('scroll');
  sheet.wrap.hidden = false;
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
