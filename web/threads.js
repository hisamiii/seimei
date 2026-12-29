// Side threads: their list and archive, and the sheets of a thread's page (details, its model, send to seimei, make it a shikigami).
// The page itself is the agent page's (agents.js, kind 'thread').
import { $, S, hooks, brand, el, svg, at, home, humanEffort, humanModel, harnessModels, harnessEfforts, harnessItems, harnessLabel, createArchiveView, getJSON, snack, ICON } from './util.js';
import { sheet, showSheet, closeSheet, sheetSeg, sheetForm } from './sheet.js';
import { group, fromThread, postJSON, ARCH, openWorker, setArchived, threadRows, refreshRelativeTimes, pageFocused, nextRelativeDelay } from './agents.js';

// Two speech bubbles: a side conversation.
export const THR = 'M4.5 4.5h9A1.5 1.5 0 0 1 15 6v5.5A1.5 1.5 0 0 1 13.5 13H8.5L5 16v-3h-.5A1.5 1.5 0 0 1 3 11.5V6a1.5 1.5 0 0 1 1.5-1.5zM18 8.5h1.5A1.5 1.5 0 0 1 21 10v5.5a1.5 1.5 0 0 1-1.5 1.5H19v3l-3.5-3h-4A1.5 1.5 0 0 1 10 15.5V16';
const AGENTS = 'M6 4h3.5A1.5 1.5 0 0 1 11 5.5V9a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 9V5.5A1.5 1.5 0 0 1 6 4zM14.5 4H18a1.5 1.5 0 0 1 1.5 1.5V9A1.5 1.5 0 0 1 18 10.5h-3.5A1.5 1.5 0 0 1 13 9V5.5A1.5 1.5 0 0 1 14.5 4zM6 13.5h3.5A1.5 1.5 0 0 1 11 15v3.5A1.5 1.5 0 0 1 9.5 20H6a1.5 1.5 0 0 1-1.5-1.5V15A1.5 1.5 0 0 1 6 13.5zM14.5 13.5H18a1.5 1.5 0 0 1 1.5 1.5v3.5A1.5 1.5 0 0 1 18 20h-3.5a1.5 1.5 0 0 1-1.5-1.5V15a1.5 1.5 0 0 1 1.5-1.5z';
const cap = (t) => t.charAt(0).toUpperCase() + t.slice(1);

const page = $('threads');

// The open threads come on the stream (crates/core/src/workers/thread.rs thread_listing); all of them, archived too, from api/threads.
S.threadsArchived = 0;
S.threadsAll = null;
// The folder seimei last summoned in: where a shikigami made from a thread starts.
let cwd = '';

export function setThreads(ev) {
  S.threads = ev.list || [];
  S.threadsArchived = ev.archived || 0;
  threadRows(S.threads);
  if (S.tab === 'threads') {
    renderThreads();
    refreshAll();
  }
  hooks.chrome();
}

let fetched = 0;
async function refreshAll(force = false) {
  if (!force && Date.now() - fetched < 2000) return;
  fetched = Date.now();
  const r = await getJSON('api/threads');
  if (!r) return;
  S.threadsAll = r.threads;
  cwd = r.cwd || cwd;
  if (S.tab === 'threads') renderThreads();
}

export function threadSeen(id, last) {
  postJSON(`api/threads/${id}/seen`, { last });
}

// ---------- the list, and its archive ----------

const arch = createArchiveView({
  stateKey: 'tarchive',
  backLabel: 'Back to side threads',
  searchLabel: 'Search the archived threads',
  container: page,
  items: () => (S.threadsAll || []).filter((t) => t.archived).map(fromThread),
  match: (x, q) => x.find.some((f) => f && f.toLowerCase().includes(q)),
  renderBody: (hits, q) => [hits.length ? group(q ? 'Matches' : '', 'done', hits, q)
    : el('div', 'empty', q ? 'No matches' : 'Nothing archived. Quiet ones move here after a day.')],
  onOpen: () => refreshAll(true),
  onChange: renderThreads,
});
export const threadsArchOpen = arch.isOpen;
export const closeThreadsArch = arch.close;
export const openThreadsArch = arch.open;

export function showThreads() {
  arch.sync();
  renderThreads();
  refreshAll(true);
}
hooks.threads = () => { if (S.tab === 'threads') refreshAll(true); };

function renderThreads() {
  const top = page.scrollTop;
  if (arch.isOpen()) {
    arch.render();
    page.scrollTop = top;
    return;
  }
  const open = S.threads.map(fromThread);
  const work = open.filter((x) => x.state === 'work');
  const idle = open.filter((x) => x.state !== 'work');
  const parts = [];
  if (work.length) parts.push(group('Working', 'work', work));
  if (idle.length) parts.push(group('Idle', 'idle', idle));
  if (S.threadsArchived) parts.push(arch.row(`${S.threadsArchived} thread${S.threadsArchived === 1 ? '' : 's'}`));
  if (!parts.length) {
    const empty = el('div', 'empty');
    empty.append(el('b', null, 'No side threads yet'), el('span', null, 'Start one with the compose button, or open a reply\'s menu.'));
    parts.push(empty);
  }
  page.replaceChildren(...parts);
  page.scrollTop = top;
  syncThreadsTimer();
}

let threadsTimeTimer = 0;
function syncThreadsTimer() {
  clearTimeout(threadsTimeTimer);
  threadsTimeTimer = 0;
  if (!pageFocused() || S.tab !== 'threads' || arch.isOpen()) return;
  const delay = nextRelativeDelay(page);
  if (!delay) return;
  threadsTimeTimer = setTimeout(() => {
    threadsTimeTimer = 0;
    if (!pageFocused() || S.tab !== 'threads' || arch.isOpen()) return;
    refreshRelativeTimes(page);
    syncThreadsTimer();
  }, delay);
}
window.addEventListener('blur', syncThreadsTimer);
window.addEventListener('focus', () => {
  if (S.tab === 'threads' && !arch.isOpen()) refreshRelativeTimes(page);
  syncThreadsTimer();
});
document.addEventListener('visibilitychange', () => {
  syncThreadsTimer();
  if (!document.hidden && S.tab === 'threads' && !arch.isOpen()) refreshRelativeTimes(page);
});

// ---------- a thread's sheets ----------

// Details: its model (tunable), context and start; then Make this a shikigami and Archive.
export function threadDetails(r, changed) {
  const titles = el('div', 'dhead');
  titles.append(el('h2', null, r.name), el('div', 'sub', 'Side thread'));
  const parts = [titles];
  const tunableModel = !r.shikigami && harnessModels(r, 'thread').length > 0;
  if (tunableModel) {
    const tunes = el('div', 'tunes m3x-seg');
    const b = el('button', 'tune-row sl');
    b.type = 'button';
    b.append(el('span', 'tk', 'Model'), el('span', 'tv', humanModel(r.model)), svg(ICON.chev, 18));
    b.addEventListener('click', () => modelSheet(r, changed));
    tunes.append(b);
    parts.push(tunes);
  }
  const facts = el('dl', 'kv');
  const fact = (k, v) => v && facts.append(el('dt', null, k), el('dd', null, v));
  if (!tunableModel) fact('Model', humanModel(r.model));
  fact('Context', r.context != null && `${r.context}% used`);
  fact('Started', cap(at(r.created).replace(/^at /, 'today at ')));
  parts.push(facts);
  const actions = el('div', 'dactions');
  if (!r.shikigami) {
    const make = el('button', 'dbtn sl');
    make.type = 'button';
    make.append(svg(AGENTS, 18), el('span', null, 'Make this a shikigami'));
    make.addEventListener('click', () => shikigamiSheet(r, changed));
    actions.append(make);
  }
  const arch = el('button', 'dbtn tonal sl');
  arch.type = 'button';
  arch.append(svg(ARCH, 18), el('span', null, r.archived ? 'Unarchive' : 'Archive'));
  arch.addEventListener('click', () => { closeSheet(); setArchived(fromThread(r), !r.archived); });
  actions.append(arch);
  parts.push(actions);
  sheet.body.replaceChildren(...parts);
  showSheet('details');
}

function modelSheet(r, changed) {
  const models = harnessModels(r, 'thread');
  let model = r.model || models[0] || 'opus';
  sheetForm({
    view: 'change',
    title: `Change ${r.name}`,
    parts: [el('p', 'lab', 'Model'), sheetSeg(models, model, (v) => { model = v; }, humanModel),
      el('p', 'hint', 'From its next message. A new model rebuilds the cache once.')],
    onCancel: () => threadDetails(r, changed),
    onOk: async ({ fail }) => {
      if (model === r.model) return threadDetails(r, changed);
      const res = await postJSON(`api/threads/${r.id}/tune`, { model });
      if (!res.ok) return fail(res.error || "Couldn't change it");
      const next = { ...r, ...res };
      changed(next);
      threadDetails(next, changed);
    },
  });
}

// Send to seimei: the thread writes a short summary, the user edits it, and it goes into the chat as their message.
export async function sendSheet(r) {
  const box = el('textarea', 'sfield');
  box.placeholder = 'Writing a summary…';
  box.disabled = true;
  box.setAttribute('aria-label', `What goes to ${brand()}`);
  const { ok, fail } = sheetForm({
    view: 'tsend',
    title: `Send to ${brand()}`,
    parts: [box],
    okLabel: 'Send',
    disabled: true,
    canSubmit: () => !!box.value.trim(),
    onOk: async ({ fail }) => {
      const text = box.value.trim();
      if (!text) return;
      const res = await postJSON(`api/threads/${r.id}/post`, { text });
      if (!res.ok) return fail(res.error);
      closeSheet();
      snack(`Sent to ${brand()}`, { label: 'Show', run: () => hooks.home?.() });
    },
  });
  box.addEventListener('input', () => { ok.disabled = !box.value.trim(); });
  const res = await postJSON(`api/threads/${r.id}/summary`, {});
  if (sheet.view !== 'tsend' || !box.isConnected) return;
  box.disabled = false;
  box.placeholder = `What ${brand()} should know`;
  if (res.ok) box.value = res.text || '';
  else fail(`Couldn't generate summary (${res.error}). Enter one below.`);
  ok.disabled = !box.value.trim();
  box.focus();
}

// Make this a shikigami: a summon with the thread's text as context; the thread is read-only after.
async function shikigamiSheet(r, changed) {
  if (!cwd) await refreshAll(true);
  const items = harnessItems();
  const pick = {
    harness: (r.harness || S.defaultHarness || items[0]?.id || '').replace(/^acp:/, ''),
    model: r.model || '',
    effort: 'high',
  };
  const field = (tag, cls, value, label) => {
    const f = el(tag, cls);
    if (tag === 'input') f.type = 'text';
    else f.rows = 3;
    f.value = value;
    f.setAttribute('aria-label', label);
    return f;
  };
  const name = field('input', 'sfield', r.name, 'Name');
  const folder = field('input', 'sfield mono', home(cwd) || '~', 'Folder');
  folder.spellcheck = false;
  const task = field('textarea', 'sfield', '', 'Task');
  task.placeholder = 'What it should do';

  const dynamic = el('div', 'shiki-dyn');
  let curEfforts = [];
  function syncHarness() {
    const fake = { ...r, harness: pick.harness };
    const models = harnessModels(fake);
    curEfforts = harnessEfforts(fake);
    if (!models.includes(pick.model)) {
      const hObj = S.harnesses?.[pick.harness];
      pick.model = hObj?.default_model && models.includes(hObj.default_model) ? hObj.default_model : (models[0] || '');
    }
    if (curEfforts.length && !curEfforts.includes(pick.effort)) {
      pick.effort = curEfforts.includes('high') ? 'high' : curEfforts[0];
    }
    const nodes = [];
    if (models.length) nodes.push(el('p', 'lab', 'Model'), sheetSeg(models, pick.model, (v) => { pick.model = v; }, humanModel));
    if (curEfforts.length) nodes.push(el('p', 'lab', 'Effort'), sheetSeg(curEfforts, pick.effort, (v) => { pick.effort = v; }, humanEffort));
    dynamic.replaceChildren(...nodes);
  }
  syncHarness();

  const parts = [el('p', 'lab', 'Name'), name, el('p', 'lab', 'Folder'), folder];
  if (items.length > 1) {
    parts.push(el('p', 'lab', 'Harness'), sheetSeg(items.map((h) => h.id), pick.harness, (v) => {
      pick.harness = v;
      syncHarness();
    }, (id) => harnessLabel(id)));
  }
  parts.push(dynamic, el('p', 'lab', 'Task'), task);
  const { ok } = sheetForm({
    view: 'tshiki',
    title: 'Start agent',
    parts,
    okLabel: 'Start',
    disabled: true,
    canSubmit: () => !!task.value.trim(),
    onCancel: () => threadDetails(r, changed),
    onOk: async ({ fail }) => {
      const body = { name: name.value.trim(), cwd: folder.value.trim(), model: pick.model, task: task.value.trim() };
      if (pick.harness) body.harness = pick.harness;
      if (curEfforts.length) body.effort = pick.effort;
      const res = await postJSON(`api/threads/${r.id}/shikigami`, body);
      if (!res.ok) return fail(res.error);
      closeSheet();
      changed(res.thread);
      snack(`Started ${res.name}`, { label: 'Open', run: () => openWorker(res.worker) });
    },
  });
  task.addEventListener('input', () => { ok.disabled = !task.value.trim(); });
}
