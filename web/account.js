// Settings: fingerprint login, the phone app and its pairing, browser notifications, theme, activity log, secrets, logout.
import { deviceName, register, supported, unb64 } from './passkey.js';
import { $, h, svg, ICON } from './dom.js';
import { S, brand, whoName, clock, dayKey, dayLabel, when, post, getJSON, toLogin } from './core.js';
import { ask, sheet, sheetOpen, showSheet, snack } from './ui.js';
import { main, toBottom } from './chat.js';
import { openThemes } from './themepick.js';
import { openServerConfig } from './config.js';

const card = $('fp-card');
let me = null, sheetReq = 0;
const staleSheet = (req, view) => req !== sheetReq || S.tab !== 'settings' || (sheetOpen() && sheet.view !== view);
const FRESH = 'Sign in again to continue';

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

function renderSettings() {
  const row = (icon, label, run, { chev = false, danger = false } = {}) => {
    const b = h('button', { class: `mopt sl${danger ? ' danger' : ''}`, type: 'button' },
      svg(ICON[icon], 22), h('span', null, label), chev ? svg(ICON.chev, 20, 'chev') : null);
    b.addEventListener('click', run);
    return b;
  };
  const group = (title, items) => h('section', null,
    title ? h('h2', { class: 'sgrp-h' }, title) : null, h('div', { class: 'm3x-seg' }, ...items));
  const auth = !!me?.auth;
  const parts = [
    group('Appearance', [row('theme', 'Theme', openThemes, { chev: true })]),
    group('Server', [row('server', 'Server config', openServerConfig, { chev: true }), row('audit', 'Activity log', openAudit, { chev: true })]),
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
  const text = r.ok ? 'Passkey added' : r.status === 403 ? FRESH : r.exists ? 'A passkey is already set up on this device' : r.cancelled ? null : "Couldn't set up passkey";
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

const canPush = () => 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;

async function openNotifications() {
  const req = ++sheetReq;
  const info = await getJSON('api/push/web');
  if (!info || staleSheet(req, 'notify')) return;
  const block = h('div', { class: 'pblock' },
    h('p', { class: 'usage-note' }, info.on
      ? 'This browser notifies you when an approval or reply needs your attention while this tab is hidden.'
      : 'Notify this browser when an approval or reply needs your attention while this tab is hidden.'));
  const ios = /iPhone|iPad/.test(navigator.userAgent) && !navigator.standalone;
  if (Notification.permission === 'denied') {
    block.append(h('p', { class: 'usage-note' }, "Notifications are blocked for this site in the browser's settings"));
  } else if (ios && !info.on) {
    block.append(h('p', { class: 'usage-note' }, 'On iPhone, add this page to the Home Screen first (Share, Add to Home Screen), then turn them on there'));
  } else {
    const b = h('button', { class: info.on ? 'btn text sl' : 'btn filled sl', type: 'button' }, info.on ? 'Turn off' : 'Turn on');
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
  sheet.body.replaceChildren(h('h2', { class: 'list' }, 'Notifications'), block);
  showSheet('notify');
}
async function pushOn(vapid) {
  if (await Notification.requestPermission() !== 'granted') return false;
  const reg = await navigator.serviceWorker.register('sw.js', { scope: './' });
  await navigator.serviceWorker.ready;
  const sub = await reg.pushManager.getSubscription() || await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: unb64(vapid) });
  await post('api/push/web', sub.toJSON());
  return true;
}
async function pushOff() {
  const reg = await navigator.serviceWorker.getRegistration();
  await (await reg?.pushManager.getSubscription())?.unsubscribe();
  await post('api/push/web', { off: true });
  return true;
}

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
  const list = h('div', { class: 'alist' });
  let day = null;
  for (const c of r.calls) {
    const d = dayKey(c.t);
    if (d !== day) { day = d; list.append(h('div', { class: 'aday' }, dayLabel(c.t))); }
    const row = h('div', { class: c.failed ? 'arow bad' : 'arow', tabIndex: 0 });
    const toggle = () => row.classList.toggle('open');
    row.addEventListener('click', toggle);
    row.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggle(); } });
    const top = h('div', { class: 'atop' }, h('time', null, clock(c.t)), h('b', null, whoName(c.who)), h('span', { class: 'tool' }, c.tool.replace(/^mcp__.+?__/, '')));
    if (c.failed) top.append(h('span', { class: 'tag' }, 'Failed'));
    row.append(top, h('code', null, auditWhat(c)));
    list.append(row);
  }
  if (!r.calls.length) list.append(h('p', { class: 'usage-note' }, 'Nothing yet'));
  sheet.body.replaceChildren(h('h2', { class: 'list' }, 'Activity log'), list);
  showSheet('audit');
}

async function openSecrets() {
  const req = ++sheetReq;
  const r = await getJSON('api/secrets');
  if (!r || staleSheet(req, 'secrets')) return;
  const list = h('div', { class: 'alist' });
  for (const s of r.secrets) {
    const del = h('button', { class: 'btn text', type: 'button' }, 'Delete');
    del.addEventListener('click', async () => {
      const body = `Deletes the secret file. Running plugins keep cached values until ${brand()} restarts. Revoke it with the provider if compromised.`;
      if (!await ask({ headline: `Delete ${s.name}?`, body, confirm: 'Delete', danger: true })) return;
      const ok = await post(`api/secrets/${encodeURIComponent(s.name)}/delete`, {}).then(() => true, () => false);
      if (!ok) snack("Couldn't delete it");
      openSecrets();
    });
    const from = s.by ? ` from ${s.by}` : '';
    list.append(h('div', { class: 'prow' },
      h('div', { class: 'ptext' }, h('b', null, s.label ? `${s.label} (${s.name})` : s.name), h('span', null, `Given ${when(s.t)}${from}`)), del));
  }
  const note = 'Secrets requested by agents are stored in private files on the server and never posted to chat.';
  sheet.body.replaceChildren(h('h2', { class: 'list' }, 'Secrets'), h('p', { class: 'usage-note' }, note),
    r.secrets.length ? list : h('p', { class: 'usage-note' }, 'None yet'));
  showSheet('secrets');
}

let pairTimer = 0;
const mb = (bytes) => `${(bytes / 1048576).toFixed(1)} MB`;

async function openPhones() {
  const req = ++sheetReq;
  const [app, devs] = await Promise.all([getJSON('api/app'), getJSON('api/devices')]);
  if (!app || !devs || staleSheet(req, 'phones')) return;
  clearTimeout(pairTimer);
  pairTimer = 0;
  const acts = h('div', { class: 'pacts' });
  const block = h('div', { class: 'pblock' });
  if (app.available) {
    block.append(h('p', { class: 'usage-note' }, `Android ${app.version} (${mb(app.size)})`));
    acts.append(h('a', { class: 'btn tonal sl', href: 'api/app/seimei.apk', download: 'seimei.apk' }, 'Download the app'));
  } else block.append(h('p', { class: 'usage-note' }, 'Android APK not available on this server.'));

  const pairBtn = h('button', { class: 'btn filled sl', type: 'button' }, 'Pair a phone');
  const codeBox = h('div', { class: 'pcode', hidden: true });
  pairBtn.addEventListener('click', async () => {
    const r = await post('api/devices/pair', {}).catch((e) => {
      if (e.message === '403') snack(FRESH);
      return null;
    });
    if (!r) return;
    pairBtn.hidden = true;
    const left = h('p', { class: 'usage-note' });
    const copy = h('button', { class: 'btn text sl', type: 'button' }, 'Copy');
    copy.addEventListener('click', () => navigator.clipboard?.writeText(location.host).then(() => snack('Copied'), () => null));
    const addr = h('div', { class: 'paddr' }, h('code', null, location.host), copy);
    codeBox.replaceChildren(h('p', { class: 'usage-note' }, 'In the app, connect to'), addr,
      h('p', { class: 'usage-note' }, 'then type this code:'), h('b', null, r.code), left);
    codeBox.hidden = false;
    const tick = () => {
      const s = Math.round(r.expires - Date.now() / 1000);
      if (s <= 0 || !sheetOpen()) { pairTimer = 0; codeBox.hidden = true; pairBtn.hidden = false; return; }
      left.textContent = `Single-use, expires in ${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
      pairTimer = setTimeout(tick, 1000);
    };
    tick();
  });
  acts.append(pairBtn);
  block.append(acts, codeBox);

  const list = h('div', { class: 'alist' });
  for (const d of devs.devices) {
    const meta = h('div', { class: 'pmeta' }, h('span', null, `Paired ${when(d.created)}`));
    if (d.this) meta.append(h('span', null, 'This phone'));
    else if (d.used) meta.append(h('span', null, `Last seen ${when(d.used)}`));
    const un = h('button', { class: 'btn text danger sl', type: 'button' }, 'Unpair');
    un.addEventListener('click', async () => {
      if (!await ask({ headline: `Unpair ${d.name}?`, body: 'You will need a new pairing code to reconnect it.', confirm: 'Unpair', danger: true })) return;
      await post(`api/devices/${encodeURIComponent(d.id)}/revoke`, {}).catch(() => null);
      openPhones();
    });
    list.append(h('div', { class: 'prow' }, h('div', { class: 'ptext' }, h('b', null, d.name), meta), un));
  }
  sheet.body.replaceChildren(h('h2', { class: 'list' }, 'Phone app'), block,
    h('h3', { class: 'psec' }, 'Paired phones'), devs.devices.length ? list : h('p', { class: 'usage-note' }, 'None yet'));
  showSheet('phones');
}
