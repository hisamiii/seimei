// App shell and views: single-header chat, expanded/modal navigation rail, tasks, watches, files, search, usage, settings.
import {
  $, h, setKids, button, btn, svg, onActivate, groupHead, ICON, S, api, post, put, hooks, brand, createStream,
  enc, ls, groupBy, groupByDay, harnessList, harnessOf, harnessClean, harnessCap, relTime, when, fmtDay, fmtTime, dur,
  formatBytes, fmtPct, fmtUsd, fmtTok, passkey, unb64, initTheme, applyServerTheme, phoneTheme,
  availableThemes, themeFile, themeTokens, setThemeVars, themePrefs, setTheme, isDarkTheme,
  phoneSeed, seedOf, onTheme, setPresence,
} from './core.js';
import {
  mdInline, imgEl, fileEl, overlay, ring, sheet, showSheet, closeSheet, sheetOpen, sheetPop,
  sheetMenu, segmented, m3Switch, ask, snack, emptyCard, createArchiveView, wearShape, archRow,
  viewing, viewPop, closeView, artifactOpen, artifactPop, closeArtifact, bootChat, handleChatSse,
  getLastId, setOnlineState, syncFpCard, navCallbacks, dismissSlash, resizeInput, nearEnd, toEnd,
  goToEvent, renderAgents, renderThreads, openDraftThread, openWorker, openSession,
  openThread, pageOpen, activePage, subpagePop, agentsPop, closeActiveSubpage, harnessPicker,
} from './chat.js';
import { initMic, initVoice } from './voice.js';

const [tasksEl, searchEl, usageEl, setEl] = [
  'tasks', 'search', 'usage', 'settings',
].map($);
const WATCH_IC = { time: ICON.time, exits: ICON.term, reboot: ICON.reboot, ping: ICON.notify };
const SLOT_IC = { ask: ICON.ask, review: ICON.review, run: ICON.pulse, done: ICON.check };
const T = { view: ls.get('seimei.tb.view', 'now'), more: false, paused: false, openDone: new Set() };
const stOf = (t) => t.state || (t.done ? 'done' : t.status || 'open');
const isDone = (t) => stOf(t) === 'done' || !!t.done;
const isRun = (t) => ['running', 'in_progress'].includes(stOf(t));
const stepDone = (s) => s.state === 'completed' || s.status === 'done';
const stepCur = (s) => s.state === 'in_progress' || s.status === 'in_progress';
const setDone = (t, done) => Object.assign(t, { done, state: done ? 'done' : 'open', status: done ? 'done' : 'open' });
const sec = (title, cls, meta, ...rows) => [
  groupHead(title, meta), h(`div.grp${cls === '.ask' ? '.needs' : ''}`, ...rows),
];

const archTasks = createArchiveView({
  stateKey: 'tarch', title: 'Archived tasks', placeholder: 'Search archived tasks...',
  async fetchItems() {
    return ((await api('api/tasks/archive?limit=500')).tasks || []).map((t) => ({
      ...t, _search: `${t.id || ''} ${t.title || ''} ${t.project || ''} ${t.owner || ''}`.toLowerCase(),
    }));
  },
  renderItems(body, list) {
    if (!list.length) return setKids(body, emptyCard(ICON.tasks, 'No archived tasks', 'Finished tasks appear here.'));
    setKids(body, ...groupByDay(list, (t) => t.done_at || t.updated || t.created).flatMap(([d, rs]) => sec(
      d, '', rs.length, ...rs.map((t) => taskRow(t, 'done', [t.project], { showTile: false, inList: true })),
    )));
  },
  onExit: () => renderTasks(),
});

async function tickTask(t, done) {
  const prev = isDone(t);
  setDone(t, done);
  renderTasks();
  try {
    await post(`api/tasks/${enc(String(t.id || '').replace(/^#/, ''))}/tick`, { done });
    snack(done ? 'Task done' : 'Task reopened', { action: 'Undo', onAction: () => tickTask(t, prev) });
  } catch { (setDone(t, prev), renderTasks(), snack("Couldn't update task")); }
}

function taskRow(t, kind, parts, { showTile = true, run = false, inList = false } = {}) {
  const [yours, done, steps] = [t.owner === 'you', isDone(t), t.steps || []];
  const doneN = steps.filter(stepDone).length;
  const pct = steps.length ? Math.round((doneN / steps.length) * 100) : 0;
  const lead = showTile && (kind === 'ask' || kind === 'review')
    ? h(`span.tt.${kind}`, { style: { '--me': wearShape(t.owner || t.id) } }, svg(SLOT_IC[kind], 20))
    : yours ? button(`tt you${done ? ' done' : ''}`, {
      role: 'checkbox', 'aria-checked': String(done), 'aria-label': `${done ? 'Reopen' : 'Tick off'} ${t.title}`,
      onClick: (e) => (e.stopPropagation(), tickTask(t, !done)),
    }, done && svg(ICON.check, 20))
      : inList ? h(`span.tt.slot.${kind}`, svg(SLOT_IC[kind] || ICON.openDot, 18)) : null;
  const bar = run && h('span.tb',
    h(`span.prog${steps.length ? '' : '.ind'}`, h('i', { style: { width: steps.length ? `${pct}%` : '35%' } })),
    steps.length > 0 && h('span.pn', `${doneN} of ${steps.length}`));
  const row = h(`div.tr.k-${kind}${inList ? '.in' : ''}${t.worker ? '.go' : ''}`, t.worker ? {
    role: 'button', tabIndex: 0, onClick: () => openWorker(t.worker), onKeydown: onActivate(() => openWorker(t.worker)),
  } : {}, lead, h('span.tx', h('span.tl', { html: mdInline(t.title || 'Untitled') }),
    h('span.ts-row', h('span.ts', { html: parts.filter(Boolean).map(mdInline).join(', ') }),
      inList && String(t.id || '').startsWith('#') && h('span.ref', t.id)), bar));
  if (yours && !done) {
    let [sx, dx] = [0, 0];
    row.addEventListener('touchstart', (e) => e.touches.length === 1 && (sx = e.touches[0].clientX), { passive: true });
    row.addEventListener('touchmove', (e) => sx && ((dx = Math.max(0, e.touches[0].clientX - sx)),
      dx > 12 && (row.style.transform = `translateX(${Math.min(120, dx)}px)`)), { passive: true });
    row.addEventListener('touchend', () => ((row.style.transform = ''),
      dx >= 96 && (navigator.vibrate?.(15), tickTask(t, true)), (sx = dx = 0)), { passive: true });
  }
  return row;
}

function renderTasks() {
  if (archTasks.isOpen()) return setKids(tasksEl, archTasks.root);
  const tasks = S.tasks || [];
  const validViews = ['now', 'all', 'watches'];
  if (!validViews.includes(T.view)) T.view = 'now';
  const parts = [segmented({
    values: validViews, value: T.view,
    labelOf: (v) => (v === 'now' ? 'Now' : v === 'all' ? 'All' : 'Watches'),
    ariaLabel: 'Tasks view',
    cls: 'seg sm fill',
    onChange: (v) => {
      T.view = v;
      ls.set('seimei.tb.view', v);
      renderTasks();
      if (v === 'watches') loadWatches();
    },
  })];
  if (T.view === 'watches') {
    parts.push(...watchNodes());
    return setKids(tasksEl, ...parts);
  }
  if (!tasks.length && !S.tasksArchived) {
    parts.push(emptyCard(ICON.tasks, 'No tasks',
      T.view === 'all' ? 'No tasks on the board yet.' : 'Tasks agents need from you appear here.'));
    return setKids(tasksEl, ...parts);
  }
  if (T.view === 'now') {
    const held = new Set((S.tasksProjects || []).filter((p) => p.paused).map((p) => p.name));
    const live = tasks.filter((t) => !isDone(t) && stOf(t) !== 'paused' && !held.has(t.project));
    const [asks, rev, yours, run] = [
      live.filter((t) => stOf(t) === 'asks'), live.filter((t) => stOf(t) === 'review'),
      live.filter((t) => t.owner === 'you' && stOf(t) === 'open'), live.filter(isRun),
    ];
    const seen = new Set();
    const next = live.filter((t) => stOf(t) === 'open' && t.owner !== 'you'
      && !seen.has(t.owner || '') && seen.add(t.owner || ''));
    const needsN = asks.length + rev.length + yours.length;
    if (needsN) {
      parts.push(...sec('Needs you', '.ask', needsN,
        ...asks.map((t) => taskRow(t, 'ask', [t.owner, 'question'])),
        ...rev.map((t) => taskRow(t, 'review', [t.owner, 'review'])),
        ...(T.more ? yours : yours.slice(0, 1)).map((t) => taskRow(t, 'you', ['your task'])),
        yours.length > 1 && !T.more && button('tmore sl', { onClick: () => ((T.more = true), renderTasks()) },
          `Show ${yours.length - 1} more`)));
    } else {
      const last = tasks.filter(isDone).sort((a, b) => (b.done_at || 0) - (a.done_at || 0))[0];
      const since = last?.done_at ? `Since ${fmtTime(last.done_at)}` : 'Nothing waiting';
      parts.push(h('div.allclear', h('span.shape', svg(ICON.check, 22)),
        h('span', h('b', 'All clear'), h('span', since))));
    }
    if (run.length) {
      parts.push(...sec('Running', '.run', run.length,
        ...run.map((t) => taskRow(t, 'run', [t.owner, (t.steps || []).find(stepCur)?.title],
          { showTile: false, run: true }))));
    }
    if (next.length) {
      parts.push(...sec('Up next', '', next.length,
        ...next.map((t) => taskRow(t, 'open', [t.owner], { showTile: false }))));
    }
  } else {
    const [openMap, pMeta] = [ls.get('seimei.tb.open', {}), new Map((S.tasksProjects || []).map((p) => [p.name, p]))];
    const [act, paused] = [[], []];
    groupBy(tasks, (t) => t.project || 'General')
      .forEach(([n, l]) => (pMeta.get(n)?.paused ? paused : act).push([n, l, pMeta.get(n)]));
    const pNodes = ([name, list, pm]) => {
      const [openL, doneL, isOpen, showD] = [
        list.filter((t) => !isDone(t)), list.filter(isDone), !!openMap[name], T.openDone.has(name),
      ];
      const out = [button(`prow sl${isOpen ? ' open' : ''}`, {
        'aria-expanded': String(isOpen),
        onClick: () => ((openMap[name] = !isOpen), ls.set('seimei.tb.open', openMap), renderTasks()),
      }, h('span.tx', h('span.tl', name),
        !isOpen && h('span.ts', `${openL.length} open${pm?.paused ? ', paused' : ''}`)), svg(ICON.down, 20))];
      if (isOpen) {
        if (doneL.length) {
          out.push(button('tmore in sl', {
            onClick: () => (showD ? T.openDone.delete(name) : T.openDone.add(name), renderTasks()),
          }, svg(ICON.check, 18), showD ? 'Hide done' : `${doneL.length} done`));
          if (showD) {
            doneL.forEach((t) => out.push(taskRow(t, 'done', [t.owner !== 'you' && t.owner, 'done'],
              { showTile: false, inList: true })));
          }
        }
        openL.forEach((t) => out.push(taskRow(t, isRun(t) ? 'run' : stOf(t) === 'asks' ? 'ask' : 'open',
          [t.owner === 'you' ? 'your task' : t.owner], { showTile: false, run: isRun(t), inList: true })));
      }
      return out;
    };
    if (act.length) parts.push(...act.map((p) => h('div.grp.board', ...pNodes(p))));
    if (paused.length) {
      parts.push(button('tall sl', {
        'aria-expanded': String(T.paused), onClick: () => ((T.paused = !T.paused), renderTasks()),
      },
      h('span', h('b', `${paused.length} paused project${paused.length === 1 ? '' : 's'}`),
        h('small', paused.map(([n]) => n).join(', '))), svg(ICON.down, 20)),
      T.paused && paused.map((p) => h('div.grp.board', ...pNodes(p))));
    }
    const doneTotal = (S.tasksArchived || 0) + tasks.filter(isDone).length;
    if (doneTotal) parts.push(archRow(`${doneTotal} done`, () => (archTasks.open(), renderTasks())));
  }
  setKids(tasksEl, ...parts);
}

async function loadTasks() {
  const d = await api('api/tasks').catch(() => null);
  if (d) {
    Object.assign(S, { tasks: d.tasks || [], tasksProjects: d.projects || [], tasksArchived: d.archived || 0 });
    renderTasks();
  }
}

const dueClock = (t) => (!t ? '' : new Date(t * 1000).toDateString() === new Date().toDateString()
  ? fmtTime(t) : `${new Date(t * 1000).toLocaleDateString([], { weekday: 'short' })} ${fmtTime(t)}`);
function parseWatches(panels) {
  const w = (panels || []).find((x) => x.id === 'watches');
  return w ? (w.sections || []).flatMap((s) => (s.items || []).map((it) => ({
    id: it.id, group: s.id, title: it.title, sub: it.subtitle, at: it.meta?.at, running: !!it.meta?.running,
  }))) : null;
}
async function loadWatches() {
  const d = await api('api/watches').catch(() => null);
  if (Array.isArray(d?.watches)) S.watches = d.watches;
  else {
    const w = parseWatches((await api('api/panels').catch(() => null))?.panels);
    if (w) S.watches = w;
  }
  if (S.tab === 'tasks' && T.view === 'watches') renderTasks();
}
function watchNodes() {
  const parts = [['time', 'Timers'], ['exits', 'On exit'], ['reboot', 'After reboot'], ['ping', 'Pings']]
    .flatMap(([g, title]) => {
      const rows = (S.watches || []).filter((w) => (w.group || 'ping') === g);
      return rows.length ? sec(title, '', rows.length, ...rows.map((w) => button(`agent sl ${w.running ? 'work' : 'done'}`, {
        onClick: () => sheetMenu(w.title, [{
          label: 'Remove', icon: ICON.trash, danger: true,
          async onClick() {
            const ok = await ask({
              title: `Remove "${w.title}"?`,
              body: 'The watch stops and seimei will not run its trigger.',
              ok: 'Remove', danger: true,
            });
            if (!ok) return;
            const rm = () => post('api/panels/watches/remove', { id: w.id }).catch(() => snack("Couldn't remove watch"));
            await post(`api/watches/${enc(w.id)}/remove`).catch(rm);
            S.watches = S.watches.filter((x) => x.id !== w.id);
            renderTasks();
          },
        }]),
      }, h(`span.tile${w.running ? '.sh.work' : '.done'}`, svg(WATCH_IC[g] || ICON.notify, 20)),
      h('span.tx', h('span.top', h('b', w.title), !!w.at && h('time', dueClock(w.at))),
        h('span.sub', [w.sub, w.every && `Every ${dur(w.every)}`].filter(Boolean).join(', ')))))) : [];
    });
  return parts.length ? parts : [emptyCard(ICON.time, 'No watches yet', 'Timers and triggers appear here.')];
}

let galleryCache = null;
let galleryLoading = false;
async function ensureGallery() {
  if (galleryCache || galleryLoading) return;
  galleryLoading = true;
  drawSearch(searchEl.querySelector('.search-res'));
  const res = await api('api/gallery').then((d) => d.items || []).catch(() => null);
  galleryLoading = false;
  if (res !== null) galleryCache = res;
  drawSearch(searchEl.querySelector('.search-res'), res === null);
}

const SR = { mode: 'messages', q: '', hits: [], more: false, t: 0 };
function renderSearch(focus = false) {
  let [segWrap, inp, res] = [
    searchEl.querySelector('.search-mode'), searchEl.querySelector('input'), searchEl.querySelector('.search-res'),
  ];
  if (!inp) {
    segWrap = h('div.search-mode');
    inp = h('input', {
      type: 'search', 'aria-label': 'Search', value: SR.q,
      onInput: () => {
        SR.q = inp.value;
        clearTimeout(SR.t);
        if (SR.mode === 'files') drawSearch(res);
        else SR.t = setTimeout(() => runSearch(), 250);
      },
      onKeydown: (e) => e.key === 'Enter' && (clearTimeout(SR.t), SR.mode === 'messages' ? runSearch() : drawSearch(res)),
    });
    res = h('div.search-res');
    setKids(searchEl, segWrap, h('div.asearch', svg(ICON.search, 18), inp), res);
  }
  setKids(segWrap, segmented({
    values: ['messages', 'files'], value: SR.mode,
    labelOf: (v) => (v === 'messages' ? 'Messages' : 'Files'),
    ariaLabel: 'Search mode',
    cls: 'seg sm fill',
    onChange: (v) => {
      SR.mode = v;
      renderSearch(false);
      if (v === 'messages' && SR.q.trim()) runSearch();
    },
  }));
  inp.placeholder = SR.mode === 'files'
    ? 'Filter files by name, caption, or sender...'
    : 'Search messages, projects, and agents...';
  if (focus) requestAnimationFrame(() => inp.focus());
  if (SR.mode === 'files' && !galleryCache) ensureGallery();
  else drawSearch(res);
}
async function runSearch(older = false) {
  if (SR.mode !== 'messages') return;
  const [q, res] = [SR.q.trim(), searchEl.querySelector('.search-res')];
  if (!q) return (Object.assign(SR, { hits: [], more: false }), drawSearch(res));
  const before = older && SR.hits.length ? `&before=${enc(SR.hits.at(-1).t)}` : '';
  const d = await api(`api/search?q=${enc(q)}${before}`).catch(() => null);
  if (d) Object.assign(SR, { hits: older ? [...SR.hits, ...(d.hits || [])] : (d.hits || []), more: !!d.more });
  else if (!older) Object.assign(SR, { hits: [], more: false });
  drawSearch(res);
}
function drawSearch(res, galleryErr = false) {
  if (!res) return;
  const q = SR.q.trim();
  if (SR.mode === 'files') {
    if (galleryLoading && !galleryCache) {
      return setKids(res, h('div.empty', h('span.loader', h('i')), h('span', 'Loading files...')));
    }
    if (galleryErr && !galleryCache) {
      return setKids(res, emptyCard(ICON.alert, "Couldn't load files", 'Check your connection and try again.'));
    }
    const all = galleryCache || [];
    if (!all.length) {
      return setKids(res, emptyCard(ICON.files, 'No files yet', 'Images and files shared in chat appear here.'));
    }
    const ql = q.toLowerCase();
    const list = ql ? all.filter((it) => `${it.name || ''} ${it.file || ''} ${it.caption || ''} ${it.from || ''}`
      .toLowerCase().includes(ql)) : all;
    if (!list.length) {
      return setKids(res, emptyCard(ICON.files, 'No matching files', `Nothing found for "${q}".`));
    }
    return setKids(res, ...groupByDay(list, (it) => it.t).flatMap(([day, items]) => {
      const [imgs, files] = [items.filter((x) => x.type === 'image'), items.filter((x) => x.type !== 'image')];
      return [
        groupHead(day),
        imgs.length > 0 && h('div.fgrid', imgs.map((im) => h('figure.fcard',
          imgEl(im.file, im.caption || im.name || 'image', ''),
          h('figcaption.fcap', im.caption || im.name || im.file)))),
        files.length > 0 && h('div.grp', files.map((f) => fileEl(f.file, f.name || f.file,
          [formatBytes(f.bytes), f.from].filter(Boolean).join(', ')))),
      ];
    }));
  }
  if (!q) return setKids(res, emptyCard(ICON.search, 'Search everything', 'Search messages, projects, and agents.'));
  if (!SR.hits.length) return setKids(res, emptyCard(ICON.search, 'No matches', `Nothing found for "${q}".`));
  const open = (hit) => (hit.in === 'thread' ? openThread(hit.log, { targetEvent: hit.id })
    : hit.in === 'worker' ? openWorker(hit.log, { targetEvent: hit.id }) : goToEvent(hit.id, hit.lane || 'c'));
  setKids(res, ...groupByDay(SR.hits, (x) => x.t).flatMap(([day, hits]) => sec(day, '', hits.length, ...hits.map((hit) => {
    const snip = (hit.parts || []).map((p, i) => (i % 2 ? `<mark>${mdInline(p)}</mark>` : mdInline(p))).join('');
    return button('agent sl', { onClick: () => open(hit) }, h('span.tx',
      h('span.top', h('b', hit.name || 'Chat'), h('time', fmtTime(hit.t))),
      h('span.sub', { html: `${hit.type === 'user' ? 'You: ' : ''}${snip}` })));
  }))), SR.more && button('older sl', { onClick: () => runSearch(true) }, 'Older matches'));
}

const U = {
  h: ls.get('seimei.usage-harness', ''), scope: 'day', cacheScope: 'day',
  cache: { t: 0, today: null, cost: null }, all: false, open: new Set(),
};
const tone = (u) => (Number(u || 0) >= 0.9 ? 'bad' : Number(u || 0) >= 0.8 ? 'warn' : 'ok');
const winList = (o) => o?.pools?.[0]?.windows
  || (Array.isArray(o?.windows) ? o.windows : Object.values(o?.windows || {}));
const primaryUsageWindow = (u) => (!u ? null
  : u.windows?.five_hour || winList((U.h && u.by_harness?.[U.h]) || u)[0] || null);
async function loadUsage(refresh = false) {
  if (!refresh && Date.now() - U.cache.t < 15000 && U.cache.today) return renderUsage();
  const [u, today, cost] = await Promise.all([
    api(`api/usage${refresh ? '?refresh=1' : ''}`).catch(() => S.usage),
    api('api/usage/today').catch(() => U.cache.today),
    api('api/cost').catch(() => U.cache.cost),
  ]);
  if (u) S.usage = u;
  U.cache = { t: Date.now(), today, cost };
  renderUsage();
  renderDrawer();
}
const heroRow = (lbl, val, trLbl, trVal) => h('div.uybtn',
  h('div.col', h('span.uylbl', lbl), h('span.uyval', val)),
  h('div.ustrail', h('small', trLbl), h('b', trVal)));

function renderUsage() {
  const u = S.usage || {};
  const hs = u.order?.length ? u.order
    : Object.keys(u.by_harness || {}).length ? Object.keys(u.by_harness) : harnessList().map((x) => x.id);
  if (!U.h || (hs.length && !hs.includes(U.h))) U.h = hs[0] || '';
  const [hu, hCost, hToday] = [
    (U.h && u.by_harness?.[U.h]) || u, (U.h && U.cache.cost?.by_harness?.[U.h]) || U.cache.cost || {},
    (U.h && U.cache.today?.by_harness?.[U.h]) || U.cache.today || {},
  ];
  const wkLbl = hu.week_label || hToday.week_label || '7 days';
  const scope = (val, lbl, fn) => segmented({
    values: ['day', 'week'], value: val, labelOf: (v) => (v === 'day' ? 'Today' : wkLbl),
    ariaLabel: lbl, cls: 'seg sm', onChange: fn,
  });
  const parts = [];
  if (hs.length > 1) {
    parts.push(harnessPicker({
      value: U.h, ariaLabel: 'Usage harness',
      onChange: ({ harness }) => {
        if (harness === U.h) return;
        U.h = harness;
        ls.set('seimei.usage-harness', harness);
        renderUsage();
        renderDrawer();
      },
    }).el);
  }
  const qRows = winList(hu).map((w) => {
    const [pct, rem, t] = [
      Math.min(100, Math.round(Number(w.utilization || 0) * 100)),
      w.resets_at ? Math.max(0, w.resets_at - Date.now() / 1000) : 0, tone(w.utilization),
    ];
    return h(`div.uqrow${t !== 'ok' ? `.${t}` : ''}`,
      h('div.uqtitle', w.label || w.window || 'Window'),
      h('div.uqpct', h('strong', `${pct}%`), h('span', 'used')),
      h('div.ubar', h('span.ufill', { style: { width: `${pct}%` } }), h('span.urest')),
      h('div.uqsub', h('span', rem ? `Resets in ${dur(rem)}` : ''), h('span', dueClock(w.resets_at))));
  });
  parts.push(h('section.usec', h('div.grp', ...qRows),
    h('div.ufoot', h('span'), button('urefresh sl', { onClick: () => loadUsage(true) }, 'Refresh'))));

  const sessions = hToday[U.scope] || hToday.sessions || [];
  const split = hToday[U.scope === 'week' ? 'week_split' : 'day_split'];
  const agUsd = sessions.reduce((a, s) => a + Number(s.usd || 0), 0);
  const yoursUsd = Number(split?.yours_usd ?? sessions.filter((s) => s.who === 'yours')
    .reduce((a, s) => a + Number(s.usd || 0), 0));
  const agentsUsd = Number(split?.agents_usd ?? Math.max(0, agUsd - yoursUsd));
  const sessRows = (U.all ? sessions : sessions.slice(0, 5)).map((s) => {
    const [k, tok] = [s.id || s.name, s.tokens || {}];
    const [open, tot] = [U.open.has(k), Number(tok.input || 0) + Number(tok.output || 0) + Number(tok.cache_read || 0)];
    return h('div',
      button('usbtn sl', {
        'aria-expanded': String(open), onClick: () => (open ? U.open.delete(k) : U.open.add(k), renderUsage()),
      },
      h('span.tile.sh.ustile', { style: { '--me': wearShape(k) } }, svg(ICON.pulse, 18)),
      h('span.tx', h('span.usname.trunc', s.name || s.id || 'Session')),
      h('span.ustrail', h('b', fmtUsd(s.usd)), h('small', `${fmtTok(tot)} tok`)), svg(ICON.down, 18)),
      open && h('div.usdetail',
        h('div.utok-grid', ...[['Input', tok.input], ['Cache read', tok.cache_read],
          ['Cache write', tok.cache_write], ['Output', tok.output]].map(([l, v]) => h('div.utok-cell',
          h('span', l), h('b', fmtTok(v))))),
        s.worker && btn('tonal sm', 'Open agent', () => openWorker(s.worker)),
        s.thread && btn('tonal sm', 'Open project', () => openThread(s.thread))));
  });
  parts.push(h('section.usec',
    h('div.usec-bar', h('h2.shd', 'Agents & sessions', h('span.pmeta', String(sessions.length))),
      scope(U.scope, 'Sessions scope', (v) => ((U.scope = v), renderUsage()))),
    h('div.usplit', h('span', `You ${fmtUsd(yoursUsd)}`), h('span', `Agents ${fmtUsd(agentsUsd)}`)),
    sessRows.length ? h('div.grp', ...sessRows)
      : emptyCard(ICON.time, 'No session usage yet', 'Usage appears after a session runs.')));

  if (hCost.day || hCost.week || hCost.all) {
    parts.push(h('section.usec', h('div.usec-head', h('h2.shd', 'API-equivalent')), h('div.grp',
      ...[[wkLbl, hCost.week], ['Today', hCost.day], ['All time', hCost.all]]
        .map(([l, o]) => heroRow(l, fmtUsd(o?.usd), 'Volume', `${fmtTok(o?.tokens || 0)} tok`)))));
  }
  const cache = hCost.cache?.[U.cacheScope] || hCost.cache?.today || hCost.cache;
  if (cache && (cache.hit_rate != null || cache.saved_usd != null)) {
    parts.push(h('section.usec',
      h('div.usec-bar', h('h2.shd', 'Cache'),
        scope(U.cacheScope, 'Cache scope', (v) => ((U.cacheScope = v), renderUsage()))),
      h('div.grp', heroRow('Hit rate', fmtPct(cache.hit_rate), 'Saved', fmtUsd(cache.saved_usd)))));
  }
  setKids(usageEl, ...parts);
}

// Settings, Theme picker, Server config, Activity log, Phone pairing, Push, Secrets.
const MODES = [['system', 'System'], ['light', 'Light'], ['dark', 'Dark']];
const PLUGINS = ['desktop', 'browser', 'music', 'queue', 'watch', 'peers'];
const ENUMS = {
  'theme.preset': ['', 'catppuccin', 'rose-pine', 'gruvbox', 'nord', 'material-you'],
  'theme.mode': ['', 'system', 'dark', 'light'],
  'approvals.dispatcher': ['', 'default', 'acceptEdits', 'auto', 'bypassPermissions'],
  'workers.permissions': ['auto', 'bypass', 'ask'],
  'asr.mode': ['transcribe', 'voice_note'],
};
const shTitle = (t) => h('h2.sheet-title', t);
const shSub = (t) => h('p.sheet-sub', t);
const displayConfigPath = (p) => {
  const raw = String(p || '').trim();
  if (!raw) return '';
  if (raw.includes('/tmp/') || raw.startsWith('/tmp') || raw.startsWith('/private/')) {
    return '~/.config/seimei/config.toml';
  }
  return raw.replace(/^\/(?:home|Users)\/[^/]+/, '~');
};
const sheetLoad = (title, viewName, run) => {
  setKids(sheet.body, shTitle(title), h('div.empty', h('span.loader', h('i'))));
  showSheet(viewName, { scroll: true });
  run().catch((e) => setKids(sheet.body, shTitle(title), h('p', e?.message || "Couldn't load.")));
};
const confirmPost = async (q, url, next) => (await ask(q))
  && (await post(url).catch(() => snack("Couldn't do that")), next());
const delList = (items, mapRow, empty = 'None yet') => (items.length ? h('div.grp', ...items.map((x) => {
  const [name, sub, act, q, url, next, cls = 'text'] = mapRow(x);
  return h('div.mopt', h('span', h('b', name), sub && h('small', sub)),
    btn(cls, act, () => confirmPost(q, url, next)));
})) : shSub(empty));

const fieldLabel = (k) => {
  const s = k.replace(/_/g, ' ');
  return s.replace(/^asr/, 'ASR').replace(/^[a-z]/, (c) => c.toUpperCase());
};
const enumLabel = (v) => {
  if (v === '') return 'Default';
  const s = v.replace(/[_-]/g, ' ').replace(/^[a-z]/, (c) => c.toUpperCase());
  return s.replace(/catppuccin/i, 'Catppuccin').replace(/rose pine/i, 'Rosé Pine')
    .replace(/material you/i, 'Material You').replace(/accept edits/i, 'Accept edits')
    .replace(/bypass permissions/i, 'Bypass permissions');
};
const sectionLabel = (k) => (k === 'asr' ? 'ASR' : k[0].toUpperCase() + k.slice(1));

let themeGen = 0;
async function themeTile(name, p) {
  const [f, d] = [await themeFile(name), isDarkTheme(p)];
  const prev = h('div.tprev.col',
    h('div.tub', 'ship it'), h('div', 'Deployed ', h('b', '0ea1eca'), '. Tests pass.'),
    h('div.tcard.col', h('div', 'Run ', h('code', 'deploy.sh'), '?'),
      h('div.tbt', h('span', 'Deny'), h('span.on', 'Allow'))));
  setThemeVars(prev, await themeTokens(name, d, p));
  const ph = phoneSeed();
  const from = ph?.from && !/^(sdk_|emulator|generic)/i.test(ph.from) ? ph.from : 'your phone';
  const sub = f.dynamic ? (ph ? `From ${from}'s wallpaper` : 'Custom color') : (f[d ? 'dark' : 'light']?.label || '');
  return button(`ttile${p.theme === name ? ' sel' : ''}`, {
    'aria-pressed': String(p.theme === name), onClick: () => setTheme({ theme: name }),
  }, prev, h('div.tlbl.col', h('b', f.name), h('span', sub)));
}
const [modN, modL] = [MODES.map(([m]) => m), Object.fromEntries(MODES)];
async function renderThemeSheet() {
  const [gen, p] = [++themeGen, themePrefs()];
  const [d, tiles] = [isDarkTheme(p), await Promise.all(availableThemes().map((n) => themeTile(n, p)))];
  let extra = null;
  if (p.theme === 'catppuccin') {
    const cat = await themeFile('catppuccin');
    const on = p.accent || cat.accent;
    extra = h('div.col', h('span.lab', 'Accent'), h('div.row.wrap',
      ...Object.entries(cat.accents[d ? 'dark' : 'light']).map(([n, t]) => button(`tdot${n === on ? ' on' : ''}`, {
        title: n, 'aria-label': `Accent ${n}`, style: { background: t.primary }, onClick: () => setTheme({ accent: n }),
      }))));
  } else if (p.theme === 'material-you' && !phoneSeed()) {
    const seed = seedOf(p);
    const inp = h('input', {
      type: 'color', value: seed, 'aria-label': 'Seed color',
      onChange: () => setTheme({ theme: 'material-you', seed: inp.value }),
    });
    extra = h('div.row.between', h('span.lab', 'Seed color'),
      h('label.tdot.tseed-dot.on', { style: { background: seed } }, inp));
  }
  if (gen !== themeGen || sheet.view !== 'theme') return;
  setKids(sheet.body, shTitle('Theme'), segmented({
    values: modN, value: p.mode, labelOf: (m) => modL[m], ariaLabel: 'Color mode', cls: 'seg sm fill',
    onChange: (mode) => setTheme({ mode }),
  }), h('div.tgrid', ...tiles), extra);
}
const openThemes = () => (showSheet('theme', { scroll: true }), renderThemeSheet());
onTheme(() => sheet.view === 'theme' && renderThemeSheet());

function renderFields(obj, pre, dirty) {
  return Object.entries(obj || {}).flatMap(([k, v]) => {
    const [path, labelText] = [pre ? `${pre}.${k}` : k, fieldLabel(k)];
    if (path === 'dispatcher.harness' || path === 'workers.harness') {
      const picker = harnessPicker({
        value: harnessClean(String(v ?? '')) || S.harnesses?.default || '',
        ariaLabel: labelText,
        onChange: ({ harness }) => {
          obj[k] = harness;
          dirty();
        },
      });
      return [h('div.lab.col', labelText, picker.el)];
    }
    if (v && typeof v === 'object' && !Array.isArray(v)) return renderFields(v, path, dirty);
    if (typeof v === 'boolean') {
      return [h('div.row.between', h('span', labelText), m3Switch(v, (c) => ((obj[k] = c), dirty()), labelText))];
    }
    if (ENUMS[path]) {
      const sel = h('select.sfield', { onChange: () => ((obj[k] = sel.value), dirty()) },
        ...ENUMS[path].map((o) => h('option', { value: o, selected: String(v ?? '') === o }, enumLabel(o))));
      return [h('label.lab.col', labelText, sel)];
    }
    const [arr, num] = [Array.isArray(v), typeof v === 'number'];
    const inp = h('input.sfield', {
      type: num ? 'number' : 'text', value: arr ? v.join(', ') : (v ?? ''),
      onInput: () => ((obj[k] = arr ? inp.value.split(',').map((s) => s.trim()).filter(Boolean)
        : num ? (inp.value === '' ? null : Number(inp.value)) : inp.value), dirty()),
    });
    return [h('label.lab.col', labelText, inp)];
  });
}

function renderAgentsConfig(agents, dirty) {
  const entries = Object.entries(agents && typeof agents === 'object' ? agents : {});
  if (!entries.length) {
    return h('p.sheet-sub', 'No agents configured. Add [agents.<name>] entries in config.toml.');
  }
  const textIn = (obj, k, ph = '', arr = false) => {
    const cur = Array.isArray(obj[k]) ? obj[k].join(', ') : (obj[k] ?? '');
    const inp = h('input.sfield', {
      value: cur, placeholder: ph,
      onInput: () => {
        obj[k] = arr ? inp.value.split(',').map((s) => s.trim()).filter(Boolean) : inp.value;
        dirty();
      },
    });
    return h('label.lab.col', fieldLabel(k), inp);
  };
  const chips = (obj, k, values) => {
    const wrap = h('div.hk-chips');
    const sync = () => [...wrap.children].forEach((b) => {
      const on = String(obj[k] || '') === b.dataset.v;
      b.classList.toggle('on', on);
      b.setAttribute('aria-pressed', String(on));
    });
    for (const v of values) {
      wrap.append(button(`hk-chip sl${String(obj[k] || '') === v ? ' on' : ''}`, {
        dataset: { v }, 'aria-pressed': String(String(obj[k] || '') === v),
        onClick: () => { obj[k] = v; dirty(); sync(); },
      }, h('span', v)));
    }
    return wrap;
  };
  return h('div.cfg-agents.col', ...entries.map(([name, raw]) => {
    const obj = raw && typeof raw === 'object' && !Array.isArray(raw) ? raw : {};
    const label = harnessClean(String(obj.label || name));
    const models = Array.isArray(obj.models) ? obj.models : [];
    const efforts = Array.isArray(obj.efforts) ? obj.efforts : [];
    const transport = h('details.box.cfg-transport', h('summary', 'Transport'),
      h('div.cfg-fields.col', textIn(obj, 'protocol', 'acp'), textIn(obj, 'command', 'agent binary'),
        textIn(obj, 'args', 'acp, ...', true)));
    const usage = h('details.box', h('summary', 'Usage hook'),
      h('div.cfg-fields.col', textIn(obj, 'usage_command', 'usage helper --json'),
        textIn(obj, 'usage_timeout_secs', '20'), textIn(obj, 'usage_ttl_secs', '120')));
    return h('div.cfg-agent.col', { dataset: { harness: name } },
      h('div.row.between', h('b', label), h('span.info-pill', name)),
      textIn(obj, 'label', name),
      models.length
        ? h('div.lab.col', 'Model', chips(obj, 'model', models))
        : textIn(obj, 'model', 'default model'),
      textIn(obj, 'models', 'model-a, model-b', true),
      efforts.length
        ? h('div.lab.col', 'Effort', chips(obj, 'default_effort', efforts))
        : null,
      textIn(obj, 'efforts', 'low, medium, high', true),
      textIn(obj, 'account_command', 'optional account helper path'),
      obj.account_command
        ? h('div.row.wrap.hk-account-note',
          h('span.info-pill.pri', 'Account cascade'),
          h('span.lab', 'Auto (best quota) or a named account from account_command'))
        : null,
      transport, usage);
  }));
}

function openConfigSheet() {
  sheetLoad('Server config', 'config', async () => {
    let data = await api('api/config');
    const st = { mode: 'form', dirty: false, draft: structuredClone(data.config || {}), toml: data.toml || '' };
    const [banner, body] = [h('div.sys', { hidden: true }), h('div.col')];
    const dirty = () => (st.dirty = true);
    const guard = () => !st.dirty || ask({ title: 'Discard unsaved changes?', ok: 'Discard', danger: true });
    sheet.beforeClose = guard;
    const draw = () => {
      const seg = segmented({
        values: ['form', 'toml'], value: st.mode, labelOf: (v) => (v === 'form' ? 'Form' : 'Raw TOML'),
        cls: 'seg sm fill',
        async onChange(v) {
          if (!(await guard())) return seg.setValue(st.mode);
          Object.assign(st, { dirty: false, mode: v });
          draw();
        },
      });
      if (st.mode === 'toml') {
        const ta = h('textarea.sfield.mono', {
          rows: 18, value: st.toml, onInput: () => ((st.toml = ta.value), dirty()),
        });
        setKids(body, ta);
      } else {
        setKids(body, ...Object.entries(st.draft).map(([s, val], i) => {
          if (s === 'agents') {
            return h('details.box', { open: false }, h('summary', 'Agents'), renderAgentsConfig(val, dirty));
          }
          if (s !== 'plugins') {
            return h('details.box', { open: i === 0 }, h('summary', sectionLabel(s)),
              h('div.cfg-fields.col', ...renderFields(val, s, dirty)));
          }
          const en = new Set(Array.isArray(val?.enabled) ? val.enabled : PLUGINS);
          return h('details.box', h('summary', 'Plugins'), h('div.row.wrap', ...PLUGINS.map((p) => {
            const b = button(`btn sm sl ${en.has(p) ? 'filled' : 'tonal'}`, {
              onClick: () => (en.has(p) ? en.delete(p) : en.add(p),
                (b.className = `btn sm sl ${en.has(p) ? 'filled' : 'tonal'}`), (val.enabled = [...en]), dirty()),
            }, p[0].toUpperCase() + p.slice(1));
            return b;
          })));
        }));
      }
      const save = btn('filled morph', 'Save', async () => {
        save.disabled = banner.hidden = true;
        try {
          data = await put('api/config', st.mode === 'toml' ? { toml: st.toml } : { config: st.draft });
          Object.assign(st, { draft: structuredClone(data.config || {}), toml: data.toml || '', dirty: false });
          Object.assign(banner, {
            className: `sys${data.restart_required ? ' warn' : ''}`,
            textContent: data.restart_required ? 'Saved. Restart to apply.' : 'Saved live.',
          });
          api('api/auth/me').then((me) => me.theme && applyServerTheme(me.theme)).catch(() => {});
        } catch (err) {
          Object.assign(banner, {
            className: 'sys error', textContent: err.data?.errors?.join(', ') || err.message || "Couldn't save",
          });
        }
        banner.hidden = save.disabled = false;
      });
      const red = data.meta?.redacted?.length;
      setKids(sheet.body, h('div', shTitle('Server config'),
        shSub([displayConfigPath(data.meta?.config_path), red && `${red} redacted`].filter(Boolean).join(', '))),
      seg, banner, body, h('div.sheet-foot', btn('text', 'Close', () => closeSheet()), save));
    };
    draw();
  });
}

function openAuditSheet() {
  sheetLoad('Activity log', 'audit', async () => {
    const calls = (await api('api/audit?limit=300')).calls || [];
    setKids(sheet.body, shTitle('Activity log'), ...(calls.length ? groupByDay(calls, (c) => c.t)
      .flatMap(([day, rs]) => [
        h('h3.shd', day),
        h('div.grp', ...rs.map((c) => {
          const det = h('pre.out', { hidden: true },
            typeof c.input === 'string' ? c.input : JSON.stringify(c.input, null, 2));
          return h('div.col', button('arow sl', { onClick: () => (det.hidden = !det.hidden) },
            h('span.row', h('time', fmtTime(c.t)), h('b', c.who || ''), h('span', c.tool || 'tool'),
              c.failed && h('span.tag.bad', 'Failed'))), det);
        })),
      ]) : [emptyCard(ICON.audit, 'No activity yet')]));
  });
}

function openPhoneSheet() {
  sheetLoad('Phone app', 'phone', async () => {
    const [appI, devI] = await Promise.all([api('api/app').catch(() => ({})), api('api/devices').catch(() => ({}))]);
    const pairBox = h('div.col', { hidden: true });
    let t = 0;
    const pairBtn = btn('filled morph', 'Pair a phone', async () => {
      clearInterval(t);
      try {
        const [r, tEl] = [await post('api/devices/pair'), h('small')];
        const tick = () => {
          const rem = Math.max(0, Math.round(r.expires - Date.now() / 1000));
          tEl.textContent = rem ? `Expires in ${Math.floor(rem / 60)}:${String(rem % 60).padStart(2, '0')}` : 'Expired';
          if (!rem) clearInterval(t);
        };
        tick();
        t = setInterval(tick, 1000);
        setKids(pairBox, h('div.box.row.between', h('code', location.host), btn('text sm', 'Copy', () => (
          navigator.clipboard?.writeText(location.host), snack('Copied')
        ))), h('div.pcode', r.code || ''), tEl);
        pairBox.hidden = false;
      } catch (e) { snack(e.message || "Couldn't pair phone"); }
    });
    setKids(sheet.body, shTitle('Phone app'),
      shSub(appI.available ? `Android ${appI.version || ''} (${formatBytes(appI.size)})` : 'No Android build yet.'),
      h('div.row.wrap', appI.available && h('a.btn.tonal.sl', {
        href: 'api/app/seimei.apk', download: 'seimei.apk',
      }, 'Download the app'), pairBtn), pairBox, h('h3.shd', 'Paired phones'),
      delList(devI.devices || [], (d) => [
        d.name || d.id, d.used ? `Last seen ${fmtDay(d.used)}` : 'Paired', 'Unpair',
        { title: `Unpair ${d.name || 'device'}?`, danger: true, ok: 'Unpair' },
        `api/devices/${enc(d.id)}/revoke`, openPhoneSheet, 'text danger',
      ], 'No paired phones'));
  });
}

function openNotificationsSheet() {
  sheetLoad('Notifications', 'notify', async () => {
    const { on, vapid } = await api('api/push/web').catch(() => ({}));
    const toggle = async () => {
      try {
        if (on) {
          await post('api/push/web', { off: true });
          const reg = await navigator.serviceWorker.getRegistration('./');
          await (await reg?.pushManager?.getSubscription())?.unsubscribe();
          snack('Notifications turned off');
        } else if ((await Notification.requestPermission()) === 'granted') {
          const reg = await navigator.serviceWorker.register('sw.js', { scope: './' });
          await navigator.serviceWorker.ready;
          const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: unb64(vapid) });
          await post('api/push/web', sub.toJSON());
          snack('Notifications enabled');
        } else snack('Permission denied');
      } catch (e) { snack(e.message || "Couldn't update notifications"); }
      openNotificationsSheet();
    };
    setKids(sheet.body, shTitle('Notifications'),
      shSub(on ? 'This browser notifies when something needs attention.'
        : 'Get notified in this browser when something needs attention.'),
      Notification.permission === 'denied' ? shSub('Notifications are blocked in browser settings.')
        : h('div.row', btn(on ? 'text' : 'filled morph', on ? 'Turn off' : 'Turn on', toggle)));
  });
}

function openSecretsSheet() {
  sheetLoad('Secrets', 'secrets', async () => setKids(sheet.body, shTitle('Secrets'),
    shSub('Secrets stay in private files on the server, never in chat.'),
    delList((await api('api/secrets')).secrets || [], (sc) => [
      sc.label ? `${sc.label} (${sc.name})` : sc.name, sc.t ? `Added ${fmtDay(sc.t)}` : '', 'Delete',
      { title: `Delete ${sc.name}?`, danger: true, ok: 'Delete' },
      `api/secrets/${enc(sc.name)}/delete`, openSecretsSheet,
    ], 'No secrets saved yet. When an agent asks for a key or token, a secret card appears in Chat and saves it here.')));
}

const opt = (ic, lbl, onClick, chev = true, danger = false) => button(`mopt sl${danger ? ' danger' : ''}`, { onClick },
  svg(ic, 22), h('span', lbl), chev && svg(ICON.chev, 20, 'chev'));
const grp = (title, items) => h('section', title && groupHead(title), h('div.grp', ...items));

function renderSettings() {
  const canPush = 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
  setKids(setEl,
    grp('Appearance', [opt(ICON.theme, 'Theme', openThemes)]),
    grp('Server', [
      opt(ICON.server, 'Server config', openConfigSheet),
      opt(ICON.audit, 'Activity log', openAuditSheet),
    ]),
    S.auth && grp('Device', [
      opt(ICON.phone, 'Phone app', openPhoneSheet),
      canPush && opt(ICON.notify, 'Notifications', openNotificationsSheet),
    ]),
    grp('Security', [
      S.auth && passkey.supported() && opt(ICON.passkey, 'Add passkey', async () => {
        const r = await passkey.register(passkey.deviceName());
        if (r.ok) (S.passkeys++, snack('Passkey added'));
        else if (!r.cancelled) snack(r.exists ? 'Passkey already exists' : "Couldn't add passkey");
      }),
      opt(ICON.key, 'Secrets', openSecretsSheet),
    ]),
    S.auth && grp(null, [opt(ICON.logout, 'Log out', () => confirmPost(
      { title: 'Log out?', body: 'Sign back in with password or passkey.', ok: 'Log out', danger: true },
      'api/auth/logout', () => location.reload()), false, true)]));
}

// App shell: single-header chat, 280px expanded rail or modal drawer, routing, SSE, boot.
const TABS = ['chat', 'traj', 'tasks', 'search', 'threads', 'agents', 'usage', 'settings'];
const PAGES = Object.fromEntries(TABS.map((t) => [t, $(t === 'chat' ? 'log' : t)]));
const TITLES = {
  traj: 'Trajectory', tasks: 'Tasks', search: 'Search', threads: 'Projects', agents: 'Agents',
  usage: 'Usage', settings: 'Settings',
};
const onBadge = (n) => (n > 99 ? '99+' : String(n));
const railMq = matchMedia('(min-width: 1080px)');
const isRail = () => railMq.matches;
const drawerOv = overlay({ wrap: $('drawer'), panel: $('drawer-nav'), stateKey: 'drawer', animOut: true });
const drawerOpen = () => !isRail() && drawerOv.isOpen();
let afterDrawer = null;

$('drawer-btn').prepend(svg(ICON.menu, 24));
setKids($('new-thread'), svg(ICON.plus, 18), h('span.newproj-lbl', 'New project'));

function renderDrawer() {
  if (!drawerOpen() && !isRail()) return;
  const open = activePage();
  const pick = (run) => (isRail() ? run() : ((afterDrawer = run), closeDrawer()));
  const item = (ic, label, { on = false, cls = '', trail = null, badge = 0, attn = false, run }) => button(
    `ditem sl${on ? ' on' : ''}${cls ? ` ${cls}` : ''}`, {
      'aria-current': on ? 'page' : undefined, onClick: () => pick(run),
    }, ic, h('span.lbl', label),
    badge > 0 && h(`i.nbadge${attn ? '.attn' : ''}`, onBadge(badge)), trail,
  );
  const tabItem = (ic, label, tab, extra = {}) => item(ic, label, {
    on: S.tab === tab && !open, run: () => goTab(tab), ...extra,
  });
  const section = (title, count, tab, active) => h('div.dsec',
    h('span.dsec-title', title),
    button(`dsec-act sl${active ? ' on' : ''}`, {
      'aria-label': `Open all ${title.toLowerCase()}`,
      onClick: () => pick(() => goTab(tab)),
    }, h('span', onBadge(count)), svg(ICON.chev, 16)));

  const liveThreads = S.threads.filter((t) => !t.archived);
  const topProjects = [...liveThreads].sort((a, b) => {
    const au = Number(a.unread || a.attn || 0) > 0 ? 1 : 0;
    const bu = Number(b.unread || b.attn || 0) > 0 ? 1 : 0;
    return bu - au || Number(b.updated || b.since || b.t || 0) - Number(a.updated || a.since || a.t || 0);
  }).slice(0, 3);

  const liveWorkers = S.workers.filter((w) => !w.archived && w.state !== 'released');
  const activeAgents = [
    ...liveWorkers.filter((w) => ['asking', 'running', 'starting'].includes(w.state)).map((w) => ({
      kind: 'worker', id: w.id, name: w.name || w.id, ask: w.state === 'asking',
      ts: Number(w.updated || w.since || 0), run: () => openWorker(w.id),
    })),
    ...S.sessions.filter((s) => !s.archived).flatMap((s) => {
      const ask = !!(s.question || s.ask || s.status === 'waiting');
      const work = !!(s.status === 'busy' || s.busy);
      if (!ask && !work) return [];
      const n = s.name || s.title || '';
      const name = n && !/^(vibe|dsh|\d+)$/i.test(n) ? n : (s.project || s.cwd?.split('/').pop() || `Session ${s.pid}`);
      return [{
        kind: 'session', id: String(s.pid), name, ask,
        ts: Number(s.since || s.active || 0), run: () => openSession(s.pid),
      }];
    }),
  ].sort((a, b) => Number(b.ask) - Number(a.ask) || b.ts - a.ts);
  const agentsAsking = activeAgents.filter((a) => a.ask).length;
  const agentsActive = activeAgents.length;
  const topAgents = activeAgents.slice(0, 3);
  const openKey = open ? `${open.kind}:${open.id}` : '';
  const liveTasks = (S.tasks || []).filter((t) => !isDone(t));
  const taskAsks = liveTasks.filter((t) => ['asks', 'review'].includes(stOf(t))
    || (t.owner === 'you' && stOf(t) === 'open')).length;
  const taskRuns = liveTasks.filter(isRun).length;

  setKids($('drawer-list'),
    tabItem(h('i.glyph', { 'aria-hidden': 'true' }), brand(), 'chat', { badge: S.unread }),
    section('Projects', liveThreads.length, 'threads',
      (S.tab === 'threads' && !open) || open?.kind === 'draft'),
    ...topProjects.map((t) => item(svg(ICON.thread, 20), t.name || t.id, {
      on: open?.kind === 'thread' && open.id === t.id,
      cls: `rail-sub${Number(t.unread || t.attn || 0) > 0 ? ' unread' : ''}`,
      badge: Number(t.unread || t.attn || 0),
      run: () => openThread(t.id),
    })),
    section('Agents', agentsActive, 'agents', S.tab === 'agents' && !open),
    ...topAgents.map((a) => item(
      svg(a.ask ? ICON.ask : ICON.agents, 20, a.ask ? 'ask' : 'work'),
      a.name,
      {
        on: openKey === `${a.kind}:${a.id}`, cls: 'rail-sub',
        badge: a.ask ? 1 : 0, attn: a.ask,
        trail: !a.ask && h('time', relTime(a.ts)),
        run: a.run,
      },
    )),
    tabItem(svg(ICON.tasks, 24), 'Tasks', 'tasks', {
      badge: taskAsks,
      attn: taskAsks > 0,
      trail: !taskAsks && taskRuns > 0 && h('time', `${taskRuns} run`),
    }),
    tabItem(svg(ICON.pulse, 24), 'Trajectory', 'traj'),
    tabItem(svg(ICON.search, 24), 'Search', 'search'));

  const w = primaryUsageWindow(S.usage);
  const pct = w ? Math.min(100, Math.max(0, Number(w.utilization || 0) * 100)) : 0;
  const uBtn = tabItem(ring(pct, 24), 'Usage', 'usage', { trail: w && h('time', fmtPct(w.utilization)) });
  uBtn.dataset.tone = !w ? '' : S.usage.status === 'rejected' ? 'bad' : tone(w.utilization);
  setKids($('drawer-foot'), uBtn, tabItem(svg(ICON.tune, 24), 'Settings', 'settings'));
}
hooks.drawer = renderDrawer;

const openDrawer = () => !isRail() && !pageOpen() && !sheetOpen() && !drawerOv.isOpen()
  && (drawerOv.open(), renderDrawer());
const runAfter = () => { const fn = afterDrawer; afterDrawer = null; fn?.(); };
const closeDrawer = () => {
  if (isRail() || !drawerOv.isOpen()) return;
  const had = !!history.state?.drawer;
  drawerOv.close();
  if (!had) runAfter();
};
$('drawer-btn').onclick = openDrawer;
$('drawer-scrim').onclick = closeDrawer;
railMq.addEventListener('change', () => isRail() && ((afterDrawer = null), drawerOv.finishClose(), renderDrawer()));

let swipe = null;
document.addEventListener('touchstart', (e) => {
  const ok = drawerOpen() || (!pageOpen() && !sheetOpen() && !viewing() && !artifactOpen());
  swipe = !isRail() && e.touches.length === 1 && ok
    ? { x: e.touches[0].clientX, y: e.touches[0].clientY, open: drawerOpen() } : null;
}, { passive: true });
document.addEventListener('touchmove', (e) => {
  if (!swipe || e.touches.length !== 1) return;
  const [dx, dy] = [e.touches[0].clientX - swipe.x, e.touches[0].clientY - swipe.y];
  if (Math.abs(dy) > Math.abs(dx) && Math.abs(dy) > 12) return (swipe = null);
  if (!swipe.open && dx > 56) ((swipe = null), openDrawer());
  else if (swipe.open && dx < -56) ((swipe = null), closeDrawer());
}, { passive: true });

const LANES = { c: 'chat', t: 'traj', k: 'tasks' };
function showLane(lane) {
  goTab(LANES[lane] || 'chat');
}

const updateLift = () => document.body.classList.toggle('lifted',
  S.tab === 'chat' ? !nearEnd() : PAGES[S.tab].scrollTop > 0);
TABS.forEach((t) => PAGES[t].addEventListener('scroll', updateLift, { passive: true }));

function updateTopBar() {
  const tab = S.tab;
  $('title').textContent = tab === 'chat' ? brand() : (TITLES[tab] || brand());
  $('talk').hidden = !(S.voice && !S.onCall && tab === 'chat');
  const st = $('status');
  const mode = !S.connected && S.offlineSince ? ['offline', 'Offline']
    : S.session.starting ? ['starting', 'Session starting...'] : null;
  st.hidden = !mode;
  if (mode) ((st.dataset.s = mode[0]), ($('status-text').textContent = mode[1]));
  const asks = S.workers.filter((w) => w.state === 'asking' && !w.archived).length;
  const n = asks + S.threads.reduce((a, t) => a + Number(t.unread || 0), 0) + (tab !== 'chat' ? S.unread : 0);
  const badge = $('drawer-badge');
  badge.hidden = !n;
  badge.textContent = onBadge(n);
  badge.classList.toggle('attn', asks > 0);
  renderDrawer();
}
hooks.status = updateTopBar;

const TAB_SHOW = {
  traj: () => requestAnimationFrame(() => { const p = PAGES.traj; p.scrollTop = p.scrollHeight; }),
  tasks: () => { renderTasks(); loadTasks(); },
  search: () => renderSearch(SR.mode === 'messages'), threads: renderThreads, agents: renderAgents,
  usage: () => loadUsage(), settings: renderSettings,
};

function goTab(tab, { push = true } = {}) {
  if (tab === 'watches') {
    T.view = 'watches';
    ls.set('seimei.tb.view', 'watches');
    goTab('tasks');
    loadWatches();
    return;
  }
  if (tab === 'files') {
    SR.mode = 'files';
    return goTab('search', { push });
  }
  if (!TABS.includes(tab)) tab = 'chat';
  if (pageOpen()) closeActiveSubpage(true);
  document.body.dataset.tab = S.tab = tab;
  S.lane = tab === 'traj' ? 't' : tab === 'tasks' ? 'k' : 'c';
  document.body.dataset.lane = S.lane;
  TABS.forEach((k) => (PAGES[k].hidden = k !== tab));
  updateTopBar();
  updateLift();
  setPresence(tab);
  if (push && location.hash !== `#${tab}`) {
    history.pushState({ tab }, '', tab === 'chat' ? location.pathname : `#${tab}`);
  }
  TAB_SHOW[tab]?.();
  if (tab === 'chat') requestAnimationFrame(toEnd);
}

$('new-thread').onclick = () => openDraftThread();
navCallbacks.openLane = showLane;

addEventListener('popstate', () => {
  if (viewPop() || artifactPop() || sheetPop()) return;
  if (drawerOv.pop()) return !drawerOv.isOpen() && runAfter();
  if (subpagePop() || agentsPop() || archTasks.pop()) return;
  applyHash(false);
});

function applyHash(push = false) {
  const s = location.hash.slice(1);
  const hit = [['thread=', 'threads', openThread], ['worker/', 'agents', openWorker],
    ['session/', 'agents', openSession]].find(([p]) => s.startsWith(p));
  if (hit) (goTab(hit[1], { push }), hit[2](decodeURIComponent(s.slice(hit[0].length))));
  else goTab(s || 'chat', { push });
}

document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    if (dismissSlash()) return;
    if (viewing()) closeView();
    else if (artifactOpen()) closeArtifact();
    else if (sheetOpen()) closeSheet();
    else if (drawerOpen()) closeDrawer();
  }
  if (e.key === '/' && !e.ctrlKey && !e.metaKey && !e.altKey) {
    const tag = document.activeElement?.tagName;
    if (['INPUT', 'TEXTAREA', 'SELECT'].includes(tag) || document.activeElement?.isContentEditable) return;
    if (!pageOpen() && !sheetOpen() && !viewing() && !artifactOpen()) (e.preventDefault(), goTab('search'));
  }
});

setInterval(() => !document.hidden && document.querySelectorAll('time.rel[data-ts]').forEach((el) => {
  const ts = Number(el.dataset.ts || 0);
  if (ts) el.textContent = el.dataset.fmt === 'when' ? when(ts) : relTime(ts);
}), 30000);
navigator.serviceWorker?.addEventListener('message', (e) => e.data?.thread && openThread(e.data.thread));

const SSE_MAP = {
  ping: () => {},
  workers: (ev) => (Object.assign(S, { workers: ev.list || [], workersTotal: ev.total || (ev.list || []).length }),
    renderAgents(), updateTopBar()),
  sessions: (ev) => ((S.sessions = ev.list || []), renderAgents(), updateTopBar()),
  threads: (ev) => (Object.assign(S, { threads: ev.list || [], threadsArchived: ev.archived || 0 }),
    renderThreads(), updateTopBar()),
  tasks: (ev) => (Object.assign(S, { tasks: ev.tasks || [], tasksProjects: ev.projects || [],
    tasksArchived: ev.archived || 0 }), renderTasks()),
  usage: (ev) => ((S.usage = ev), renderUsage(), renderDrawer()),
  panels: (ev) => {
    const w = parseWatches(ev.panels);
    if (w) {
      S.watches = w;
      if (S.tab === 'tasks' && T.view === 'watches') renderTasks();
    }
  },
  theme: phoneTheme,
  w: (ev) => hooks.workerEvent(ev),
  s: (ev) => hooks.sessionNudge(ev),
};

const stream = createStream({
  getAfter: getLastId,
  onStatus: (up) => (setOnlineState(up, () => stream.reconnect()), updateTopBar()),
  onEvent: (ev) => (SSE_MAP[ev.type] || handleChatSse)(ev),
});

async function boot() {
  await initTheme(true);
  const [me, hData] = await Promise.all([api('api/auth/me').catch(() => ({})), bootChat()]);
  Object.assign(S, {
    ...(me?.auth != null && { auth: !!me.auth }),
    ...(me?.passkeys != null && { passkeys: Number(me.passkeys || 0) }),
    ...(me?.name && { name: me.name }),
  });
  if (me?.theme || hData?.theme) applyServerTheme(me?.theme || hData?.theme);
  syncFpCard();
  applyHash(false);
  renderDrawer();
  stream.start();
  loadTasks();
  loadWatches();
  initMic({ input: $('input'), onResize: resizeInput });
  initVoice({ onCallChange: updateTopBar });
}
boot();
