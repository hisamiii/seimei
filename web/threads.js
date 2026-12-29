// Side threads: their list and archive, and the sheets of a thread's page (details, model, send, shikigami).
import { $, h, svg, patch, ICON } from './dom.js';
import { S, hooks, brand, at, home, humanEffort, humanModel, harnessModels, harnessEfforts, harnessItems, harnessLabel, getJSON, postJSON, cap, syncRelativeTimer } from './core.js';
import { sheet, showSheet, closeSheet, sheetSeg, sheetForm, createArchiveView, empty, snack } from './ui.js';
import { group, fromThread, openWorker, setArchived, threadRows } from './agents.js';

export const THR = ICON.thr;
const page = $('threads');
S.threadsArchived = 0;
S.threadsAll = null;
let cwd = '';

export function setThreads(ev) {
  S.threads = ev.list || [];
  S.threadsArchived = ev.archived || 0;
  threadRows(S.threads);
  if (S.tab === 'threads') { renderThreads(); refreshAll(); }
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
export function threadSeen(id, last) { postJSON(`api/threads/${id}/seen`, { last }); }

const arch = createArchiveView({
  stateKey: 'tarchive', backLabel: 'Back to side threads', searchLabel: 'Search the archived threads', container: page,
  items: () => (S.threadsAll || []).filter((t) => t.archived).map(fromThread),
  match: (x, q) => x.find.some((f) => f && f.toLowerCase().includes(q)),
  renderBody: (hits, q) => [hits.length ? group(q ? 'Matches' : '', 'done', hits, q)
    : empty(q ? 'No matches' : 'Nothing archived. Quiet ones move here after a day.')],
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
  if (arch.isOpen()) { arch.render(); return; }
  const open = S.threads.map(fromThread);
  const work = open.filter((x) => x.state === 'work');
  const idle = open.filter((x) => x.state !== 'work');
  const parts = [];
  if (work.length) parts.push(group('Working', 'work', work));
  if (idle.length) parts.push(group('Idle', 'idle', idle));
  if (S.threadsArchived) parts.push(arch.row(`${S.threadsArchived} thread${S.threadsArchived === 1 ? '' : 's'}`));
  if (!parts.length) parts.push(empty('No side threads yet', "Start one with the compose button, or open a reply's menu."));
  patch(page, parts, 'key');
  syncRelativeTimer(page, () => S.tab === 'threads' && !arch.isOpen());
}

export function threadDetails(r, changed) {
  const parts = [h('div', { class: 'dhead' }, h('h2', null, r.name), h('div', { class: 'sub' }, 'Side thread'))];
  const tunableModel = !r.shikigami && harnessModels(r, 'thread').length > 0;
  if (tunableModel) {
    const b = h('button', { class: 'tune-row sl', type: 'button' },
      h('span', { class: 'tk' }, 'Model'), h('span', { class: 'tv' }, humanModel(r.model)), svg(ICON.chev, 18));
    b.addEventListener('click', () => modelSheet(r, changed));
    parts.push(h('div', { class: 'tunes m3x-seg' }, b));
  }
  const facts = h('dl', { class: 'kv' });
  const fact = (k, v) => { if (v) facts.append(h('dt', null, k), h('dd', null, v)); };
  if (!tunableModel) fact('Model', humanModel(r.model));
  fact('Context', r.context != null && `${r.context}% used`);
  fact('Started', cap(at(r.created).replace(/^at /, 'today at ')));
  parts.push(facts);
  const actions = h('div', { class: 'dactions' });
  if (!r.shikigami) {
    const make = h('button', { class: 'dbtn sl', type: 'button' }, svg(ICON.agents, 18), h('span', null, 'Make this a shikigami'));
    make.addEventListener('click', () => shikigamiSheet(r, changed));
    actions.append(make);
  }
  const archBtn = h('button', { class: 'dbtn tonal sl', type: 'button' }, svg(ICON.arch, 18), h('span', null, r.archived ? 'Unarchive' : 'Archive'));
  archBtn.addEventListener('click', () => { closeSheet(); setArchived(fromThread(r), !r.archived); });
  actions.append(archBtn);
  parts.push(actions);
  sheet.body.replaceChildren(...parts);
  showSheet('details');
}

function modelSheet(r, changed) {
  const models = harnessModels(r, 'thread');
  let model = r.model || models[0] || 'opus';
  sheetForm({
    view: 'change', title: `Change ${r.name}`,
    parts: [h('p', { class: 'lab' }, 'Model'), sheetSeg(models, model, (v) => { model = v; }, humanModel),
      h('p', { class: 'hint' }, 'From its next message. A new model rebuilds the cache once.')],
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

export async function sendSheet(r) {
  const box = h('textarea', { class: 'sfield', placeholder: 'Writing a summary…', disabled: true, 'aria-label': `What goes to ${brand()}` });
  const { ok, fail } = sheetForm({
    view: 'tsend', title: `Send to ${brand()}`, parts: [box], okLabel: 'Send', disabled: true,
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

async function shikigamiSheet(r, changed) {
  if (!cwd) await refreshAll(true);
  const items = harnessItems();
  const pick = { harness: (r.harness || S.defaultHarness || items[0]?.id || '').replace(/^acp:/, ''), model: r.model || '', effort: 'high' };
  const field = (tag, cls, value, label) => {
    const f = h(tag, { class: cls, 'aria-label': label, value });
    if (tag === 'input') f.type = 'text'; else f.rows = 3;
    return f;
  };
  const name = field('input', 'sfield', r.name, 'Name');
  const folder = field('input', 'sfield mono', home(cwd) || '~', 'Folder');
  folder.spellcheck = false;
  const task = field('textarea', 'sfield', '', 'Task');
  task.placeholder = 'What it should do';
  const dynamic = h('div', { class: 'shiki-dyn' });
  let curEfforts = [];
  function syncHarness() {
    const fake = { ...r, harness: pick.harness };
    const models = harnessModels(fake);
    curEfforts = harnessEfforts(fake);
    if (!models.includes(pick.model)) {
      const hObj = S.harnesses?.[pick.harness];
      pick.model = hObj?.default_model && models.includes(hObj.default_model) ? hObj.default_model : (models[0] || '');
    }
    if (curEfforts.length && !curEfforts.includes(pick.effort)) pick.effort = curEfforts.includes('high') ? 'high' : curEfforts[0];
    const nodes = [];
    if (models.length) nodes.push(h('p', { class: 'lab' }, 'Model'), sheetSeg(models, pick.model, (v) => { pick.model = v; }, humanModel));
    if (curEfforts.length) nodes.push(h('p', { class: 'lab' }, 'Effort'), sheetSeg(curEfforts, pick.effort, (v) => { pick.effort = v; }, humanEffort));
    dynamic.replaceChildren(...nodes);
  }
  syncHarness();
  const parts = [h('p', { class: 'lab' }, 'Name'), name, h('p', { class: 'lab' }, 'Folder'), folder];
  if (items.length > 1) {
    parts.push(h('p', { class: 'lab' }, 'Harness'), sheetSeg(items.map((x) => x.id), pick.harness, (v) => { pick.harness = v; syncHarness(); }, (id) => harnessLabel(id)));
  }
  parts.push(dynamic, h('p', { class: 'lab' }, 'Task'), task);
  const { ok } = sheetForm({
    view: 'tshiki', title: 'Start agent', parts, okLabel: 'Start', disabled: true,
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
