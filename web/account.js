// Settings: fingerprint login, the phone app and its pairing, this browser's notifications, the theme, the activity log, the secrets, and logging out.
import { deviceName, register, supported } from './passkey.js';
import { $, S, brand, whoName, el, svg, clock, dayKey, dayLabel, when, post, getJSON, toLogin, snack, ask, ICON } from './util.js';
import { main, toBottom } from './chat.js';
import { sheet, sheetOpen, showSheet } from './sheet.js';
import { openThemes } from './themepick.js';
import { openServerConfig } from './config.js';

const card = $('fp-card');
// Who is logged in (api/auth/me): without a login (a local server) there is nothing to pair or log out of.
let me = null;
let sheetReq = 0;
const staleSheet = (req, view) => req !== sheetReq || S.tab !== 'settings' || (sheetOpen() && sheet.view !== view);

export async function account() {
  const r = await fetch('api/auth/me').then((x) => x.json()).catch(() => null);
  me = r;
  renderSettings();
  if (!r?.auth) return;
  let dismissed = false;
  try { dismissed = localStorage.getItem('seimei.fp-card') === 'no'; } catch {}
  if (supported() && r.passkeys === 0 && !dismissed) {
    card.hidden = false;
    requestAnimationFrame(toBottom);
  }
}

// Adding a passkey or a phone needs a login from the last 10 minutes.
const FRESH = 'Sign in again to continue';

const ICONS = {
  passkey: 'M7 20c.6-1.6 1-3.6 1-6.5a4 4 0 0 1 8 0c0 1.2-.1 2.4-.3 3.5M11.2 21c.5-2 .8-4.5.8-7.5M4.5 16.5c.3-1 .5-2 .5-3a7 7 0 0 1 12-4.9M19 11c.2.8.2 1.7.1 2.6M15 20.5c.3-.8.5-1.6.6-2.5',
  phone: 'M9 3h6a2.5 2.5 0 0 1 2.5 2.5v13A2.5 2.5 0 0 1 15 21H9a2.5 2.5 0 0 1-2.5-2.5v-13A2.5 2.5 0 0 1 9 3zM11 17.5h2',
  notify: 'M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15L6 16zM10 20.5a2 2 0 0 0 4 0',
  theme: 'M12 21a9 9 0 1 1 0-18c4.97 0 9 3.58 9 8 0 2.76-2.24 4-4.5 4H15a2 2 0 0 0-1.5 3.3A1.6 1.6 0 0 1 12 21zM7.5 11.5v.01M10 7.5v.01M14.5 7.5v.01M17 11v.01',
  server: 'M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6zM4 15a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-3zM8 7.5h.01M8 16.5h.01',
  audit: 'M12 3 4.5 6v5.5c0 4.4 3.1 8.2 7.5 9.5 4.4-1.3 7.5-5.1 7.5-9.5V6L12 3zM9 12h6M9 15.5h4',
  secrets: 'M14.5 3.5a6 6 0 1 1-5.6 8.1L3 17.5V21h3.5v-2h2v-2h2l1.9-1.9A6 6 0 0 1 14.5 3.5zM16.5 7.5h.01',
  logout: 'M15 4h3a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-3M10 17l-5-5 5-5M5 12h11',
};

// The Settings page: M3E segmented lists with trailing chevrons for sheet openers and a separate logout row.
function renderSettings() {
  const row = (icon, label, run, { chev = false, danger = false } = {}) => {
    const b = el('button', `mopt sl${danger ? ' danger' : ''}`);
    b.type = 'button';
    b.append(svg(ICONS[icon], 22), el('span', null, label));
    if (chev) {
      const c = svg(ICON.chev, 20);
      c.classList.add('chev');
      b.append(c);
    }
    b.addEventListener('click', run);
    return b;
  };
  const group = (title, items) => {
    const sec = el('section');
    if (title) sec.append(el('h2', 'sgrp-h', title));
    const seg = el('div', 'm3x-seg');
    seg.append(...items);
    sec.append(seg);
    return sec;
  };
  const auth = !!me?.auth;
  const parts = [
    group('Appearance', [row('theme', 'Theme', openThemes, { chev: true })]),
    group('Server', [
      row('server', 'Server config', openServerConfig, { chev: true }),
      row('audit', 'Activity log', openAudit, { chev: true }),
    ]),
  ];
  const device = [];
  if (auth) device.push(row('phone', 'Phone app', openPhones, { chev: true }));
  if (auth && canPush()) device.push(row('notify', 'Notifications', openNotifications, { chev: true }));
  if (device.length) parts.push(group('Device', device));
  const security = [row('secrets', 'Secrets', openSecrets, { chev: true })];
  if (auth && supported()) security.unshift(row('passkey', 'Add passkey', addPasskey));
  parts.push(group('Security', security));
  if (auth) {
    parts.push(group(null, [row('logout', 'Log out', async () => {
      if (!await ask({ headline: 'Log out?', body: 'You will need your password or passkey to sign back in.', confirm: 'Log out', danger: true })) return;
      post('api/auth/logout', {}).finally(toLogin);
    }, { danger: true })]));
  }
  $('settings').replaceChildren(...parts);
}

async function addPasskey() {
  const r = await register(deviceName()).catch(() => ({ ok: false }));
  if (r.status === 401) return toLogin();
  if (r.ok) card.hidden = true;
  const text = r.ok ? 'Passkey added'
    : r.status === 403 ? FRESH
    : r.exists ? 'A passkey is already set up on this device'
    : r.cancelled ? null : "Couldn't set up passkey";
  if (text) {
    snack(text);
    if (S.tab === 'chat') {
      main.add({ type: 'system', level: r.ok || r.exists ? '' : 'error', text });
      toBottom();
    }
  }
}

$('fp-yes').addEventListener('click', addPasskey);
$('fp-no').addEventListener('click', () => {
  card.hidden = true;
  try { localStorage.setItem('seimei.fp-card', 'no'); } catch {}
});

// ---------- this browser's notifications (Web Push; the phone app has its own) ----------

const canPush = () => 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;

function b64url(s) {
  const raw = atob(s.replace(/-/g, '+').replace(/_/g, '/'));
  return Uint8Array.from(raw, (c) => c.charCodeAt(0));
}

async function openNotifications() {
  const req = ++sheetReq;
  const info = await getJSON('api/push/web');
  if (!info || staleSheet(req, 'notify')) return;
  const body = [el('h2', 'list', 'Notifications')];
  const block = el('div', 'pblock');
  block.append(el('p', 'usage-note', info.on
    ? 'This browser notifies you when an approval or reply needs your attention while this tab is hidden.'
    : 'Notify this browser when an approval or reply needs your attention while this tab is hidden.'));
  const ios = /iPhone|iPad/.test(navigator.userAgent) && !navigator.standalone;
  if (Notification.permission === 'denied') {
    block.append(el('p', 'usage-note', "Notifications are blocked for this site in the browser's settings"));
  } else if (ios && !info.on) {
    block.append(el('p', 'usage-note', 'On iPhone, add this page to the Home Screen first (Share, Add to Home Screen), then turn them on there'));
  } else {
    const b = el('button', info.on ? 'btn text sl' : 'btn filled sl', info.on ? 'Turn off' : 'Turn on');
    b.type = 'button';
    b.addEventListener('click', async () => {
      b.disabled = true;
      const done = await (info.on ? pushOff() : pushOn(info.vapid)).catch(() => false);
      b.disabled = false;
      if (done === false) return snack(info.on ? "Couldn't turn them off" : "Couldn't turn them on");
      if (!info.on) snack('A test notification is on its way');
      openNotifications();
    });
    block.append(b);
  }
  body.push(block);
  sheet.body.replaceChildren(...body);
  showSheet('notify');
}

async function pushOn(vapid) {
  if (await Notification.requestPermission() !== 'granted') return false;
  const reg = await navigator.serviceWorker.register('sw.js', { scope: './' });
  await navigator.serviceWorker.ready;
  const sub = await reg.pushManager.getSubscription()
    || await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: b64url(vapid) });
  await post('api/push/web', sub.toJSON());
  return true;
}

async function pushOff() {
  const reg = await navigator.serviceWorker.getRegistration();
  await (await reg?.pushManager.getSubscription())?.unsubscribe();
  await post('api/push/web', { off: true });
  return true;
}

// ---------- activity log ----------

function auditWhat(call) {
  let inp = {};
  try { inp = JSON.parse(call.input); } catch { return call.input || ''; }
  for (const k of ['command', 'file_path', 'path', 'pattern', 'url', 'query', 'description', 'prompt', 'to', 'task', 'worker', 'session']) {
    if (typeof inp[k] === 'string' && inp[k].trim()) return inp[k].trim().split('\n')[0];
  }
  return call.input === '{}' ? '' : call.input;
}

async function openAudit() {
  const req = ++sheetReq;
  const r = await getJSON('api/audit?limit=300');
  if (!r || staleSheet(req, 'audit')) return;
  const list = el('div', 'alist');
  let day = null;
  for (const c of r.calls) {
    const d = dayKey(c.t);
    if (d !== day) {
      day = d;
      list.append(el('div', 'aday', dayLabel(c.t)));
    }
    const row = el('div', c.failed ? 'arow bad' : 'arow');
    row.tabIndex = 0;
    const toggle = () => row.classList.toggle('open');
    row.addEventListener('click', toggle);
    row.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggle(); } });
    const top = el('div', 'atop');
    top.append(el('time', null, clock(c.t)), el('b', null, whoName(c.who)), el('span', 'tool', c.tool.replace(/^mcp__.+?__/, '')));
    if (c.failed) top.append(el('span', 'tag', 'Failed'));
    row.append(top, el('code', null, auditWhat(c)));
    list.append(row);
  }
  if (!r.calls.length) list.append(el('p', 'usage-note', 'Nothing yet'));
  sheet.body.replaceChildren(el('h2', 'list', 'Activity log'), list);
  showSheet('audit');
}

// The secrets given on seimei's cards: name, label, when and from where, never a value.
async function openSecrets() {
  const r = await getJSON('api/secrets');
  if (!r) return;
  const list = el('div', 'alist');
  for (const s of r.secrets) {
    const row = el('div', 'prow');
    const text = el('div', 'ptext');
    const from = s.by ? ` from ${s.by}` : '';
    text.append(el('b', null, s.label ? `${s.label} (${s.name})` : s.name), el('span', null, `Given ${when(s.t)}${from}`));
    const del = el('button', 'btn text', 'Delete');
    del.type = 'button';
    del.addEventListener('click', async () => {
      const body = `Deletes the secret file. Running plugins keep cached values until ${brand()} restarts. Revoke it with the provider if compromised.`;
      if (!await ask({ headline: `Delete ${s.name}?`, body, confirm: 'Delete', danger: true })) return;
      const ok = await post(`api/secrets/${encodeURIComponent(s.name)}/delete`, {}).then(() => true, () => false);
      if (!ok) snack("Couldn't delete it");
      openSecrets();
    });
    row.append(text, del);
    list.append(row);
  }
  const note = 'Secrets requested by agents are stored in private files on the server and never posted to chat.';
  sheet.body.replaceChildren(el('h2', 'list', 'Secrets'), el('p', 'usage-note', note),
    r.secrets.length ? list : el('p', 'usage-note', 'None yet'));
  showSheet('secrets');
}

// ---------- phone app ----------

let pairTimer = 0;

function mb(bytes) {
  return `${(bytes / 1048576).toFixed(1)} MB`;
}

async function openPhones() {
  const req = ++sheetReq;
  const [app, devs] = await Promise.all([getJSON('api/app'), getJSON('api/devices')]);
  if (!app || !devs || staleSheet(req, 'phones')) return;
  clearInterval(pairTimer);
  const body = [el('h2', 'list', 'Phone app')];

  const block = el('div', 'pblock');
  const acts = el('div', 'pacts');
  if (app.available) {
    block.append(el('p', 'usage-note', `Android ${app.version} (${mb(app.size)})`));
    const a = el('a', 'btn tonal sl', 'Download the app');
    a.href = 'api/app/seimei.apk';
    a.setAttribute('download', 'seimei.apk');
    acts.append(a);
  } else {
    block.append(el('p', 'usage-note', 'Android APK not available on this server.'));
  }

  const pairBtn = el('button', 'btn filled sl', 'Pair a phone');
  pairBtn.type = 'button';
  const codeBox = el('div', 'pcode');
  codeBox.hidden = true;
  pairBtn.addEventListener('click', async () => {
    const r = await post('api/devices/pair', {}).catch((e) => {
      if (e.message === '403') snack(FRESH);
      return null;
    });
    if (!r) return;
    pairBtn.hidden = true;
    const left = el('p', 'usage-note');
    // The address to type in the app's first step: this page's own, without https:// (the app adds it).
    const addr = el('div', 'paddr');
    const copy = el('button', 'btn text sl', 'Copy');
    copy.type = 'button';
    copy.addEventListener('click', () => navigator.clipboard?.writeText(location.host).then(() => snack('Copied'), () => null));
    addr.append(el('code', null, location.host), copy);
    codeBox.replaceChildren(el('p', 'usage-note', 'In the app, connect to'), addr,
      el('p', 'usage-note', 'then type this code:'), el('b', null, r.code), left);
    codeBox.hidden = false;
    const tick = () => {
      const s = Math.round(r.expires - Date.now() / 1000);
      if (s <= 0 || !sheetOpen()) {
        clearInterval(pairTimer);
        codeBox.hidden = true;
        pairBtn.hidden = false;
        return;
      }
      left.textContent = `Single-use, expires in ${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
    };
    tick();
    pairTimer = setInterval(tick, 1000);
  });
  acts.append(pairBtn);
  block.append(acts, codeBox);
  body.push(block);

  const list = el('div', 'alist');
  for (const d of devs.devices) {
    const row = el('div', 'prow');
    const text = el('div', 'ptext');
    const meta = el('div', 'pmeta');
    meta.append(el('span', null, `Paired ${when(d.created)}`));
    if (d.this) meta.append(el('span', null, 'This phone'));
    else if (d.used) meta.append(el('span', null, `Last seen ${when(d.used)}`));
    text.append(el('b', null, d.name), meta);
    const un = el('button', 'btn text danger sl', 'Unpair');
    un.type = 'button';
    un.addEventListener('click', async () => {
      if (!await ask({ headline: `Unpair ${d.name}?`, body: 'You will need a new pairing code to reconnect it.', confirm: 'Unpair', danger: true })) return;
      await post(`api/devices/${encodeURIComponent(d.id)}/revoke`, {}).catch(() => null);
      openPhones();
    });
    row.append(text, un);
    list.append(row);
  }
  body.push(el('h3', 'psec', 'Paired phones'),
    devs.devices.length ? list : el('p', 'usage-note', 'None yet'));
  sheet.body.replaceChildren(...body);
  showSheet('phones');
}
