// The page: the stream from the server, the destinations, and the header and navigation rail around them.
import { $, h, button, svg, ICON } from './dom.js';
import { S, hooks, brand, applyBrand, clock, finePointer, viewing, closeView, keep, reduced, getJSON, setHello,
  createStream } from './core.js';
import { sheetOpen, closeSheet, sheetPop, segmented } from './ui.js';
import { render, onDelta, clearLive, addEvent, finishReplay, loadHistory, resetChat, autosize, waitingApprovals,
  toBottom, showLane, following, nearBottom, goToEvent, setCommands } from './chat.js';
import { setWorkers, setSessions, sheetEvent, sessionEvent, agentCounts, showAgents, pageOpen, sessionOpen, closePage,
  archOpen, closeArch, refreshPage, openPage, openThread, openDraft } from './agents.js';
import { setThreads, showThreads, threadsArchOpen, closeThreadsArch, openThreadsArch } from './threads.js';
import { showLibrary, setPanels, loadWatches } from './pages.js';
import { showSearch } from './search.js';
import { nav, renderDrawer, drawerOpen, closeDrawer, drawerPop } from './drawer.js';
import { setUsage, renderUsage } from './usage.js';
import { setTasks, loadTasks, renderTasks, tasksArchOpen, closeTasksArch } from './tasks.js';
import { account } from './account.js';
import './local.js';
import './voice.js';
import { artifactOpen, closeArtifact } from './artifact.js';
import { init as initTheme, phone as phoneTheme, applyServerTheme } from './theme.js';

for (const [id, path, size] of [['drawer-btn', ICON.menu, 24], ['search-btn', ICON.search, 22], ['talk', ICON.talk, 22],
  ['new-thread', ICON.newthread, 22], ['attach', ICON.attach, 22], ['send', ICON.send, 20]]) {
  $(id).append(svg(path, size));
}
$('quote').prepend(svg(ICON.reply, 16));
$('quote-x').append(svg(ICON.close, 16));
document.querySelector('#fp-card .badge').append(svg(ICON.passkey, 22));

let lastId = 0, replayingReset = false, commandsLoaded = false, commandsInFlight = false;
function loadCommands() {
  if (commandsLoaded || commandsInFlight) return;
  commandsInFlight = true;
  getJSON('api/commands').then((data) => {
    const list = Array.isArray(data) ? data : data?.commands;
    if (Array.isArray(list)) { setCommands(list); commandsLoaded = true; }
  }).finally(() => { commandsInFlight = false; });
}
let raw = [];
const KEEP_CHAT = 300, KEPT_FOR = 4 * 3600e3;
const saveChat = () => keep.later('chat', () => ({ events: raw.slice(-KEEP_CHAT), at: Date.now() }), S.session.busy ?
  5000 : 2500);

const TABS = ['chat', 'trajectory', 'tasks', 'search', 'threads', 'agents', 'library', 'usage', 'settings'];
const TITLES = { trajectory: 'Trajectory', tasks: 'Tasks', search: 'Search', threads: 'Side threads', agents: 'Agents',
  library: 'Library', usage: 'Usage', settings: 'Settings' };
const titleFor = (tab) => (tab === 'chat' ? brand() : TITLES[tab]);
const pages = Object.fromEntries(TABS.map((t) => [t, $(t === 'chat' ? 'log' : t === 'tasks' ? 'tasks-page' : t)]));
const SHOW = {
  trajectory: () => showLane('t'),
  tasks: () => { ensureTasks(); renderTasks(); },
  search: showSearch, threads: showThreads, agents: showAgents,
  library: () => showLibrary(),
  usage: renderUsage,
};

const laneSeg = segmented({
  values: ['c', 't'], value: 'c', labelOf: (v) => (v === 'c' ? 'Chat' : 'Trajectory'), ariaLabel: 'Chat lane', cls:
    'lane-seg',
  onChange: (v) => showLane(v),
});
$('lane-seg').append(laneSeg);
function syncLaneSeg() {
  const cur = S.tab === 'trajectory' || S.lane === 't' ? 't' : 'c';
  for (const b of laneSeg.children) {
    const on = b.textContent === (cur === 't' ? 'Trajectory' : 'Chat');
    b.classList.toggle('on', on);
    b.setAttribute('aria-checked', String(on));
  }
  $('lane-seg').hidden = !(S.tab === 'chat' || S.tab === 'trajectory');
}

function show(tab) {
  if (tab === 'files' || tab === 'watches') { S.libraryView = tab; tab = 'library'; }
  if (!TABS.includes(tab)) tab = 'chat';
  if (pageOpen()) closePage();
  const was = S.tab;
  S.tab = tab;
  S.lane = tab === 'trajectory' ? 't' : tab === 'tasks' ? 'k' : 'c';
  for (const t of TABS) pages[t].hidden = t !== tab;
  document.body.dataset.tab = tab;
  document.body.dataset.lane = S.lane;
  if (was && was !== tab && !reduced()) pages[tab].animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing:
    'linear(0, .241, .548, .757, .876, .938, .97, .986, .993, .997, 1)' });
  if (tab === 'chat') {
    showLane('c');
    if (was !== 'chat' && following()) requestAnimationFrame(toBottom);
  } else SHOW[tab]?.();
  chrome();
  lift();
  if (was && was !== tab && S.online) sendPresence();
}

let liftFrame = 0;
function lift() {
  const sc = pages[S.tab];
  const off = S.tab === 'chat' || S.tab === 'trajectory' ? !nearBottom(sc) : sc.scrollTop > 0;
  document.body.classList.toggle('lifted', off);
}
hooks.lift = lift;
function liftSoon() {
  if (!liftFrame) liftFrame = requestAnimationFrame(() => { liftFrame = 0; lift(); });
}
for (const t of TABS) pages[t].addEventListener('scroll', liftSoon, { passive: true });

function go(tab) {
  if (tab === S.tab) {
    pages[tab].scrollTo({ top: tab === 'chat' || tab === 'trajectory' ? pages[tab].scrollHeight : 0, behavior: reduced(
      ) ? 'auto' : 'smooth' });
    return;
  }
  if (tab === 'chat') {
    if (history.state?.tab) history.back();
    else { history.replaceState(null, '', location.pathname); show('chat'); }
    return;
  }
  if (S.tab === 'chat') history.pushState({ tab }, '', `#${tab}`);
  else history.replaceState({ tab }, '', `#${tab}`);
  show(tab);
}
hooks.goTab = go;

let afterPop = null;
function thenGo(run) { afterPop = run; history.back(); }
nav.go = (tab) => (pageOpen() ? thenGo(() => go(tab)) : go(tab));
nav.thread = openThread;
nav.agent = openPage;
nav.threadsArchive = () => {
  const openArch = () => { go('threads'); openThreadsArch(); };
  if (pageOpen()) thenGo(openArch);
  else openArch();
};
nav.chatEvent = (lane, id) => {
  const jump = () => requestAnimationFrame(() => goToEvent(lane, id));
  if (history.state?.tab) return thenGo(jump);
  go('chat');
  jump();
};
hooks.home = () => (pageOpen() ? thenGo(() => go('chat')) : go('chat'));
$('new-thread').addEventListener('click', () => openDraft());
$('search-btn').addEventListener('click', () => go('search'));
document.addEventListener('keydown', (e) => {
  if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey) return;
  const t = e.target;
  if (t && (t.matches?.('input, textarea, select, [contenteditable="true"]') || t.isContentEditable)) return;
  if (sheetOpen() || drawerOpen() || artifactOpen() || viewing() || pageOpen()) return;
  e.preventDefault();
  go('search');
  requestAnimationFrame(() => $('search').querySelector('input')?.focus());
});

function openFromHash(hash) {
  const th = hash.match(/^#thread=(.+)$/)?.[1];
  if (th) { openThread(decodeURIComponent(th)); return true; }
  const wk = hash.match(/^#worker\/(.+)$/)?.[1];
  if (wk) { openPage('worker', decodeURIComponent(wk)); return true; }
  const ss = hash.match(/^#session\/(.+)$/)?.[1];
  if (ss) { openPage('session', decodeURIComponent(ss)); return true; }
  return false;
}

window.addEventListener('popstate', () => {
  const run = afterPop;
  afterPop = null;
  if (viewing()) closeView(true);
  else if (artifactOpen()) closeArtifact(true);
  else if (sheetPop()) {}
  else if (sheetOpen()) closeSheet(true);
  else if (drawerPop()) {}
  else if (pageOpen() && !history.state?.spage) {
    closePage();
    if (!openFromHash(location.hash)) {
      const tab = location.hash.slice(1) || 'chat';
      if (TABS.includes(tab) && tab !== S.tab) show(tab);
    }
  } else if (pageOpen()) {}
  else if (archOpen() && !history.state?.arch) closeArch();
  else if (tasksArchOpen() && !history.state?.tarch) closeTasksArch();
  else if (threadsArchOpen() && !history.state?.tarchive) closeThreadsArch();
  else if (!openFromHash(location.hash)) show(location.hash.slice(1) || 'chat');
  chrome();
  run?.();
});

document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (viewing()) closeView();
  else if (artifactOpen()) closeArtifact();
  else if (sheetOpen()) closeSheet();
  else if (drawerOpen()) closeDrawer();
});

const chatInView = () => S.tab === 'chat' && !pageOpen() && !document.hidden;
hooks.seimeiNewsCount = () => (chatInView() ? 0 : (S.unread || 0) + waitingApprovals().length);
hooks.seimeiAttnCount = () => (chatInView() ? 0 : waitingApprovals().length);
hooks.seimeiNews = () => hooks.seimeiNewsCount() > 0;

function chrome() {
  const { asks, failed } = agentCounts();
  let s = 'idle', text = '';
  if (S.tab === 'chat') ({ s, text } = S.status);
  if (S.tab !== 'chat' && !S.online && S.awaySince) { s = 'away'; text = `Offline since ${clock(S.awaySince / 1000)}`; }
  if (chatInView()) S.unread = 0;
  $('title').textContent = titleFor(S.tab);
  $('talk').hidden = !(S.voice && !S.onCall && S.tab === 'chat');
  $('status').dataset.s = s;
  $('status-text').textContent = text;
  $('status').hidden = !text || (S.tab === 'chat' && (s === 'idle' || s === 'working'));
  syncLaneSeg();
  renderDrawer();
}
hooks.chrome = chrome;

let renderFrame = 0;
function renderSoon() {
  if (renderFrame) return;
  renderFrame = requestAnimationFrame(() => { renderFrame = 0; render(); });
}
if (!finePointer) {
  const composer = $('composer');
  composer.addEventListener('focusin', () => document.body.classList.add('typing'));
  composer.addEventListener('focusout', () => document.body.classList.remove('typing'));
}

function handle(ev) {
  if (ev.id) {
    if (ev.id <= lastId) return;
    lastId = ev.id;
    addEvent(ev, replayingReset);
    raw.push(ev);
    if (raw.length > 2 * KEEP_CHAT) raw = raw.slice(-KEEP_CHAT);
    saveChat();
    if (!replayingReset && !chatInView() && ev.lane !== 't' && /^(assistant|approval|worker|image|file|artifact)$/.test(
      ev.type)) S.unread = (S.unread || 0) + 1;
    renderSoon();
  } else if (ev.type === 'reset') {
    replayingReset = true;
    lastId = 0;
    raw = [];
    resetChat();
    saveChat();
    render();
  } else if (ev.type === 'state') {
    if (replayingReset) { replayingReset = false; finishReplay(); }
    S.session = ev;
    if (!ev.busy) clearLive();
    render();
  } else if (ev.type === 'delta') onDelta(ev.text, ev.lane, ev.re);
  else if (ev.type === 'workers') setWorkers(ev);
  else if (ev.type === 'w') sheetEvent(ev);
  else if (ev.type === 's') sessionEvent(ev);
  else if (ev.type === 'usage') setUsage(ev);
  else if (ev.type === 'sessions') setSessions(ev.list);
  else if (ev.type === 'tasks') setTasks(ev);
  else if (ev.type === 'threads') setThreads(ev);
  else if (ev.type === 'panels') setPanels(ev.panels);
  else if (ev.type === 'theme') phoneTheme(ev);
}

let tasksStale = false;
function ensureTasks() {
  if (!tasksStale) return;
  tasksStale = false;
  loadTasks();
}
hooks.ensureTasks = ensureTasks;

function sendPresence() {
  const view = document.hidden ? 'hidden' : (sessionOpen() ? 'session' : (pageOpen() ? 'agents' : S.tab));
  fetch('api/presence', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({
    view }), keepalive: document.hidden }).catch(() => null);
}
hooks.presence = () => { if (S.online) sendPresence(); };
const syncHidden = () => document.documentElement.classList.toggle('doc-hidden', document.hidden);
const syncBlur = () => document.documentElement.classList.toggle('doc-blur', !document.hasFocus());
syncHidden();
syncBlur();
window.addEventListener('blur', syncBlur);
window.addEventListener('focus', syncBlur);

const stream = createStream({
  getAfter: () => lastId,
  onEvent: handle,
  onOpen: () => {
    replayingReset = false;
    tasksStale = true;
    if (S.tab === 'tasks') ensureTasks();
    refreshPage();
    if (!commandsLoaded) loadCommands();
    sendPresence();
    hooks.flushPending?.();
    render();
  },
  onLost: () => render(),
  onAway: () => render(),
  onAuthFail: () => location.reload(),
  onHidden: () => { sendPresence(); keep.flush(); },
  onVisible: () => {
    sendPresence();
    navigator.serviceWorker?.getRegistration().then((r) => r?.getNotifications()).then((ns) => ns?.forEach((n) =>
      n.close())).catch(() => null);
  },
  onPageHide: () => keep.flush(),
});
navigator.serviceWorker?.addEventListener('message', (e) => { if (e.data?.thread) openThread(e.data.thread); });
$('retry').addEventListener('click', () => stream.retryNow());

function waitToRetry(ms) {
  return new Promise((ok) => {
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      clearTimeout(t);
      document.removeEventListener('visibilitychange', onWake);
      window.removeEventListener('online', onWake);
      ok();
    };
    const onWake = () => { if (!document.hidden && navigator.onLine !== false) finish(); };
    const t = setTimeout(finish, ms);
    document.addEventListener('visibilitychange', onWake);
    window.addEventListener('online', onWake);
  });
}

async function start() {
  const copy = keep.read('chat');
  const kept = copy && Date.now() - (copy.at || 0) < KEPT_FOR ? copy.events : null;
  if (kept?.length) {
    raw = kept;
    loadHistory({ events: kept });
    lastId = kept.at(-1).id;
    show(location.hash.slice(1) || 'chat');
    render();
  }
  const url = kept?.length ? 'api/history?limit=0' : 'api/history?limit=200';
  account();
  getJSON('api/hello').then(setHello);
  let res = await fetch(url).catch(() => null);
  let startWait = 2000;
  while (!kept?.length && !res?.ok && res?.status !== 401) {
    stream.lost();
    await waitToRetry(document.hidden || navigator.onLine === false ? 60000 : Math.round(startWait * (0.8 + Math.random(
      ) * 0.4)));
    startWait = Math.min(startWait * 2, 30000);
    if (document.hidden || navigator.onLine === false) continue;
    res = await fetch(url).catch(() => null);
  }
  if (res?.status === 401) return location.reload();
  const r = res?.ok ? await res.json() : null;
  if (r && kept?.length && (r.last < lastId || r.last - lastId > KEEP_CHAT)) {
    keep.drop('chat');
    return location.reload();
  }
  if (r) {
    if (r.name) applyBrand(r.name);
    if (Array.isArray(r.commands)) { setCommands(r.commands); commandsLoaded = true; }
    if (r.harnesses) setHello(r);
    applyServerTheme(r.theme || null);
    if (!kept?.length) { loadHistory(r); lastId = r.last; raw = r.events; saveChat(); }
    S.session = r.state;
    setWorkers({ list: r.workers, total: r.workers.length });
    if (r.threads) setThreads(r.threads);
    if (Array.isArray(r.panels)) setPanels(r.panels);
    else loadWatches();
    loadTasks();
  }
  autosize();
  const hash = location.hash, isDeep = /^#(thread=|worker\/|session\/)/.test(hash);
  if (!kept?.length || isDeep) show(isDeep ? 'chat' : hash.slice(1) || 'chat');
  if (isDeep) openFromHash(hash);
  render();
  stream.setReady();
  stream.connect();
}

initTheme();
start();
