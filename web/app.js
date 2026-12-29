// The page: the stream from the server, the three tabs, and the header and navigation bar around them.
import { $, S, hooks, brand, applyBrand, clock, finePointer, viewing, closeView, keep, reduced, getJSON, setHello } from './util.js';
import { render, onDelta, clearLive, addEvent, finishReplay, loadHistory, resetChat, autosize, waitingApprovals, toBottom, showLane, following, nearBottom, goToEvent, setCommands } from './chat.js';
import { setWorkers, setSessions, sheetEvent, sessionEvent, agentCounts, showAgents, pageOpen, sessionOpen, closePage, archOpen, closeArch, refreshPage, openPage, openThread, openDraft } from './agents.js';
import { setThreads, showThreads, threadsArchOpen, closeThreadsArch, openThreadsArch } from './threads.js';
import { showWatches, showFiles, setPanels, loadWatches } from './pages.js';
import { showSearch } from './search.js';
import { nav, renderDrawer, drawerOpen, closeDrawer, drawerPop } from './drawer.js';
import { setUsage, renderUsage } from './usage.js';
import { setTasks, loadTasks, renderTasks, tasksArchOpen, closeTasksArch } from './tasks.js';
import { account } from './account.js';
import './local.js';
import './voice.js';
import { sheetOpen, closeSheet, sheetPop } from './sheet.js';
import { artifactOpen, closeArtifact } from './artifact.js';
import { init as initTheme, phone as phoneTheme, applyServerTheme } from './theme.js';

let lastId = 0;
let replayingReset = false;
let commandsLoaded = false;
let commandsInFlight = false;
// Fallback when initial /api/history failed on an offline cached-chat boot; normal loads use history.commands once.
function ensureCommands() {
  if (commandsLoaded || commandsInFlight) return;
  commandsInFlight = true;
  getJSON('api/commands')
    .then((data) => {
      const list = Array.isArray(data) ? data : data?.commands;
      if (Array.isArray(list)) {
        setCommands(list);
        commandsLoaded = true;
      }
    })
    .catch(() => {})
    .finally(() => { commandsInFlight = false; });
}
// The chat's events as they came (the last KEEP_CHAT), kept in this browser for the next visit.
let raw = [];
const KEEP_CHAT = 300;
// An older copy is not drawn: a night brings about a thousand events, and drawing a copy only to reload it would flash.
const KEPT_FOR = 4 * 3600e3;
const saveChat = () => keep.later('chat', () => ({ events: raw.slice(-KEEP_CHAT), at: Date.now() }), S.session.busy ? 5000 : 2500);

// ---------- pages ----------

// The drawer's destinations; chat is home.
const TABS = ['chat', 'trajectory', 'tasks', 'search', 'threads', 'agents', 'watches', 'files', 'usage', 'settings'];
const TITLES = { trajectory: 'Trajectory', tasks: 'Tasks', search: 'Search', threads: 'Side threads', agents: 'Agents', watches: 'Watches', files: 'Files', usage: 'Usage', settings: 'Settings' };
const titleFor = (tab) => (tab === 'chat' ? brand() : TITLES[tab]);
const pages = Object.fromEntries(TABS.map((t) => [t, $(t === 'chat' ? 'log' : t === 'tasks' ? 'tasks-page' : t)]));
const SHOW = {
  trajectory: () => showLane('t'),
  tasks: () => { ensureTasks(); renderTasks(); },
  search: showSearch,
  threads: showThreads,
  agents: showAgents,
  watches: showWatches,
  files: showFiles,
  usage: renderUsage,
};

function show(tab) {
  if (!TABS.includes(tab)) tab = 'chat';
  if (pageOpen()) closePage();
  const was = S.tab;
  S.tab = tab;
  S.lane = tab === 'trajectory' ? 't' : tab === 'tasks' ? 'k' : 'c';
  for (const t of TABS) pages[t].hidden = t !== tab;
  document.body.dataset.tab = tab;
  document.body.dataset.lane = S.lane;
  // Top level: the new destination fades in; no slide between nav destinations
  if (was && was !== tab && !reduced()) pages[tab].animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: 'linear(0, .241, .548, .757, .876, .938, .97, .986, .993, .997, 1)' });
  if (tab === 'chat') {
    showLane('c');
    // Back at the bottom only if the reader was following when they left
    if (was !== 'chat' && following()) requestAnimationFrame(toBottom);
  } else SHOW[tab]?.();
  chrome();
  lift();
  if (was && was !== tab && S.online) sendPresence();
}

// The top bar fills with surface-container once its screen has moved off its rest (M3 app bars on scroll).
// Chat and Trajectory rest at their end; the other pages at their top.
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

// Chat is home: other pages sit one step of history above it, so the phone's back button returns to the chat.
function go(tab) {
  if (tab === S.tab) {
    pages[tab].scrollTo({ top: tab === 'chat' || tab === 'trajectory' ? pages[tab].scrollHeight : 0, behavior: reduced() ? 'auto' : 'smooth' });
    return;
  }
  if (tab === 'chat') {
    if (history.state?.tab) history.back();
    else {
      history.replaceState(null, '', location.pathname);
      show('chat');
    }
    return;
  }
  if (S.tab === 'chat') history.pushState({ tab }, '', `#${tab}`);
  else history.replaceState({ tab }, '', `#${tab}`);
  show(tab);
}
hooks.goTab = go;

// What runs once the history entry being left is gone (a page or the drawer closing, then where the user goes).
let afterPop = null;
function thenGo(run) {
  afterPop = run;
  history.back();
}

// Where the drawer's picks go.
nav.go = (tab) => (pageOpen() ? thenGo(() => go(tab)) : go(tab));
nav.thread = openThread;
nav.agent = openPage;
nav.threadsArchive = () => {
  const openArch = () => {
    go('threads');
    openThreadsArch();
  };
  if (pageOpen()) thenGo(openArch);
  else openArch();
};
// A search hit in the chat: back to the chat, then to the message once the chat has scrolled to where it was.
nav.chatEvent = (lane, id) => {
  const jump = () => requestAnimationFrame(() => goToEvent(lane, id));
  if (history.state?.tab) return thenGo(jump);
  go('chat');
  jump();
};
// The send sheet's Show: from a thread's page back to the chat.
hooks.home = () => (pageOpen() ? thenGo(() => go('chat')) : go('chat'));
$('new-thread').addEventListener('click', () => openDraft());

function openFromHash(hash) {
  const th = hash.match(/^#thread=(.+)$/)?.[1];
  if (th) {
    openThread(decodeURIComponent(th));
    return true;
  }
  const wk = hash.match(/^#worker\/(.+)$/)?.[1];
  if (wk) {
    openPage('worker', decodeURIComponent(wk));
    return true;
  }
  const ss = hash.match(/^#session\/(.+)$/)?.[1];
  if (ss) {
    openPage('session', decodeURIComponent(ss));
    return true;
  }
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
  // Closing a sheet over the page goes back to the page's own entry: the page stays.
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

// Single Escape dispatcher in z-order so stacked overlays close one layer at a time.
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape') return;
  if (viewing()) closeView();
  else if (artifactOpen()) closeArtifact();
  else if (sheetOpen()) closeSheet();
  else if (drawerOpen()) closeDrawer();
});

// ---------- header and drawer ----------

// News for the user in seimei's chat while it is out of view: the drawer's seimei count, and the badge on a thread page's back button.
const chatInView = () => S.tab === 'chat' && !pageOpen() && !document.hidden;
hooks.seimeiNewsCount = () => (chatInView() ? 0 : (S.unread || 0) + waitingApprovals().length);
hooks.seimeiAttnCount = () => (chatInView() ? 0 : waitingApprovals().length);
hooks.seimeiNews = () => hooks.seimeiNewsCount() > 0;

function chrome() {
  const { asks, failed } = agentCounts();
  let s = 'idle', text = '';
  if (S.tab === 'chat') ({ s, text } = S.status);
  // Away: the other pages show the last known state, and say so.
  if (S.tab !== 'chat' && !S.online && S.awaySince) {
    s = 'away';
    text = `Offline since ${clock(S.awaySince / 1000)}`;
  }
  if (chatInView()) S.unread = 0;
  $('title').textContent = titleFor(S.tab);
  // Keep internal harness slugs out of the main header.
  $('harness').hidden = true;
  $('harness').textContent = '';
  $('talk').hidden = !(S.voice && !S.onCall && S.tab === 'chat');
  $('status').dataset.s = s;
  $('status-text').textContent = text;
  // Idle and working go without saying in the chat (its working line shows a turn); only problems and asks show.
  $('status').hidden = !text || (S.tab === 'chat' && (s === 'idle' || s === 'working'));

  // The menu icon's attention badge: only genuine asks, failures, or waiting approvals.
  const chatAttn = S.tab !== 'chat' ? hooks.seimeiAttnCount() : 0;
  const attnCount = asks + failed + chatAttn;
  const badge = $('drawer-badge');
  badge.hidden = !attnCount;
  badge.textContent = attnCount > 99 ? '99+' : String(attnCount);
  badge.classList.toggle('attn', attnCount > 0);
  $('drawer-btn').setAttribute('aria-label', attnCount ? `Open menu, ${attnCount} needing attention` : 'Open menu');
  renderDrawer();
}
hooks.chrome = chrome;

let renderFrame = 0;
function renderSoon() {
  if (renderFrame) return;
  renderFrame = requestAnimationFrame(() => {
    renderFrame = 0;
    render();
  });
}

// The keyboard covers the bottom of a phone screen: short landscape hides the header while typing.
if (!finePointer) {
  const composer = $('composer');
  composer.addEventListener('focusin', () => document.body.classList.add('typing'));
  composer.addEventListener('focusout', () => document.body.classList.remove('typing'));
}

// ---------- stream ----------

function handle(ev) {
  if (ev.id) {
    if (ev.id <= lastId) return;
    lastId = ev.id;
    addEvent(ev, replayingReset);
    raw.push(ev);
    if (raw.length > 2 * KEEP_CHAT) raw = raw.slice(-KEEP_CHAT);
    saveChat();
    // seimei's count is for the conversation; the trajectory keeps its own.
    if (!replayingReset && !chatInView() && ev.lane !== 't' && /^(assistant|approval|worker|image|file|artifact)$/.test(ev.type)) {
      S.unread = (S.unread || 0) + 1;
    }
    renderSoon();
  } else if (ev.type === 'reset') {
    replayingReset = true;
    lastId = 0;
    raw = [];
    resetChat();
    saveChat();
    render();
  } else if (ev.type === 'state') {
    if (replayingReset) {
      replayingReset = false;
      finishReplay();
    }
    S.session = ev;
    if (!ev.busy) clearLive();
    render();
  } else if (ev.type === 'delta') {
    onDelta(ev.text, ev.lane, ev.re);
  } else if (ev.type === 'workers') {
    setWorkers(ev);
  } else if (ev.type === 'w') {
    sheetEvent(ev);
  } else if (ev.type === 's') {
    sessionEvent(ev);
  } else if (ev.type === 'usage') {
    setUsage(ev);
  } else if (ev.type === 'sessions') {
    setSessions(ev.list);
  } else if (ev.type === 'tasks') {
    setTasks(ev);
  } else if (ev.type === 'threads') {
    setThreads(ev);
  } else if (ev.type === 'panels') {
    setPanels(ev.panels);
  } else if (ev.type === 'theme') {
    phoneTheme(ev);
  }
}

// ---------- connection ----------

let source = null;
let retryTimer = 0;
let retryDelay = 2000;
let watchdogTimer = 0;
let hideTimer = 0;
let tasksStale = false;
let connGen = 0;
// Set once the page has its history (or the kept chat): before that, a stream from id 0 would replay the whole log.
let ready = false;
let awayTimer = 0;
let lastSeen = 0;
const SILENT = 75000;
const RESUME_STALE = 20000;
const GRACE = 8000;
const HIDE_SSE_MS = 15000;
const MAX_RETRY_MS = 60000;
let quietUntil = 0;

function jitter(ms) {
  return Math.round(ms * (0.8 + Math.random() * 0.4));
}

function clearWatchdog() {
  clearTimeout(watchdogTimer);
  watchdogTimer = 0;
}

function resetWatchdog() {
  clearWatchdog();
  if (document.hidden || !source) return;
  watchdogTimer = setTimeout(() => {
    watchdogTimer = 0;
    if (document.hidden || !source) return;
    if (Date.now() - lastSeen >= SILENT) {
      lost();
      connect();
    } else {
      resetWatchdog();
    }
  }, SILENT);
}

function ensureTasks() {
  if (!tasksStale) return;
  tasksStale = false;
  loadTasks();
}
hooks.ensureTasks = ensureTasks;

function suspendStream() {
  hideTimer = 0;
  if (!document.hidden || S.onCall || !source) return;
  connGen++;
  clearWatchdog();
  clearTimeout(retryTimer);
  retryTimer = 0;
  source.close();
  source = null;
  S.online = false;
}

// A phone pauses a background tab and its stream drops; that is not the server sleeping.
// Losses while hidden or during a quiet reconnect only count once that reconnect fails.
function lost() {
  clearWatchdog();
  if (S.online && !document.hidden && Date.now() > quietUntil) S.awaySince = Date.now();
  S.online = false;
  render();
  clearTimeout(awayTimer);
  awayTimer = setTimeout(render, 4500);
}

function scheduleReconnect(gen) {
  if (gen !== connGen || document.hidden || navigator.onLine === false) return;
  clearTimeout(retryTimer);
  const wait = jitter(retryDelay);
  retryDelay = Math.min(retryDelay * 2, MAX_RETRY_MS);
  retryTimer = setTimeout(connect, wait);
}

function connect() {
  if (!ready) return;
  if (document.hidden && !S.onCall) return;
  if (navigator.onLine === false) {
    lost();
    return;
  }
  clearTimeout(retryTimer);
  retryTimer = 0;
  clearTimeout(hideTimer);
  hideTimer = 0;
  const gen = ++connGen;
  source?.close();
  lastSeen = Date.now();
  const es = new EventSource(`api/stream?after=${lastId}&ping=45&cap=250`);
  source = es;
  resetWatchdog();
  es.onopen = () => {
    if (gen !== connGen) return;
    replayingReset = false;
    retryDelay = 2000;
    // The board's changes while away went by on the stream: refresh now if visible, else when Tasks opens.
    tasksStale = true;
    if (S.tab === 'tasks') ensureTasks();
    refreshPage();
    S.online = true;
    S.awaySince = null;
    lastSeen = Date.now();
    resetWatchdog();
    if (!commandsLoaded) ensureCommands();
    sendPresence();
    hooks.flushPending?.();
    render();
  };
  es.onmessage = (e) => {
    if (gen !== connGen) return;
    lastSeen = Date.now();
    resetWatchdog();
    handle(JSON.parse(e.data));
  };
  es.onerror = () => {
    if (gen !== connGen) return;
    lost();
    if (document.hidden && !S.onCall) {
      source?.close();
      source = null;
      return;
    }
    // The browser retries unless the server refused outright, and EventSource cannot see why: ask whether the session is still valid.
    if (es.readyState === EventSource.CLOSED) {
      const again = () => scheduleReconnect(gen);
      fetch('api/auth/me')
        .then((r) => {
          if (gen !== connGen) return;
          if (r.status === 401) location.reload();
          else again();
        })
        .catch(again);
    }
  };
}

// Back in front: reconnect quietly, and show the away card only if the server does not answer.
function resume() {
  if (S.online && source && Date.now() - lastSeen < RESUME_STALE) {
    resetWatchdog();
    return;
  }
  retryDelay = 2000;
  const since = Date.now();
  quietUntil = since + GRACE;
  S.awaySince = null;
  S.online = false;
  render();
  connect();
  setTimeout(() => {
    if (!S.online && !S.awaySince && !document.hidden) {
      S.awaySince = since;
      render();
    }
  }, GRACE);
}
function sendPresence() {
  const view = document.hidden ? 'hidden' : (sessionOpen() ? 'session' : (pageOpen() ? 'agents' : S.tab));
  fetch('api/presence', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ view }),
    keepalive: document.hidden,
  }).catch(() => null);
}
hooks.presence = () => { if (S.online) sendPresence(); };
const syncHidden = () => document.documentElement.classList.toggle('doc-hidden', document.hidden);
const syncBlur = () => document.documentElement.classList.toggle('doc-blur', !document.hasFocus());
syncHidden();
syncBlur();
window.addEventListener('blur', syncBlur);
window.addEventListener('focus', syncBlur);
document.addEventListener('visibilitychange', () => {
  syncHidden();
  // A hidden page is away: this browser's notifications (if on) take over until it shows again.
  sendPresence();
  if (document.hidden) {
    keep.flush();
    clearWatchdog();
    clearTimeout(retryTimer);
    retryTimer = 0;
    if (!S.onCall && source && !hideTimer) hideTimer = setTimeout(suspendStream, HIDE_SSE_MS);
    return;
  }
  clearTimeout(hideTimer);
  hideTimer = 0;
  resume();
  navigator.serviceWorker?.getRegistration().then((r) => r?.getNotifications()).then((ns) => ns?.forEach((n) => n.close())).catch(() => null);
});
window.addEventListener('pagehide', () => keep.flush());
window.addEventListener('online', () => {
  if (!document.hidden && ready && !S.online) {
    retryDelay = 2000;
    connect();
  }
});
window.addEventListener('pageshow', (e) => { if (e.persisted) resume(); });
// A tap on a thread's notification while the page is open (sw.js).
navigator.serviceWorker?.addEventListener('message', (e) => { if (e.data?.thread) openThread(e.data.thread); });
// Try now, on the away block: reconnect at once instead of waiting for the next retry.
$('retry').addEventListener('click', () => { retryDelay = 2000; connect(); });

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
  // The chat as last seen draws at once; the server then sends only what came since (the stream replays it).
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
  // Nothing kept and no history yet (the server asleep, the phone offline): back off until it comes.
  let startWait = 2000;
  while (!kept?.length && !res?.ok && res?.status !== 401) {
    lost();
    await waitToRetry(document.hidden || navigator.onLine === false ? MAX_RETRY_MS : jitter(startWait));
    startWait = Math.min(startWait * 2, 30000);
    if (document.hidden || navigator.onLine === false) continue;
    res = await fetch(url).catch(() => null);
  }
  if (res?.status === 401) return location.reload();
  const r = res?.ok ? await res.json() : null;
  if (r && kept?.length && (r.last < lastId || r.last - lastId > KEEP_CHAT)) {
    // Further behind than the chat keeps (or another server's log): the replay would replace it all, so start from the server's copy. The app does the same.
    keep.drop('chat');
    return location.reload();
  }
  if (r) {
    if (r.name) applyBrand(r.name);
    if (Array.isArray(r.commands)) {
      setCommands(r.commands);
      commandsLoaded = true;
    }
    if (r.harnesses) setHello(r);
    applyServerTheme(r.theme || null);
    if (!kept?.length) {
      loadHistory(r);
      lastId = r.last;
      raw = r.events;
      saveChat();
    }
    S.session = r.state;
    setWorkers({ list: r.workers, total: r.workers.length });
    if (r.threads) setThreads(r.threads);
    if (Array.isArray(r.panels)) setPanels(r.panels);
    else loadWatches();
    loadTasks();
  }
  autosize();
  // Deep links (#thread=, #worker/, #session/) open their page cleanly.
  const hash = location.hash;
  const isDeep = /^#(thread=|worker\/|session\/)/.test(hash);
  if (!kept?.length || isDeep) show(isDeep ? 'chat' : hash.slice(1) || 'chat');
  if (isDeep) openFromHash(hash);
  render();
  ready = true;
  connect();
}

initTheme();
start();
