// The conversation with seimei: rendering events, live text, approval cards, and the composer.
import { $, h, svg, ICON } from './dom.js';
import { S, hooks, brand, whoName, clock, dayKey, dayLabel, fmtPct, home, humanEffort, humanModel, plural, post,
  postJSON, getJSON, view, finePointer, toLogin, wearShape, say, reduced, flash, autosizeField } from './core.js';
import { sheet, showSheet, closeSheet, snack, sheetMenu } from './ui.js';
import { md, mdBlocks, mdInline } from './md.js';
import { openWorker, openThread, openDraft } from './agents.js';
import { THR } from './threads.js';
import { artifactCard } from './artifact.js';
import { sentDictated } from './mic.js';

const log = $('log'), trajLog = $('trajectory'), thread = $('thread'), traj = $('traj');
const older = $('older'), olderT = $('older-t'), working = $('working');
const input = $('input'), sendBtn = $('send'), stopBtn = $('stop');

let live = null, liveText = '', liveFrozenNodes = 0, liveRe = null;
const activeLog = () => (S.lane === 't' ? trajLog : log);
export const nearBottom = (sc = activeLog()) => sc.scrollHeight - sc.scrollTop - sc.clientHeight < 120;
let pinned = true, pinnedT = true;
export const toBottom = () => {
  if (S.lane === 'k') return;
  const sc = activeLog();
  sc.scrollTop = sc.scrollHeight;
  if (S.lane === 't') pinnedT = true; else pinned = true;
  jumpState();
};
export const following = () => (S.lane === 't' ? pinnedT : S.lane === 'c' && pinned);
let lastTop = 0, lastTopT = 0;
log.addEventListener('scroll', () => {
  const sh = log.scrollHeight, st = log.scrollTop, ch = log.clientHeight;
  pinned = (sh - st - ch < 120) || (pinned && st >= lastTop);
  lastTop = st;
  if (S.lane === 'c') jumpState(sh, st, ch);
}, { passive: true });
trajLog.addEventListener('scroll', () => {
  const sh = trajLog.scrollHeight, st = trajLog.scrollTop, ch = trajLog.clientHeight;
  pinnedT = (sh - st - ch < 120) || (pinnedT && st >= lastTopT);
  lastTopT = st;
  if (S.lane === 't') jumpState(sh, st, ch);
}, { passive: true });

let missed = 0;
const jump = h('button', { class: 'jump sl', type: 'button', hidden: true }, svg('M12 5v14M6 13l6 6 6-6', 20), h('span',
  null, 'Latest'), h('b'));
document.body.append(jump);
function positionJump() {
  const c = document.getElementById('composer')?.getBoundingClientRect();
  if (S.tab === 'chat' && c?.height) jump.style.bottom = `${Math.round(innerHeight - c.top + 28)}px`;
  else jump.style.bottom = '24px';
}
function jumpState(sh, st, ch) {
  const isPinned = S.lane === 't' ? pinnedT : pinned;
  if (isPinned || (S.tab !== 'chat' && S.tab !== 'trajectory')) {
    if (isPinned) missed = 0;
    if (!jump.hidden) jump.hidden = true;
    return;
  }
  const sc = activeLog();
  if (sh === undefined) { sh = sc.scrollHeight; st = sc.scrollTop; ch = sc.clientHeight; }
  const show = sh - st - ch > ch / 2;
  const revealed = show && jump.hidden;
  if (jump.hidden === show) jump.hidden = !show;
  if (!show) return;
  const b = jump.querySelector('b');
  b.hidden = !missed;
  b.textContent = String(missed);
  jump.setAttribute('aria-label', missed ? `Jump to latest, ${missed} new` : 'Jump to latest');
  if (revealed) positionJump();
}
jump.addEventListener('click', () => {
  const sc = activeLog();
  const viewRect = sc.getBoundingClientRect();
  const behavior = reduced() ? 'auto' : 'smooth';
  const open = [...(S.lane === 't' ? traj : thread).querySelectorAll(
    '.wcard.approval:not(.settled), .wcard.asking')].pop();
  if (open && open.getBoundingClientRect().bottom < viewRect.top) { open.scrollIntoView({ block: 'center', behavior });
    return; }
  sc.scrollTo({ top: sc.scrollHeight, behavior });
});
addEventListener('resize', () => { jumpState(); if (!jump.hidden) positionJump(); });
new ResizeObserver(() => { if (pinned && S.tab === 'chat') log.scrollTop = log.scrollHeight; }).observe(thread);
new ResizeObserver(() => { if (pinnedT && S.tab === 'trajectory') trajLog.scrollTop = trajLog.scrollHeight; }).observe(
  traj);

// ---------- tool activity ----------
const ICONS = {
  Bash: ICON.bash, Read: ICON.read, Edit: ICON.edit, Search: ICON.search, Web: ICON.web, Tool: ICON.tool,
  Think: ICON.think, Peer: ICON.peer, Channel: ICON.channel,
};
const ours = (name) => name.replace(/^mcp__(desktop|browser|music|queue|watch)__/, 'mcp__seimei__');
function phrase(name, n) {
  name = ours(name);
  if (name === 'Bash') return `ran ${plural(n, 'a command', 'commands')}`;
  if (name === 'Read') return `read ${plural(n, 'a file', 'files')}`;
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return `edited ${plural(n, 'a file', 'files')}`;
  if (/^(Grep|Glob)$/.test(name)) return n === 1 ? 'searched the files' : `searched ${n} times`;
  if (name === 'WebSearch') return 'searched the web';
  if (name === 'WebFetch') return `opened ${plural(n, 'a page', 'pages')}`;
  if (/^(Agent|Task)$/.test(name)) return `started ${plural(n, 'a subagent', 'subagents')}`;
  if (/^(TodoWrite|TaskCreate|TaskUpdate|TaskList|TaskGet)$/.test(name)) return 'updated its steps';
  if (name === 'ToolSearch') return 'loaded tools';
  if (name === 'AskUserQuestion' || name === 'mcp__seimei__ask') return n === 1 ? 'asked you a question' :
    `asked you ${n} questions`;
  if (name === 'mcp__seimei__workers') return 'checked the shikigami';
  if (name === 'mcp__seimei__peek') return n === 1 ? 'checked a shikigami' : `checked shikigami ${n} times`;
  if (name === 'mcp__seimei__session_peek') return n === 1 ? 'checked a session' : `checked sessions ${n} times`;
  if (name === 'mcp__seimei__screenshot') return n === 1 ? 'took a screenshot' : `took ${n} screenshots`;
  if (name === 'mcp__seimei__message') return n === 1 ? 'messaged a shikigami' : `sent ${n} shikigami messages`;
  if (name === 'mcp__shikigami__message_peer') return n === 1 ? 'messaged a peer' : `sent ${n} peer messages`;
  if (name === 'mcp__shikigami__broadcast_channel') return n === 1 ? 'broadcast to a channel' :
    `sent ${n} channel broadcasts`;
  if (name === 'mcp__seimei__stop') return 'stopped a shikigami';
  if (name === 'mcp__seimei__archive') return n === 1 ? 'archived a shikigami' : `archived ${n} shikigami`;
  if (name === 'mcp__seimei__show_image') return n === 1 ? 'showed you an image' : `showed you ${n} images`;
  if (name === 'mcp__seimei__send_file') return n === 1 ? 'sent you a file' : `sent you ${n} files`;
  if (name === 'mcp__seimei__show_artifact') return n === 1 ? 'showed you an artifact' : `showed you ${n} artifacts`;
  if (name === 'mcp__seimei__browser_tabs') return 'looked at your tabs';
  if (name === 'mcp__seimei__browser_read') return n === 1 ? 'read a page' : `read ${n} page parts`;
  if (name === 'mcp__seimei__browser_open') return n === 1 ? 'opened a tab' : `opened ${n} tabs`;
  if (name === 'mcp__seimei__browser_switch') return 'switched tabs';
  if (name === 'mcp__seimei__browser_close') return 'closed tabs';
  if (name === 'mcp__seimei__browser_download') return n === 1 ? 'started a download' : `started ${n} downloads`;
  if (name === 'mcp__seimei__browser_downloads') return 'checked the downloads';
  const short = name.startsWith('mcp__') ? name.split('__').pop().replace(/_/g, ' ') : name;
  return n === 1 ? `used ${short}` : `used ${short} ${n} times`;
}
export function doing(name) {
  if (name === 'Bash') return 'running a command';
  if (name === 'Read') return 'reading a file';
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return 'editing a file';
  if (/^(Grep|Glob)$/.test(name)) return 'searching the files';
  if (name === 'WebSearch') return 'searching the web';
  if (name === 'WebFetch') return 'opening a page';
  if (/^(Agent|Task)$/.test(name)) return 'running a subagent';
  if (name === 'mcp__shikigami__message_peer') return 'messaging a peer';
  if (name === 'mcp__shikigami__broadcast_channel') return 'broadcasting to a channel';
  const short = name.startsWith('mcp__') ? name.split('__').pop().replace(/_/g, ' ') : name;
  return `using ${short}`;
}
export function elapsed(since) {
  const s = Math.max(0, Math.floor(Date.now() / 1000 - since));
  return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` :
    `${Math.floor(s / 3600)}h ${Math.floor(s % 3600 / 60)}m`;
}
function iconFor(name) {
  if (name === 'Bash') return ICONS.Bash;
  if (name === 'Read') return ICONS.Read;
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return ICONS.Edit;
  if (/^(Grep|Glob)$/.test(name)) return ICONS.Search;
  if (/^Web/.test(name)) return ICONS.Web;
  return ICONS.Tool;
}
const loader = (cls = '') => h('span', { class: `loader ${cls}`.trim() }, h('i'));

class Run {
  constructor(compact = false) {
    this.compact = compact;
    this.node = h('div', { class: compact ? 'run-pill' : 'activity' });
    this.btn = h('button', { class: compact ? 'run-btn sl' : 'chip sl', type: 'button' });
    this.lbl = h('span', { class: compact ? 'run-lbl' : null });
    this.clockEl = h('span', { class: 'clock', hidden: true });
    this.chev = svg(ICON.down, 16, 'chev');
    this.btn.append(this.lbl, this.clockEl, this.chev);
    this.body = h('div', { class: compact ? 'run-drawer' : 'calls', hidden: true });
    this.list = compact ? h('div', { class: 'run-list' }) : this.body;
    if (compact) {
      this.trajBtn = h('button', { class: 'run-traj sl', type: 'button', hidden: true, dataset: { lane: 't' } }, h(
        'span', null, 'Open in Trajectory'), svg(ICON.chev, 16));
      this.body.append(this.list, this.trajBtn);
    } else this.chip = this.btn;
    this.node.append(this.btn, this.body);
    this.counts = new Map();
    this.rows = new Map();
    this.running = 0; this.failed = 0; this.first = null; this.thoughts = 0;
    this.doneAgents = new Set(); this.failedAgents = new Set(); this.startedAgents = new Set(); this.otherAgents =
      new Set();
    this.toolsTotal = 0; this.toolsRunning = 0; this.toolsFailed = 0; this.hops = 0; this.notes = []; this.trajReplies =
      0; this.firstTrajId = null;
    this.btn.addEventListener('click', () => {
      const open = this.body.hidden;
      this.body.hidden = !open;
      this.node.classList.toggle('open', open);
      this.btn.setAttribute('aria-expanded', String(open));
    });
  }
  noteTraj(id) {
    if (id && !this.firstTrajId) {
      this.firstTrajId = id;
      this.trajBtn.dataset.goto = String(id);
      this.trajBtn.hidden = false;
    }
  }
  addTool(ev) {
    if (this.compact) {
      this.toolsTotal++; this.toolsRunning++;
      const name = ev.name.startsWith('mcp__') ? ev.name.split('__').pop().replace(/_/g, ' ') : ev.name;
      const row = h('div', { class: 'run-row run-tool' }, svg(iconFor(ev.name), 15), h('b', null, name), h('span', null,
        ev.summary || ''));
      this.list.append(row);
      if (ev.tool_id) this.rows.set(ev.tool_id, { row, running: true });
      this.update();
      return;
    }
    this.first ??= ev.name;
    this.counts.set(ev.name, (this.counts.get(ev.name) || 0) + 1);
    const row = h('button', { class: 'call sl run', type: 'button' }, h('b', null, ev.name.startsWith('mcp__') ?
      ev.name.split('__').pop() : ev.name), h('span', null, ev.summary));
    const detail = h('div', { class: 'call-detail', hidden: true });
    let cmd = null;
    if (ev.command) { cmd = h('pre', { class: 'cmd-full' }, `$ ${ev.command}`); detail.append(cmd); }
    const out = h('pre', { class: 'out', hidden: true });
    detail.append(out);
    row.addEventListener('click', () => { if (cmd || !out.hidden) { detail.hidden = !detail.hidden;
      row.classList.toggle('open', !detail.hidden); } });
    this.list.append(row, detail);
    this.rows.set(ev.tool_id, { row, detail, cmd, out, name: ev.name });
    this.running++;
    this.label();
  }
  toolResult(ev) {
    if (this.compact) {
      const rec = ev.tool_id && this.rows.get(ev.tool_id);
      if (!rec || !rec.running) return;
      rec.running = false;
      this.toolsRunning = Math.max(0, this.toolsRunning - 1);
      if (ev.error) { this.toolsFailed++; rec.row.classList.add('err'); }
      this.update();
      return;
    }
    this.result(ev);
  }
  result(ev) {
    const r = this.rows.get(ev.tool_id);
    if (ev.tool_id === this.live_) this.unlive();
    if (!r || !r.row.classList.contains('run')) return;
    r.row.classList.remove('run');
    r.row.classList.toggle('err', ev.error);
    const text = ev.text || '';
    if (text || !r.cmd) { r.out.textContent = text || 'No output'; r.out.hidden = false; }
    this.running--;
    if (ev.error) this.failed++;
    this.label();
  }
  addThought(text) {
    if (this.compact) {
      this.thoughts++;
      const span = h('span', null, text);
      this.list.append(h('div', { class: 'run-row run-thought' }, svg(ICONS.Think, 15), span));
      this.update();
      return span;
    }
    this.thoughts++;
    const span = h('span', null, text);
    const row = h('button', { class: 'thought-row sl', type: 'button' }, svg(ICONS.Think, 16), span);
    row.addEventListener('click', () => row.classList.toggle('open'));
    this.list.append(row);
    this.label();
    return span;
  }
  addWorker(ev) {
    const key = ev.worker || ev.name || String(ev.id || Math.random());
    if (ev.event === 'done') this.doneAgents.add(key);
    else if (ev.event === 'failed') this.failedAgents.add(key);
    else if (ev.event === 'summoned') this.startedAgents.add(key);
    else this.otherAgents.add(key);
    const status = ev.event === 'done' ? 'finished' : ev.event === 'failed' ? 'failed' : ev.event === 'summoned' ?
      'started' : (ENDED[ev.event] || ev.event);
    const detail = ev.event === 'summoned' ? model(ev) : oneSentence(firstLine(ev.text || ''));
    this.list.append(h('button', { class: `run-row run-agent sl${ev.event === 'failed' ? ' err' : ''}`, type: 'button',
      dataset: ev.worker ? { worker: ev.worker } : {} },
      h('b', null, ev.name || 'Agent'), h('span', null, detail ? `${status}: ${detail}` : status), svg(ICON.chev, 15)));
    this.update();
  }
  addHop(ev) {
    this.hops++;
    const isChan = ev.type === 'channel_message' || !!ev.channel;
    const from = ev.from_name || ev.from_worker || 'agent';
    const to = isChan ? `#${ev.channel}` : (ev.to_name || ev.to_worker || 'agent');
    this.list.append(h('div', { class: 'run-row' }, svg(isChan ? ICONS.Channel : ICONS.Peer, 15), h('b', null,
      `${from} -> ${to}`), h('span', null, firstLine(ev.text || ''))));
    this.update();
  }
  addNote(text, err = false) {
    if (!text) return;
    if (!this.notes.includes(text)) this.notes.push(text);
    this.list.append(h('div', { class: `run-row${err ? ' err' : ''}` }, h('span', null, text)));
    this.update();
  }
  addTrajReply(ev) {
    this.trajReplies++;
    const line = firstLine(ev.text || '');
    if (line) this.list.append(h('div', { class: 'run-row' }, h('span', null, line)));
    this.update();
  }
  update() {
    const parts = [];
    if (this.doneAgents.size) parts.push(`${plural(this.doneAgents.size, '1 agent', 'agents')} finished`);
    if (this.failedAgents.size) parts.push(`${plural(this.failedAgents.size, '1 agent', 'agents')} failed`);
    if (this.startedAgents.size) parts.push(`${plural(this.startedAgents.size, '1 agent', 'agents')} started`);
    if (this.otherAgents.size && !this.doneAgents.size && !this.failedAgents.size) parts.push(
      `${plural(this.otherAgents.size, '1 agent', 'agents')} updated`);
    if (this.toolsTotal) parts.push(plural(this.toolsTotal, '1 tool', 'tools'));
    if (this.thoughts && !this.toolsTotal && !parts.length) parts.push(plural(this.thoughts, '1 thought', 'thoughts'));
    if (this.hops) parts.push(plural(this.hops, '1 handoff', 'handoffs'));
    if (!parts.length && this.notes.length) parts.push(this.notes[0]);
    if (!parts.length && this.trajReplies) parts.push(plural(this.trajReplies, '1 update', 'updates'));
    if (this.toolsFailed && !this.failedAgents.size) parts.push(`${this.toolsFailed} failed`);
    const err = this.failedAgents.size > 0 || this.toolsFailed > 0;
    this.btn.classList.toggle('err', err);
    const nextKey = this.toolsRunning ? 'run' : (this.toolsTotal ? 'tool' : 'note');
    if (nextKey !== this.leadKey) {
      const ico = this.toolsRunning ? loader('bare small') : svg(this.toolsTotal ? ICONS.Tool : ICONS.Think, 15);
      if (this.lead) this.lead.replaceWith(ico); else this.btn.prepend(ico);
      this.lead = ico; this.leadKey = nextKey;
    }
    const text = parts.join(', ') || 'Activity';
    this.lbl.textContent = this.toolsRunning ? `Working, ${text}` : text;
  }
  live(id, info) {
    if (this.compact) return false;
    const r = this.rows.get(id);
    if (!r || !r.row.classList.contains('run')) return false;
    if (!this.box) {
      this.cmd = h('code', { class: 'cmd' });
      this.tail = h('pre', { class: 'tail' });
      this.box = h('div', { class: 'livebox' }, this.cmd, this.tail);
      this.chip.after(this.box);
    }
    const changed = this.live_ !== id;
    this.live_ = id; this.liveName = info.tool; this.since = info.since;
    this.cmd.textContent = info.what || '';
    this.tail.textContent = (info.output || []).join('\n');
    this.tail.hidden = !info.output?.length;
    this.node.classList.add('running');
    if (changed) this.label();
    this.tick();
    return true;
  }
  tick() { if (this.clock && this.since) this.clock.textContent = elapsed(this.since); }
  unlive() { this.box?.remove(); this.box = null; this.live_ = null; this.node.classList.remove('running'); this.label(
    ); }
  finish() { if (this.live_) this.unlive(); if (!this.running) return; for (const r of this.rows.values(
    )) r.row.classList.remove('run'); this.running = 0; this.label(); }
  label() {
    if (this.compact) return this.update();
    const thoughtOnly = this.counts.size === 0;
    this.node.classList.toggle('thought-only', thoughtOnly);
    let text;
    if (thoughtOnly) text = 'Thought';
    else {
      const now = this.live_ ? this.liveName : [...this.rows.values()].reverse().find((r) => r.row.classList.contains(
        'run'))?.name;
      const counts = new Map(this.counts);
      if (now) counts.set(now, counts.get(now) - 1);
      const parts = [...counts].filter(([, n]) => n > 0).map(([name, n]) => phrase(name, n));
      if (now) parts.push(`${doing(now)}…`);
      text = parts.join(', ') + (this.failed ? `, ${this.failed} failed` : '');
    }
    this.chip.classList.toggle('err', this.failed > 0);
    const nextKey = this.running ? 'run' : (thoughtOnly ? 'think' : iconFor(this.first));
    if (nextKey !== this.leadKey) {
      const nextLead = this.running ? loader('bare small') : svg(thoughtOnly ? ICONS.Think : iconFor(this.first));
      if (this.lead) this.lead.replaceWith(nextLead); else this.chip.prepend(nextLead);
      this.lead = nextLead; this.leadKey = nextKey;
    }
    this.lbl.textContent = text.charAt(0).toUpperCase() + text.slice(1);
    this.clock = this.live_ ? this.clockEl : null;
    this.clockEl.hidden = !this.live_;
    this.tick();
  }
}

// ---------- cards ----------
const ASK = ICON.ask, CHEV = ICON.chev;
const model = (ev) => [ev.model && humanModel(ev.model), ev.effort && humanEffort(ev.effort)].filter(Boolean).join(
  ', ');
const oneSentence = (t) => (t || '').trim().split(/(?<=[.!?])\s/)[0].replace(/\.$/, '');

function richLive() {
  if (!live) return;
  const { norm, blocks } = mdBlocks(liveText);
  let freezeCount = Math.max(0, blocks.length - 1);
  if (freezeCount > 0 && blocks[freezeCount - 1].isList) freezeCount--;
  const tpl = document.createElement('template');
  while (live.childNodes.length > liveFrozenNodes) live.lastChild.remove();
  if (freezeCount > 0) {
    let frozenHtml = '';
    for (let i = 0; i < freezeCount; i++) frozenHtml += blocks[i].html;
    tpl.innerHTML = frozenHtml;
    const frag = tpl.content;
    const added = frag.childNodes.length;
    live.append(frag);
    liveFrozenNodes += added;
    liveText = norm.slice(blocks[freezeCount - 1].endChar);
  }
  let liveHtml = '';
  for (let i = freezeCount; i < blocks.length; i++) liveHtml += blocks[i].html;
  if (liveHtml) { tpl.innerHTML = liveHtml; live.append(tpl.content); }
}
function evline(ev, cls, ...parts) {
  return h('button', { class: `evline ${cls}sl`, type: 'button', dataset: { worker: ev.worker } }, h('span', null,
    ...parts), svg(CHEV, 20));
}
function threadLine(ev) {
  return h('button', { class: 'evline sl', type: 'button', dataset: { thread: ev.thread } },
    h('span', null, h('b', null, ev.thread_name || 'Side thread'), h('small', null, 'Side thread')), svg(CHEV, 20));
}
function workerCard(ev) {
  const name = h('b', null, ev.name);
  if (ev.event === 'replied' || ev.event === 'settled') return null;
  if (ev.event === 'summoned') return evline(ev, '', name, h('small', null, model(ev)));
  if (ev.event === 'failed') return evline(ev, 'failed ', name, ' failed', h('small', null, oneSentence(firstLine(
    ev.text))));
  if (ev.event === 'done') {
    const report = h('div', { class: 'report', dataset: { worker: ev.worker } }, evline(ev, '', name, ' finished'));
    if (ev.text) {
      const body = h('div', { class: 'rbody', html: md(ev.text) });
      report.append(body);
      clipWatch.observe(body);
    }
    return report;
  }
  if (ev.event !== 'asking') return h('div', { class: 'note' },
    `${ev.name} ${ev.event === 'stopped' ? 'was stopped' : 'was interrupted by a restart'}`);
  const badge = h('span', { class: 'badge' }, svg(ASK, 22));
  wearShape(badge, ev.name);
  const done = h('button', { class: 'btn icon settle', type: 'button', title: 'Mark done', 'aria-label': 'Mark done',
    dataset: { settle: ev.worker } }, svg(ICON.check, 18));
  const card = h('div', { class: 'wcard asking', dataset: { worker: ev.worker } },
    h('div', { class: 'head' }, badge, h('div', { class: 'title' }, name), done));
  if (ev.text) {
    const body = h('div', { class: 'body', html: md(ev.text) });
    card.append(body);
    clipWatch.observe(body);
  }
  card.append(h('div', { class: 'foot' },
    h('button', { class: 'btn tonal sl morph', type: 'button', 'aria-label': `Open ${ev.name}` }, 'Open'),
    h('button', { class: 'btn filled sl morph', type: 'button', dataset: { answer: '1' } }, 'Answer')));
  return card;
}
export function unobserveClips(root) {
  if (!root) return;
  if (root.matches?.('.rbody, .body')) clipWatch.unobserve(root);
  for (const b of root.querySelectorAll('.rbody, .body')) clipWatch.unobserve(b);
}
const clipWatch = new ResizeObserver((entries) => {
  const updates = [];
  for (const { target: body } of entries) {
    if (!body.isConnected) { clipWatch.unobserve(body); continue; }
    const card = body.parentElement;
    if (!card || !body.clientHeight || card.classList.contains('open')) continue;
    updates.push([card, body, body.scrollHeight > body.clientHeight + 4]);
  }
  for (const [card, body, clipped] of updates) {
    card.classList.toggle('clipped', clipped);
    let more = card.querySelector(':scope > .more');
    if (clipped && !more) {
      more = h('button', { class: 'more sl', type: 'button' }, 'Show more');
      more.addEventListener('click', () => {
        card.classList.toggle('open');
        more.textContent = card.classList.contains('open') ? 'Show less' : 'Show more';
      });
      body.after(more);
    }
    if (more) more.hidden = !clipped;
  }
});
function capMap(map, limit, keep = null) {
  if (map.size <= limit) return;
  for (const k of map.keys()) {
    if (map.size <= limit) break;
    if (keep && keep(k)) continue;
    map.delete(k);
  }
}
function capSet(set, limit) { while (set.size > limit) set.delete(set.values().next().value); }

const approvals = new Map(), outcomes = new Map();
const LOCK = ICON.lock, PLAN = ICON.plan, PEN = ICON.pen, KEY = ICON.key;
const OUTCOME = { approved: 'Allowed', denied: 'Denied', restart: 'Canceled (server restarted)', cancelled:
  'Canceled' };
const SUB = { desktop: 'Desktop action', browser: 'Browser action' };
function approvalSub(ev) {
  if (ev.options) return ev.sub || (ev.action === 'edit' ? home((ev.detail || '').split('\n')[0]).split('/').pop() :
    '');
  if (ev.action === 'edit') return home((ev.detail || '').split('\n')[0]);
  if (ev.action !== 'command') return SUB[ev.action] || '';
  const words = new Set((ev.detail || '').split(/[\s'"=]+/));
  const s = (S.sessions || []).find((x) => x.name && words.has(x.name));
  return s ? `session ${s.name}${s.project ? ` (${s.project})` : ''}` : '';
}
function diffBody(detail) {
  const body = h('div', { class: 'body cmd' });
  const [path, ...rest] = (detail || '').split('\n');
  body.append(h('span', { class: 'path' }, home(path)), '\n');
  for (const line of rest.slice(rest[0] === '' ? 1 : 0)) {
    const cls = line.startsWith('-') ? 'del' : line.startsWith('+') ? 'add' : null;
    body.append(cls ? h('span', { class: cls }, line) : line, '\n');
  }
  return body;
}
function choice(o) {
  const b = h('button', { class: 'choice sl', type: 'button' });
  if (o.kind === 'rule' && o.rule) {
    b.append(o.label.startsWith('Always') ? 'Always allow ' : 'Allow ', h('code', null, o.rule), ' ', h('small', null,
      o.where || ''));
    if (o.broad) b.append(' ', h('small', { class: 'warn' }, 'Allows arbitrary commands'));
  } else if (o.kind === 'choice') {
    b.append(h('b', null, o.label));
    if (o.sub) b.append(h('small', null, o.sub));
  } else if (o.where && o.label.endsWith(o.where)) {
    b.append(o.label.slice(0, -o.where.length).trim(), ' ', h('small', null, o.where));
  } else b.textContent = o.label;
  return b;
}
function secretCard(ev) {
  const s = ev.secret || {};
  const card = h('div', { class: 'wcard approval secret', dataset: { name: s.name || '' } });
  const title = h('div', { class: 'title' }, h('b', null, `${whoName(ev.who)} requested a secret`), h('span', { class:
    'sub' }, s.name ? `saved as ${s.name}` : ''));
  const head = h('div', { class: 'head' }, h('span', { class: 'badge' }, svg(KEY, 18)), title);
  const body = h('div', { class: 'body task' });
  if (s.label) body.append(h('b', null, s.label));
  if (s.reason) body.append(h('div', { class: 'md-body', html: md(s.reason) }));
  const field = h(s.multiline ? 'textarea' : 'input', {
    class: 'secret-value', autocomplete: 'new-password', spellcheck: false, autocapitalize: 'off',
    'aria-label': s.label || 'Secret', placeholder: s.multiline ? 'Paste secret' : 'Enter or paste secret',
    ...(s.multiline ? { rows: 4 } : { type: 'password' }),
    'data-1p-ignore': '', 'data-lpignore': 'true', 'data-bwignore': '', 'data-form-type': 'other',
  });
  const err = h('p', { class: 'err', hidden: true });
  const box = h('div', { class: 'secret-box' });
  if (s.replaces) box.append(h('p', { class: 'warn' }, `Replaces existing secret ${s.name}.`));
  box.append(field, h('small', null, 'Stored in a private file on the server and never posted to chat.'), err);
  const refuse = h('button', { class: 'btn tonal sl morph', type: 'button' }, 'Refuse');
  const give = h('button', { class: 'btn filled sl morph', type: 'button', disabled: true }, svg(ICON.check, 20),
    'Give');
  const foot = h('div', { class: 'foot' }, h('span', { class: 'left' }), refuse, give);
  card.append(head, body, box, foot);
  const buttons = [refuse, give];
  let inFlight = false;
  const busy = (on) => {
    inFlight = on;
    field.disabled = on;
    buttons.forEach((b) => { b.disabled = on || (b === give && !field.value.trim()); });
  };
  field.addEventListener('input', () => { err.hidden = true; if (!inFlight) busy(false); });
  const send = async (url, payload, what) => {
    if (inFlight) return;
    busy(true);
    try {
      const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body:
        JSON.stringify(payload) });
      if (r.status === 401) return toLogin();
      if (r.ok || r.status === 409) { field.value = ''; return; }
      const said = await r.json().catch(() => ({}));
      if (said.error) { err.textContent = said.error; err.hidden = false; }
      else snack(`Couldn't ${what}`);
    } catch { snack(`Couldn't ${what}`); }
    busy(false);
  };
  give.addEventListener('click', () => field.value.trim() && send(`api/approvals/${ev.aid}/secret`, { value:
    field.value }, 'send it'));
  refuse.addEventListener('click', () => send(`api/approvals/${ev.aid}`, { decision: 'deny' }, 'send your answer'));
  field.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !s.multiline && !e.isComposing) { e.preventDefault(); give.click(); }
  });
  card.expires = ev.expires || 0;
  approvals.set(ev.aid, card);
  capMap(approvals, 256, (k) => openApprovals.has(k));
  if (outcomes.has(ev.aid)) settle(outcomes.get(ev.aid)); else openApprovals.add(ev.aid);
  return card;
}
function approvalCard(ev) {
  if (ev.action === 'secret') return secretCard(ev);
  const perm = Array.isArray(ev.options);
  const question = ev.action === 'question';
  const card = h('div', { class:
    `wcard approval${perm ? ' perm' : ''}${ev.action === 'plan' ? ' plan' : ''}${question ? ' question' : ''}` });
  const badge = h('span', { class: 'badge' }, svg(ev.action === 'plan' ? PLAN : question ? ASK : LOCK, 18));
  const actor = whoName(ev.who);
  const who = ev.subagent ? `${actor}'s subagent` : actor;
  const title = h('div', { class: 'title' }, h('b', null, question ? `${who} asked a question` :
    `${who} wants to ${ev.target}`));
  const sub = approvalSub(ev);
  if (sub) title.append(h('span', { class: 'sub' }, sub));
  card.append(h('div', { class: 'head' }, badge, title));
  let body;
  if (perm && ev.action === 'edit') body = diffBody(ev.detail);
  else if (perm && ev.action === 'plan') body = h('div', { class: 'body plan', html: md(ev.detail || '') });
  else if (question) body = h('div', { class: 'body task md-body', html: md(ev.detail || '') });
  else body = h('div', { class: 'body cmd' }, ev.detail);
  card.append(body);
  const opts = perm ? ev.options : [{ id: 'deny', label: 'Deny' }, { id: 'once', label: 'Allow' }];
  const once = opts.find((o) => o.id === 'once'), denyOpt = opts.find((o) => o.id === 'deny');
  const buttons = [];
  const answer = async (decision, option, noteText, btn) => {
    buttons.forEach((b) => { b.disabled = true; b.classList.toggle('held', b !== btn); });
    const slow = setTimeout(() => { if (!btn) return; btn.classList.add('busy'); btn.append(loader('bare')); }, 200);
    try {
      await post(`api/approvals/${ev.aid}`, { decision, ...(perm ? { option } : {}), ...(noteText ? { note: noteText } :
        {}) });
    } catch (e) {
      if (e.message === '409' || outcomes.has(ev.aid)) return;
      buttons.forEach((b) => { b.disabled = false; b.classList.remove('held'); });
      snack("Couldn't send your answer", { label: 'Retry', run: () => answer(decision, option, noteText, btn) });
    } finally {
      clearTimeout(slow);
      btn?.classList.remove('busy');
      btn?.querySelector('.loader')?.remove();
    }
  };
  const extra = opts.filter((o) => o.id !== 'once' && o.id !== 'deny');
  if (extra.length) {
    const list = h('div', { class: 'choices m3x-seg' });
    for (const o of extra) {
      const b = choice(o);
      b.addEventListener('click', () => answer('approve', o.id, '', b));
      buttons.push(b);
      list.append(b);
    }
    card.append(list);
  }
  const foot = h('div', { class: 'foot' }, h('span', { class: 'left' }));
  const deny = h('button', { class: 'btn tonal sl morph', type: 'button' }, denyOpt?.label || 'Deny');
  const ok = h('button', { class: 'btn filled sl morph', type: 'button' }, svg(ICON.check, 20), once?.label || 'Allow');
  deny.addEventListener('click', () => answer('deny', 'deny', '', deny));
  ok.addEventListener('click', () => answer('approve', 'once', '', ok));
  buttons.push(deny, ok);
  if (perm) {
    const pen = h('button', { class: 'btn icon sl morph', type: 'button', title: question ? 'Write an answer' :
      'Add a note', 'aria-label': question ? 'Write an answer' : 'Add a note' }, svg(PEN, 18));
    buttons.push(pen);
    pen.addEventListener('click', () => {
      const field = h('textarea', { class: 'note', rows: 2, placeholder: question ? `Answer ${actor}` :
        `Note for ${actor}` });
      const cancel = h('button', { class: 'btn text sl', type: 'button' }, 'Cancel');
      const send = h('button', { class: 'btn filled sl', type: 'button' }, question ? 'Answer' : ev.action === 'plan' ?
        'Keep planning' : 'Deny with note');
      const noteFoot = h('div', { class: 'foot' }, h('span', { class: 'left' }), cancel, send);
      buttons.push(cancel, send);
      cancel.addEventListener('click', () => { field.remove(); noteFoot.remove(); foot.hidden = false; });
      send.addEventListener('click', () => (question ? answer('approve', 'other', field.value.trim(), send) : answer(
        'deny', 'deny', field.value.trim(), send)));
      foot.hidden = true;
      card.append(field, noteFoot);
      field.focus();
    });
    foot.append(pen);
  }
  foot.append(deny);
  if (!question) foot.append(ok);
  card.append(foot);
  card.expires = ev.expires || 0;
  approvals.set(ev.aid, card);
  capMap(approvals, 256, (k) => openApprovals.has(k));
  if (outcomes.has(ev.aid)) settle(outcomes.get(ev.aid)); else openApprovals.add(ev.aid);
  return card;
}
const openApprovals = new Set();
let batching = false;
function settle(done) {
  outcomes.set(done.aid, done);
  capMap(outcomes, 512);
  openApprovals.delete(done.aid);
  const card = approvals.get(done.aid);
  if (!card) return;
  const outcome = done.outcome;
  card.classList.add('settled', outcome);
  card.querySelectorAll('.secret-value').forEach((f) => { f.value = ''; });
  card.querySelectorAll('.foot, .choices, textarea.note, .secret-box').forEach((n) => n !== card.querySelector(
    '.foot') && n.remove());
  const foot = card.querySelector('.foot');
  foot.hidden = false;
  const had = card.contains(document.activeElement);
  foot.querySelectorAll('button').forEach((b) => b.remove());
  let text = OUTCOME[outcome] || outcome;
  if (outcome === 'expired') text = card.expires ? 'Timed out (denied)' : 'No answer (denied)';
  if (outcome === 'approved' && card.classList.contains('plan')) text = 'Approved';
  if (outcome === 'approved' && done.chosen === 'Allow') text = 'Allowed once';
  else if (outcome === 'approved' && done.chosen) text = done.chosen.replace(/^Always allow/, 'Always allowed').replace(
    /^Allow /, 'Allowed ');
  if (outcome === 'denied' && done.by === 'chat') text = 'Denied (replied in chat)';
  else if (outcome === 'denied' && done.note) text = `Denied: “${done.note}”`;
  if (card.classList.contains('question')) {
    text = { approved: `Answered: ${done.chosen || `“${done.note || ''}”`}`, expired: 'Timed out', denied:
      done.by === 'chat' ? 'Answered in chat' : 'Skipped' }[outcome] || text;
    card.querySelector('.head')?.remove();
  }
  if (card.classList.contains('secret')) text = { approved: `Saved as ${card.dataset.name}`, denied: 'Refused', expired:
    'Timed out (not given)' }[outcome] || text;
  const left = foot.querySelector('.left');
  left.textContent = text;
  left.tabIndex = -1;
  if (had) left.focus();
  if (!batching) render();
}
export const waitingApprovals = () => [...openApprovals].map((aid) => [aid, approvals.get(aid)]);

function pic(name, size) {
  const img = h('img', { class: 'pic', src: `api/files/${name}?w=thumb`, loading: 'lazy', alt: '', dataset: { name } });
  if (size?.[0] && size?.[1]) img.style.aspectRatio = `${size[0]} / ${size[1]}`;
  return img;
}
const FILE_ICON = { archive: ICON.archive, audio: ICON.audio, video: ICON.video, image: ICON.image, code: ICON.code,
  doc: ICON.doc };
const fileIcon = (kind) => FILE_ICON[kind] || FILE_ICON.doc;
const size = (n) => (n >= 1 << 20 ? `${(n / (1 << 20)).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`);
const KIND_LABEL = { pdf: 'PDF', archive: 'Zip', audio: 'Audio', video: 'Video', image: 'Image', code: 'Code', text:
  'Text', file: 'File' };
const KEEP = 30 * 86400;
export function fileChip(f, t, from = null) {
  const expired = t && Date.now() / 1000 - t > KEEP;
  const a = h(expired ? 'div' : 'a', { class: `fchip${expired ? ' expired' : ' sl'}`, ...(expired ? {} : { href:
    `api/uploads/${f.id}`, download: f.name }) });
  const what = from ? `${from}, ${size(f.size)}` : `${size(f.size)} ${KIND_LABEL[f.kind] || 'File'}`;
  chipBody(a, f.kind, f.name, expired ? `${what} (Expired)` : what, !expired);
  return a;
}
function chipBody(a, kind, name, what, arrow) {
  a.append(h('span', { class: 'ic' }, svg(fileIcon(kind), 20)), h('span', { class: 'txt' }, h('b', null, name), h(
    'small', null, what)));
  if (arrow) a.append(svg(ICON.download, 18));
}
function localChip(f) {
  const a = h(f.path ? 'a' : 'div', { class: `fchip${f.path ? ' sl file-link' : ' expired'}`, ...(f.path ? { href:
    '#file', dataset: { filePath: f.path }, title: f.path } : {}) });
  const label = KIND_LABEL[f.kind] || 'File';
  const what = f.denied ? 'Denied path' : f.size != null ? `${size(f.size)} ${label}` : `${label} (Missing)`;
  chipBody(a, f.kind, f.name || 'file', what, !!f.path);
  return a;
}
function localPic(f) {
  return h('img', { class: 'local-pic', src: `api/local?raw=1&w=thumb&path=${encodeURIComponent(f.path)}`, dataset: {
    localPath: f.path }, loading: 'lazy', alt: f.name || '' });
}
function sharer(ev, what) {
  if (!ev.from) return [];
  if (ev.worker) return [evline(ev, '', h('b', null, ev.from), ` ${what}`)];
  return [h('small', { class: 'from' }, `${ev.from} ${what}`)];
}
function sentFile(ev) {
  const fig = h('figure', { class: 'shown file' }, ...sharer(ev, 'sent you a file'), fileChip({ ...ev, id: ev.file },
    ev.t));
  if (ev.caption) fig.append(h('figcaption', null, ev.caption));
  return fig;
}
function shownArtifact(ev) {
  return h('figure', { class: 'shown artifact' }, ...sharer(ev, 'showed you an artifact'), artifactCard(ev));
}
const PEER_PREFIX = /^\[from peer [^\]]+\]\s*\n?/;
function message(ev) {
  if (ev.type === 'user' && ev.from_worker) {
    const head = h('button', { class: 'peer-head sl', type: 'button', dataset: { worker: ev.from_worker } },
      h('b', null, ev.from_name || ev.from_worker),
      ev.peer_cap > 0 && ev.peer_hop > 0 ? h('span', { class: 'peer-hop' }, `Hop ${ev.peer_hop}/${ev.peer_cap}`) : null,
      svg(ICON.chev, 14));
    return h('div', { class: 'msg peer', dataset: { t: ev.t } }, head, h('div', { class: 'peer-body', html: md(String(
      ev.text || '').replace(PEER_PREFIX, '')) }));
  }
  const node = h('div', { class: `msg ${ev.type}`, dataset: { t: ev.t } });
  if (ev.type === 'assistant') node.innerHTML = md(ev.text);
  else {
    if (ev.quote) node.append(anchor(ev.quote, ev.quote_id, ev.quote_lane || 't'));
    const local = ev.attachments || [];
    const shots = local.filter((f) => f.kind === 'image' && f.path);
    const docs = local.filter((f) => !shots.includes(f));
    if (ev.images?.length || shots.length) {
      const n = (ev.images?.length || 0) + shots.length;
      const pics = h('div', { class: `pics n${Math.min(n, 3)}${ev.text ? '' : ' only'}` });
      (ev.images || []).forEach((name, i) => pics.append(pic(name, ev.sizes?.[i])));
      shots.forEach((f) => pics.append(localPic(f)));
      node.append(pics);
    }
    if (ev.files?.length || docs.length) {
      const box = h('div', { class: 'files' });
      (ev.files || []).forEach((f) => box.append(fileChip(f, ev.t)));
      docs.forEach((f) => box.append(localChip(f)));
      node.append(box);
    }
    if (ev.text) node.append(h('div', { class: 'ubody', html: md(ev.text) }));
  }
  return node;
}
function shown(ev) {
  const img = pic(ev.file, ev.w && [ev.w, ev.h]);
  if (ev.w && ev.h) img.style.width = `min(100%, ${ev.w}px, calc(60vh * ${(ev.w / ev.h).toFixed(4)}))`;
  const fig = h('figure', { class: 'shown' }, ...sharer(ev, 'showed you an image'), img);
  if (ev.caption) fig.append(h('figcaption', null, ev.caption));
  return fig;
}
function limitText(ev) {
  const name = { five_hour: '5-hour', seven_day: 'Weekly' }[ev.window] || ev.window;
  const used = typeof ev.utilization === 'number' ? `${fmtPct(ev.utilization)} used, ` : '';
  const what = ev.status === 'rejected' ? 'limit reached' : ev.status === 'allowed' ? 'limit cleared' :
    `${used}ahead of pace`;
  return `${name} ${what}${ev.resets_at && ev.status !== 'allowed' ? `. Resets ${resets(ev.resets_at)}` : ''}`;
}
function resets(t) {
  const d = new Date(t * 1000);
  if (d.toDateString() === new Date().toDateString()) return clock(t);
  return `${d.toLocaleDateString('en', { weekday: 'short' })} ${clock(t)}`;
}
const REPEAT = 900;
const inTraj = (ev) => ev.lane === 't';
const said = new Map();
const REPLY = ICON.reply;
const ENDED = { done: 'finished', failed: 'failed', stopped: 'was stopped', interrupted: 'was interrupted' };
function noteText(ev) {
  let text = ev.text;
  for (const [t, was] of ev.clock || []) text = text.replace(was, clock(t));
  return text;
}
function stripPeerHeader(text) { return String(text || '').replace(/^\[from (?:peer|#)[^\]]*\]\n?/, ''); }
function hopCard(ev) {
  const isChan = ev.type === 'channel_message' || (ev.type === 'user' && !!ev.channel);
  const from = ev.from_name || ev.from_worker || 'peer';
  const to = isChan ? `#${ev.channel}` : (ev.to_name || ev.to_worker || 'peer');
  const hop = ev.hop ?? ev.peer_hop ?? 0, cap = ev.cap ?? ev.peer_cap ?? 0;
  const rawText = ev.type === 'user' ? stripPeerHeader(ev.text) : (ev.text || '');
  const body = h('div', { class: 'hop-body', hidden: true });
  if (isChan && Array.isArray(ev.recipients) && ev.recipients.length) body.append(h('div', { class: 'hop-sub' },
    `To: ${ev.recipients.join(', ')}`));
  else if (!isChan && ev.channel) body.append(h('div', { class: 'hop-sub' }, `via #${ev.channel}`));
  body.append(h('div', { class: 'hop-text', html: md(rawText) }));
  const chip = h('button', { class: 'hop-chip sl', type: 'button', 'aria-expanded': 'false' },
    h('span', { class: 'hop-ico' }, svg(isChan ? ICONS.Channel : ICONS.Peer, 15)),
    h('span', { class: 'hop-route' }, h('b', null, from), h('span', { class: 'hop-arrow' }, '→'), h('b', { class:
      'hop-dst' }, to)),
    ev.rotated ? h('span', { class: 'hop-tag' }, 'rotated') : null,
    hop > 0 && cap > 0 ? h('span', { class: 'hop-meta' }, `${hop}/${cap}`) : null,
    svg(ICON.down, 16, 'chev'));
  const node = h('div', { class: `hop ${isChan ? 'channel' : 'peer'}` }, chip);
  const snippet = firstLine(rawText);
  if (snippet) node.append(h('div', { class: 'hop-preview' }, snippet));
  node.append(body);
  chip.addEventListener('click', () => {
    const open = body.hidden;
    body.hidden = !open;
    node.classList.toggle('open', open);
    chip.setAttribute('aria-expanded', String(open));
  });
  return node;
}
function foldLabel(ev) {
  if (ev.type === 'worker') return `${ev.name} ${ENDED[ev.event] || ev.event}`;
  if (ev.type === 'peer_message') return `${ev.from_name || ev.from_worker} → ${ev.to_name || ev.to_worker}`;
  if (ev.type === 'channel_message') return `${ev.from_name || ev.from_worker} → #${ev.channel}`;
  if (ev.type === 'system') return noteText(ev).replace(/\.$/, '');
  if (ev.type === 'rate_limit') return limitText(ev);
  if (ev.type === 'assistant' && ev.re) return 'a reply to you';
  return '';
}
const quotable = new Map();
const VERB = { done: 'finished' };
function replyable(node, ev, text) {
  quotable.set(ev.id, { text, lane: ev.lane === 't' ? 't' : 'c', type: ev.type });
  capMap(quotable, 600);
  node.classList.add('replyable');
  node.dataset.rid = ev.id;
  node.append(h('button', { class: 'rbtn sl', type: 'button', title: 'Reply', 'aria-label': 'Reply', dataset: { reply:
    ev.id } }, svg(REPLY, 16)));
}
const firstLine = (t) => ((t || '').split('\n').find((x) => x.trim()) || '').replace(/^[#>*\-\s]+/, '').trim();
function anchor(text, id, lane) {
  const flat = text.replace(/\s+/g, ' ').trim();
  return h('button', { class: 're sl', type: 'button', dataset: { goto: id, lane } },
    svg(REPLY, 14), h('span', null, flat.length > 60 ? `${flat.slice(0, 60)}…` : flat));
}
const AFTER_CARD = 300;

export class Renderer {
  constructor(target, before = null, { lane = 'c', asks = new Map(), global = false } = {}) {
    this.target = target;
    this.before = before;
    this.lane = lane;
    this.global = global;
    this.day = null;
    this.activity = null;
    this.tools = new Map();
    this.notes = new Map();
    this.byId = new Map();
    this.asks = asks;
    this.runPill = null;
    this.lastUser = null;
    this.between = false;
    this.users = [];
    this.maxAnsweredRe = 0;
    this.turn = null;
    this.cur = null;
    this.spoken = new Set();
  }
  reset() {
    this.day = null; this.activity = null; this.liveAct = null;
    this.tools.clear(); this.notes.clear(); this.byId.clear();
    this.runPill = null; this.lastUser = null; this.between = false; this.users = []; this.maxAnsweredRe = 0;
    this.turn = null; this.from = null; this.cur = null; this.card = null; this.said = null; this.spoken.clear();
  }
  put(node, before = this.before) {
    this.card = null;
    if (this.cur && !node.dataset.id) node.dataset.id = this.cur;
    this.target.insertBefore(node, before);
    this.said = node.dataset.said || null;
    return node;
  }
  hoistTarget(re) {
    if (this.lane !== 'c' || !(re > 0)) return null;
    this.users = this.users.filter((u) => u.start.isConnected);
    const u = this.users.find((x) => x.id > re);
    return u && this.maxAnsweredRe < u.id ? u : null;
  }
  trig(ev) {
    const label = foldLabel(ev);
    if (ev.why && (ev.why === this.said || ev.why === label)) return;
    const text = ev.why ? `after ${ev.why}` : 'on its own';
    const prev = this.before ? this.before.previousElementSibling : this.target.lastElementChild;
    if (prev?.classList.contains('trig') && prev.textContent === text) return;
    this.put(h('div', { class: 'trig' }, text));
  }
  daily(ev) {
    if (ev.t && dayKey(ev.t) !== this.day) {
      this.day = dayKey(ev.t);
      this.put(h('div', { class: 'note day' }, dayLabel(ev.t)));
    }
  }
  ensureRunPill(ev) {
    if (!this.runPill?.node.isConnected) {
      this.cur = ev.id;
      this.daily(ev);
      this.runPill = new Run(true);
      this.put(this.runPill.node);
      this.activity = null;
      this.between = true;
    }
    return this.runPill;
  }
  fold(ev) {
    if (ev.type === 'approval_done') return;
    if (this.card?.done && (ev.t || 0) - this.card.done <= AFTER_CARD) return;
    if (ev.type === 'tool_result') { this.tools.get(ev.tool_id)?.toolResult?.(ev); return; }
    if (ev.type === 'tool') {
      if (ev.name === 'mcp__seimei__summon' || ev.name === 'AskUserQuestion' || ev.name === 'mcp__seimei__ask') return;
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      p.addTool(ev);
      if (ev.tool_id) { this.tools.set(ev.tool_id, p); capMap(this.tools, 512); }
      return;
    }
    if (ev.type === 'reasoning' || ev.type === 'update') {
      const text = (ev.text || '').trim();
      if (!text) return;
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      const span = p.addThought(text);
      if (ev.id != null) { this.byId.set(String(ev.id), { type: ev.type, span }); capMap(this.byId, 512); }
      return;
    }
    if (ev.type === 'worker') {
      if (ev.event === 'replied' || ev.event === 'settled') return;
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      p.addWorker(ev);
      return;
    }
    if (ev.type === 'peer_message' || ev.type === 'channel_message') {
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      p.addHop(ev);
      return;
    }
    if (ev.type === 'system' || ev.type === 'rate_limit') {
      const l = foldLabel(ev);
      if (!l) return;
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      p.addNote(l, ev.level === 'error' || ev.status === 'rejected');
      return;
    }
    if (ev.type === 'assistant' && ev.re) {
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      p.addTrajReply(ev);
    }
  }
  note(ev) {
    const seen = this.notes.get(ev.text);
    if (seen && seen.node.isConnected && (ev.t || 0) - seen.t < REPEAT) {
      seen.n++;
      seen.t = ev.t || seen.t;
      seen.node.dataset.n = `×${seen.n}`;
      return;
    }
    const node = this.put(h('div', { class: `note ${ev.level || ''}` }, noteText(ev)));
    this.notes.set(ev.text, { node, t: ev.t || 0, n: 1 });
    capMap(this.notes, 256);
  }
  live(info) {
    const a = info && this.tools.get(info.tool_id);
    if (this.liveAct && this.liveAct !== a) this.liveAct.unlive();
    this.liveAct = a && a.live(info.tool_id, info) ? a : null;
    return !!this.liveAct;
  }
  tick() { this.liveAct?.tick(); }
  update(ev) {
    const hit = ev.id != null && this.byId.get(String(ev.id));
    if (!hit) return false;
    if ((ev.type === 'reasoning' || ev.type === 'update') && hit.span) {
      const text = (ev.text || '').trim();
      if (text) hit.span.textContent = text;
      return true;
    }
    if (ev.type === 'assistant' && hit.node) {
      if (ev.text) said.set(ev.id, ev.text);
      const re = hit.node.querySelector(':scope > .re');
      const rbtn = hit.node.querySelector(':scope > .rbtn');
      const replyBtn = hit.node.querySelector(':scope > .reply-btn');
      hit.node.innerHTML = md(ev.text || '');
      if (re) hit.node.prepend(re);
      if (rbtn) hit.node.append(rbtn);
      if (replyBtn) hit.node.append(replyBtn);
      if (quotable.has(ev.id)) quotable.get(ev.id).text = ev.text || '';
      return true;
    }
    return false;
  }
  offer(ev) {
    const at = this.target.querySelector(`[data-id="${ev.re}"]`);
    if (!at || at.nextElementSibling?.dataset.ask) return;
    const b = h('button', { class: 'btn tonal sl offerbtn', type: 'button', dataset: { ask: ev.re } }, svg(THR, 20), h(
      'span', null, 'Ask on the side'));
    at.after(b);
  }
  add(ev) {
    if (ev.type === 'approval_done') {
      if (this.card?.aid === ev.aid) this.card.done = ev.t || Date.now() / 1000;
      return settle(ev);
    }
    if (ev.type === 'offer') return this.offer(ev);
    this.cur = ev.id;
    const compactChat = this.global && this.lane === 'c';
    const hoist = ev.type === 'assistant' && !ev.re_pin && ev.re ? this.hoistTarget(ev.re) : null;
    if (ev.type === 'tool' && (ev.name === 'mcp__seimei__summon' || ev.name === 'AskUserQuestion' ||
      ev.name === 'mcp__seimei__ask')) return;
    if (compactChat) {
      if (ev.type === 'tool') {
        const p = this.ensureRunPill(ev);
        p.addTool(ev);
        if (ev.tool_id) { this.tools.set(ev.tool_id, p); capMap(this.tools, 512); }
        return;
      }
      if (ev.type === 'tool_result') {
        const t = this.tools.get(ev.tool_id);
        if (t?.toolResult) t.toolResult(ev); else t?.result?.(ev);
        return;
      }
      if (ev.type === 'update' || ev.type === 'reasoning') {
        const text = (ev.text || '').trim();
        if (!text) return;
        const p = this.ensureRunPill(ev);
        const span = p.addThought(text);
        if (ev.id != null) { this.byId.set(String(ev.id), { type: ev.type, span }); capMap(this.byId, 512); }
        return;
      }
      if (ev.type === 'peer_message' || ev.type === 'channel_message') { this.ensureRunPill(ev).addHop(ev); return; }
      if (ev.type === 'worker' && ev.event !== 'asking') {
        const open = this.asks.get(ev.worker);
        if (open && ev.event !== 'summoned') {
          open.classList.replace('asking', 'asked');
          open.querySelector('.foot')?.remove();
          open.querySelector('.settle')?.remove();
          const word = ev.event === 'settled' && ev.by === 'user' ? 'Done' : ['replied', 'done', 'settled'].includes(
            ev.event) ? 'Answered' : 'Closed';
          open.querySelector('.title').append(h('span', { class: 'meta' }, word));
          this.asks.delete(ev.worker);
        }
        if (ev.event === 'replied' || ev.event === 'settled') return;
        this.ensureRunPill(ev).addWorker(ev);
        return;
      }
    }
    if (ev.type !== 'tool_result' && !hoist) this.runPill = null;
    if (!hoist) this.daily(ev);
    if (this.lane === 't' && ev.turn && ev.turn !== this.turn && ev.type !== 'tool_result') {
      this.turn = ev.turn;
      this.activity?.finish();
      this.activity = null;
      this.trig(ev);
    } else if (this.lane === 't' && !ev.turn) this.turn = null;
    if (ev.type === 'tool') {
      if (!this.activity) { this.activity = new Run(false); this.put(this.activity.node); }
      this.activity.addTool(ev);
      this.tools.set(ev.tool_id, this.activity);
      capMap(this.tools, 512);
      return;
    }
    if (ev.type === 'tool_result') { this.tools.get(ev.tool_id)?.result?.(ev); return; }
    if (ev.type === 'update' || ev.type === 'reasoning') {
      const text = (ev.text || '').trim();
      if (!text) return;
      if (!this.activity) { this.activity = new Run(false); this.put(this.activity.node); }
      const span = this.activity.addThought(text);
      if (ev.id != null) { this.byId.set(String(ev.id), { type: ev.type, span }); capMap(this.byId, 512); }
      return;
    }
    if (!hoist && !ev.command) this.activity = null;
    if (ev.type === 'voice_end' || ev.type === 'voice_summary') return;
    if (ev.type === 'user' && ev.from_worker) { this.put(hopCard(ev)); return; }
    if (ev.type === 'user' || ev.type === 'assistant') {
      if (this.global && ev.text) { said.set(ev.id, ev.text); capMap(said, 600); }
      let userStart = null;
      if (ev.type === 'user' && ev.thread) userStart = this.put(threadLine(ev));
      if (ev.type === 'user' && ev.from) {
        const trig = this.put(h('div', { class: 'trig sender' }, ev.from === 'seimei' ? brand() : ev.from));
        userStart ??= trig;
      }
      const node = this.put(message(ev), hoist ? hoist.start : this.before);
      userStart ??= node;
      if (ev.type === 'assistant' && ev.id != null) { this.byId.set(String(ev.id), { type: 'assistant', node }); capMap(
        this.byId, 512); }
      if (ev.type === 'user' && ev.voice) { this.spoken.add(ev.id); capSet(this.spoken, 512); }
      if (ev.voice || (ev.type === 'assistant' && this.spoken.has(ev.re))) node.classList.add('voiced');
      if (ev.type === 'user') {
        if (this.lane === 'c' && ev.id) {
          this.users.push({ id: ev.id, start: userStart, prevUser: this.lastUser, prevBetween: this.between });
          if (this.users.length > 64) this.users.shift();
        }
        this.lastUser = ev.id;
        this.between = false;
      } else if (hoist) {
        if (ev.re > this.maxAnsweredRe) this.maxAnsweredRe = ev.re;
        if ((hoist.prevUser !== ev.re || hoist.prevBetween) && ((this.global && said.has(ev.re)) || ev.re_text)) {
          node.prepend(anchor((this.global && said.get(ev.re)) || ev.re_text, ev.re, 'c'));
        }
        hoist.prevBetween = false;
      } else if (ev.re && (ev.re_pin || ev.re !== this.lastUser || this.between) && ((this.global && said.has(ev.re)) ||
        ev.re_text)) {
        if (ev.re > this.maxAnsweredRe) this.maxAnsweredRe = ev.re;
        node.prepend(anchor((this.global && said.get(ev.re)) || ev.re_text, ev.re, 'c'));
        this.between = false;
      } else if (ev.re && ev.re > this.maxAnsweredRe) this.maxAnsweredRe = ev.re;
      if (this.global && ev.type === 'assistant') replyable(node, ev, ev.text || '');
      if (this.lane === 't' && ev.type === 'assistant') {
        node.append(h('button', { class: 'reply-btn sl', type: 'button', dataset: { reply: ev.id } }, 'Reply in chat'));
      }
      return;
    }
    if (ev.lane !== 'c') this.between = true;
    if (ev.type === 'system') this.note(ev);
    else if (ev.type === 'peer_message' || ev.type === 'channel_message') this.put(hopCard(ev));
    else if (ev.type === 'worker') {
      const open = this.asks.get(ev.worker);
      if (open && ev.event !== 'summoned') {
        open.classList.replace('asking', 'asked');
        open.querySelector('.foot')?.remove();
        open.querySelector('.settle')?.remove();
        const word = ev.event === 'settled' && ev.by === 'user' ? 'Done' : ['replied', 'done', 'settled'].includes(
          ev.event) ? 'Answered' : 'Closed';
        open.querySelector('.title').append(h('span', { class: 'meta' }, word));
        this.asks.delete(ev.worker);
      }
      const node = workerCard(ev);
      if (!node) return;
      const saidLabel = foldLabel(ev);
      node.dataset.said = saidLabel;
      const prev = this.before ? this.before.previousElementSibling : this.target.lastElementChild;
      if (saidLabel && prev?.classList.contains('trig') && prev.textContent === `after ${saidLabel}`) prev.remove();
      const card = this.put(node);
      if (ev.event === 'asking') this.asks.set(ev.worker, card);
      if (VERB[ev.event]) replyable(card, ev, `${ev.name} ${VERB[ev.event]}: ${firstLine(ev.text)}`);
    } else if (ev.type === 'image') this.put(shown(ev));
    else if (ev.type === 'file') this.put(sentFile(ev));
    else if (ev.type === 'artifact') this.put(shownArtifact(ev));
    else if (ev.type === 'approval') {
      const label = ev.action === 'question' ? `${whoName(ev.who)} asked a question` : ev.action === 'secret' ?
        `${whoName(ev.who)} requested a secret` : `${whoName(ev.who)} wants to ${ev.target}`;
      replyable(this.put(approvalCard(ev)), ev, label);
      this.card = { aid: ev.aid, done: outcomes.get(ev.aid)?.t ?? null };
    } else if (ev.type === 'rate_limit') this.put(h('div', { class:
      `note ${ev.status === 'rejected' ? 'error' : 'warn'}` }, limitText(ev)));
  }
}

const asks = new Map();
export const main = new Renderer(thread, null, { asks, global: true });
const trail = new Renderer(traj, null, { lane: 't', asks, global: true });
function route(ev, chat = main, t = trail) {
  if (inTraj(ev)) { t.add(ev); chat.fold(ev); }
  else chat.add(ev);
}

// ---------- live state ----------
let lastComposer = '', stopping = false, stopTimer = 0;
function clearStopping() { stopping = false; clearTimeout(stopTimer); stopTimer = 0; }
function updateComposer() {
  if (!S.session.busy && stopping) clearStopping();
  const typing = input.value.trim() !== '' || attachments.length > 0;
  const stop = !!(S.session.busy && !typing);
  const send = !stop;
  const key = `${typing}:${stop}:${send}:${stopping}`;
  if (key === lastComposer) return;
  lastComposer = key;
  stopBtn.hidden = !stop;
  stopBtn.disabled = stopping;
  stopBtn.classList.toggle('stopping', stopping);
  stopBtn.setAttribute('aria-label', stopping ? 'Stopping' : 'Stop');
  sendBtn.hidden = !send;
  sendBtn.disabled = !typing;
}
function syncWorking() {
  const waiting = waitingApprovals().length > 0;
  const liveHere = !!(live && live.parentNode === (S.lane === 't' ? traj : thread));
  const hide = !(S.online && S.session.busy && !liveHere) || waiting;
  if (working.hidden === hide) return;
  working.hidden = hide;
  if (!hide && S.lane !== 'k' && following()) requestAnimationFrame(toBottom);
}
export function render() {
  const s = !S.online ? (S.awaySince ? 'away' : 'connecting') : !S.session.connected ? 'starting' : waitingApprovals(
    ).length ? 'waiting' : S.session.busy ? 'working' : 'idle';
  const text = { away: '', connecting: 'Connecting…', starting: 'Session starting…', waiting: '', working: 'Working',
    idle: '' }[s];
  S.status = { s, text };
  document.body.classList.toggle('offline', !S.online && !!S.awaySince);
  const away = !!(S.awaySince && Date.now() - S.awaySince > 4000 && !S.online);
  if (away && $('away').hidden) requestAnimationFrame(toBottom);
  $('away').hidden = !away;
  if (S.awaySince) $('away-since').textContent = `Since ${clock(S.awaySince / 1000)}. Reconnects on its own.`;
  syncWorking();
  hello();
  updateComposer();
  hooks.chrome();
}

const STREAM_FLUSH_MS = 50;
let frame = 0, liveTimer = 0, liveDirty = false, liveLastFlush = 0, stickLive = false;
function flushLive() {
  frame = 0; liveTimer = 0; liveDirty = false; liveLastFlush = performance.now();
  const stick = stickLive || pinned;
  stickLive = false;
  if (live) richLive();
  if (stick) toBottom();
}
function scheduleLive() {
  liveDirty = true;
  if (document.hidden || frame || liveTimer) return;
  const wait = Math.max(0, STREAM_FLUSH_MS - (performance.now() - liveLastFlush));
  if (wait <= 4) frame = requestAnimationFrame(flushLive);
  else liveTimer = setTimeout(() => { liveTimer = 0; if (!document.hidden && liveDirty && !frame) frame =
    requestAnimationFrame(flushLive); }, wait);
}
document.addEventListener('visibilitychange', () => { if (!document.hidden && live && liveDirty) scheduleLive(); });
export function clearLive() {
  if (frame) { cancelAnimationFrame(frame); frame = 0; }
  if (liveTimer) { clearTimeout(liveTimer); liveTimer = 0; }
  liveDirty = false; stickLive = false;
  if (live) { unobserveClips(live); live.remove(); }
  live = null; liveText = ''; liveFrozenNodes = 0; liveRe = null;
}
export function onDelta(text, lane, re = null) {
  liveText += text;
  if (!live) {
    stickLive = pinned;
    live = h('div', { class: 'msg assistant live', hidden: lane !== (S.lane === 't' ? 't' : 'c') });
    liveFrozenNodes = 0;
    liveRe = typeof re === 'number' && re > 0 ? re : null;
    if (lane === 't') traj.append(live);
    else {
      const before = liveRe ? (main.hoistTarget(liveRe)?.start || (pending.size && main.lastUser === liveRe ?
        thread.querySelector(':scope > .msg.user.pending') : null)) : null;
      thread.insertBefore(live, before);
    }
    syncWorking();
    if (document.hidden) liveDirty = true; else flushLive();
    return;
  }
  scheduleLive();
}

const MAX_DOM = 600, TRIM_TO = 450, HARD_MAX_DOM = 1600, HARD_TRIM_TO = 1200;
function trimLane(box, maxDom = MAX_DOM, trimTo = TRIM_TO) {
  if (box.childElementCount <= maxDom) return false;
  const kids = box.children;
  let cutId = 0;
  for (let i = Math.max(0, kids.length - trimTo); i < kids.length; i++) {
    const id = Number(kids[i].dataset.id);
    if (id > 0) { cutId = id; break; }
  }
  if (!cutId) return false;
  let removed = false, cur = box.firstElementChild;
  while (cur) {
    const next = cur.nextElementSibling;
    const id = Number(cur.dataset.id);
    if (id >= cutId) break;
    const keep = cur.classList.contains('older') || cur.classList.contains('empty') || cur.classList.contains(
      'traj-empty') || cur.classList.contains('live')
      || cur.classList.contains('asking') || (cur.classList.contains('approval') && !cur.classList.contains('settled'));
    if (!keep) { unobserveClips(cur); cur.remove(); removed = true; }
    cur = next;
  }
  return removed;
}
function trimLiveDom(hard = false) {
  const maxDom = hard ? HARD_MAX_DOM : MAX_DOM, trimTo = hard ? HARD_TRIM_TO : TRIM_TO;
  const trimmed = trimLane(thread, maxDom, trimTo) | trimLane(traj, maxDom, trimTo);
  if (!trimmed) return;
  let minId = Infinity;
  for (const box of [thread, traj]) {
    for (let cur = box.firstElementChild; cur; cur = cur.nextElementSibling) {
      const id = Number(cur.dataset.id);
      if (id > 0) { if (id < minId) minId = id; break; }
    }
  }
  if (Number.isFinite(minId) && (!firstId || minId > firstId)) firstId = minId;
  older.hidden = olderT.hidden = !firstId || firstId <= 1;
}
export function finishReplay() {
  trimLiveDom();
  if (pinned || nearBottom()) toBottom();
}
export function addEvent(ev, replaying = false) {
  const stick = pinned || nearBottom() || ev.type === 'user';
  if (ev.id && firstId === null) { firstId = ev.id; older.hidden = olderT.hidden = firstId <= 1; }
  if (ev.type === 'user' && ev.cid && pending.has(ev.cid)) removePending(ev.cid);
  if (ev.type === 'assistant' && !ev.command) clearLive();
  const firstPending = ev.type === 'assistant' && !ev.re_pin && ev.re && !inTraj(ev) && pending.size > 0 &&
    main.lastUser === ev.re
    ? thread.querySelector(':scope > .msg.user.pending') : null;
  if (firstPending) main.before = firstPending;
  try { route(ev); } finally { if (firstPending) main.before = null; }
  const liveHoisted = live && live.parentNode === thread && liveRe && (main.hoistTarget(liveRe) || (pending.size > 0 &&
    main.lastUser === liveRe));
  if (live && !liveHoisted) live.parentNode.append(live);
  hello();
  if (stick) {
    if (!replaying) trimLiveDom(false);
    toBottom();
  } else {
    if (!replaying && (thread.childElementCount > HARD_MAX_DOM || traj.childElementCount > HARD_MAX_DOM)) trimLiveDom(
      true);
    if (!replaying && /^(user|assistant|approval|worker|image|artifact)$/.test(ev.type) && !/^(replied|settled)$/.test(
      ev.event) && inTraj(ev) === (S.lane === 't')) {
      missed++;
      jumpState();
    }
  }
  if (!replaying) say(spoken(ev));
}
function spoken(ev) {
  if (ev.type === 'assistant') return `${brand()} replied`;
  if (ev.type === 'approval') return `${whoName(ev.who)} wants to ${ev.target || ev.action}`;
  if (ev.type === 'approval_done') return approvals.get(ev.aid)?.querySelector('.foot .left')?.textContent || '';
  if (ev.type === 'worker' && ev.event === 'asking') return `${ev.name} asks: ${oneSentence(ev.text || '')}`;
  if (ev.type === 'worker' && ev.event === 'done') return `${ev.name} finished`;
  if (ev.type === 'worker' && ev.event === 'failed') return `${ev.name} failed`;
  return '';
}
function hello() {
  const empty = (t) => {
    for (let c = t.firstElementChild; c; c = c.nextElementSibling) if (!c.matches(
      '.older, .note.day, .traj-empty, [hidden]')) return false;
    return true;
  };
  const isEmpty = empty(thread);
  const connecting = $('connecting');
  const showConnecting = S.lane === 'c' && isEmpty && !S.online && !S.awaySince;
  if (connecting) connecting.hidden = !showConnecting;
  $('hello').hidden = S.lane !== 'c' || !isEmpty || showConnecting;
  $('traj-empty').hidden = !empty(traj);
}

S.lane = 'c';
export function showLane(lane, goto = null) {
  const targetTab = lane === 't' ? 'trajectory' : lane === 'k' ? 'tasks' : 'chat';
  if (S.tab !== targetTab) { S.lane = lane; hooks.goTab?.(targetTab); }
  else { S.lane = lane; document.body.dataset.lane = lane; }
  if (live) live.hidden = live.parentNode !== (lane === 't' ? traj : thread);
  syncWorking();
  hello();
  if (goto) {
    requestAnimationFrame(() => {
      const sc = lane === 't' ? trajLog : log;
      if (flash(lane === 't' ? traj : thread, goto)) {
        if (lane === 't') pinnedT = nearBottom(sc); else pinned = nearBottom(sc);
      }
      jumpState();
      hooks.lift?.();
    });
  } else if (lane === 't' && pinnedT) {
    requestAnimationFrame(() => { trajLog.scrollTop = trajLog.scrollHeight; jumpState(); hooks.lift?.(); });
  } else { jumpState(); hooks.lift?.(); }
}

let firstId = null, loadingOlder = false;
export function resetChat() {
  clearLive();
  asks.clear(); approvals.clear(); openApprovals.clear(); outcomes.clear(); said.clear(); quotable.clear();
  for (const box of [thread, traj]) {
    let cur = box.firstElementChild;
    while (cur) {
      const next = cur.nextElementSibling;
      const keep = cur === older || cur === olderT || cur.classList.contains('traj-empty') || cur.classList.contains(
        'pending');
      if (!keep) { unobserveClips(cur); cur.remove(); }
      cur = next;
    }
  }
  main.reset(); trail.reset();
  if (pending.size) thread.append(...pending.values());
  firstId = null; missed = 0;
  older.hidden = olderT.hidden = true;
  jumpState(); hello();
}
export function loadHistory(r) {
  restoreOutbox(r.events);
  batching = true;
  try {
    r.events.forEach((ev) => {
      if (ev.type === 'user' && ev.cid && pending.has(ev.cid)) removePending(ev.cid);
      route(ev);
    });
  } finally { batching = false; }
  if (pending.size) thread.append(...pending.values());
  firstId = r.events[0]?.id ?? null;
  older.hidden = olderT.hidden = !firstId || firstId <= 1;
  hello();
  toBottom();
}
async function loadOlder(limit = 200) {
  if (loadingOlder || !firstId) return;
  loadingOlder = true;
  older.disabled = olderT.disabled = true;
  try {
    const r = await getJSON(`api/history?before=${firstId}&limit=${limit}`);
    if (!r || !Array.isArray(r.events)) return;
    if (!r.events.length) { older.hidden = olderT.hidden = true; return; }
    const height = log.scrollHeight, heightT = trajLog.scrollHeight;
    const anchor = older.nextSibling;
    const anchorT = traj.querySelector(':scope > :not(.older, .traj-empty)');
    const frag = document.createDocumentFragment(), fragT = document.createDocumentFragment();
    const page = new Renderer(frag, null, { asks, global: true });
    const pageT = new Renderer(fragT, null, { lane: 't', asks, global: true });
    batching = true;
    try { r.events.forEach((ev) => route(ev, page, pageT)); } finally { batching = false; }
    thread.insertBefore(frag, anchor);
    traj.insertBefore(fragT, anchorT);
    for (const a of [anchor, anchorT]) if (a?.classList?.contains('day') && a.textContent === dayLabel(r.events.at(
      -1).t)) a.remove();
    firstId = r.events[0].id;
    older.hidden = olderT.hidden = firstId <= 1;
    log.scrollTop += log.scrollHeight - height;
    trajLog.scrollTop += trajLog.scrollHeight - heightT;
  } finally {
    loadingOlder = false;
    older.disabled = olderT.disabled = false;
  }
}
older.addEventListener('click', () => loadOlder());
olderT.addEventListener('click', () => loadOlder());
export async function goToEvent(lane, id) {
  while (firstId > id) {
    const was = firstId;
    await loadOlder(Math.min(firstId - id + 20, 1000));
    if (firstId === was) break;
  }
  showLane(lane, id);
}

// ---------- composer ----------
const inputSize = { base: 0, h: 0, len: 0 };
export function autosize() {
  autosizeField(input, inputSize, 168, () => {
    if (pinned) log.scrollTop = log.scrollHeight;
    if (!jump.hidden) positionJump();
  });
}
const DRAFT = 'seimei.draft';
let draftTimer = 0;
function saveDraft(now = false) {
  const flush = () => {
    draftTimer = 0;
    try { if (input.value) localStorage.setItem(DRAFT, input.value); else localStorage.removeItem(DRAFT); } catch {}
  };
  if (now) { if (draftTimer) clearTimeout(draftTimer); flush(); }
  else if (!draftTimer) draftTimer = setTimeout(flush, 300);
}
try { input.value = localStorage.getItem(DRAFT) || ''; } catch {}

$('composer').addEventListener('submit', async (e) => {
  e.preventDefault();
  const text = input.value.trim();
  const sending = attachments.splice(0);
  if (!text && !sending.length) return;
  if (!S.online && sending.length) { attachments.push(...sending); snack("You're offline. Draft saved."); return; }
  sentDictated(text);
  closeSlashMenu();
  slashDismissed = null;
  input.value = '';
  autosize();
  renderAttachments();
  for (const a of sending) if (a.kind === 'file' && a.url) URL.revokeObjectURL(a.url);
  saveDraft(true);
  const reply = replyTo;
  quoteOff();
  if (!S.online) queueOffline(text, reply); else deliver(text, sending, reply);
});

let replyTo = null;
function replyIn(id) {
  replyTo = { id, ...(quotable.get(id) || { text: said.get(id) || '', lane: 't' }) };
  $('quote-text').textContent = `Replying to: ${replyTo.text.replace(/\s+/g, ' ').trim()}`;
  $('quote').hidden = false;
  showLane('c');
  input.focus();
}
function quoteOff() { replyTo = null; $('quote').hidden = true; }
$('quote-x').addEventListener('click', quoteOff);

const pending = new Map(), outbox = new Map();
const OUTBOX_KEY = 'seimei.outbox';
let outboxRestored = false, flushingOutbox = false;
function saveOutbox() {
  try {
    const items = [];
    for (const item of outbox.values()) if ((item.queued || item.failed) && !item.sending.length) items.push({ cid:
      item.cid, text: item.text, reply: item.reply });
    if (items.length) localStorage.setItem(OUTBOX_KEY, JSON.stringify(items)); else localStorage.removeItem(OUTBOX_KEY);
  } catch {}
}
function removePending(cid) {
  const p = pending.get(cid);
  if (p) {
    for (const img of p.querySelectorAll('img[src^="blob:"]')) URL.revokeObjectURL(img.src);
    p.remove();
    pending.delete(cid);
  }
  if (outbox.delete(cid)) saveOutbox();
}
function pendingBubble(cid, text, sending, reply) {
  const node = h('div', { class: 'msg user pending', dataset: { cid } });
  if (reply) node.append(anchor(reply.text, reply.id, reply.lane || 't'));
  const imgs = sending.filter((a) => a.kind === 'image');
  if (imgs.length) node.append(h('div', { class: `pics n${Math.min(imgs.length, 3)}${text ? '' : ' only'}` },
    ...imgs.map((a) => h('img', { class: 'pic', src: a.url }))));
  const docs = sending.filter((a) => a.kind === 'file');
  if (docs.length) node.append(h('div', { class: 'files' }, ...docs.map((a) => h('div', { class: 'fchip' }, a.name))));
  if (text) node.append(document.createTextNode(text));
  return node;
}
function attachPendingActions(item, label, showRetry) {
  item.node.querySelector('.failed-acts')?.remove();
  const row = h('div', { class: 'failed-acts' }, h('span', null, label));
  const edit = h('button', { class: 'retry sl', type: 'button' }, 'Edit');
  const del = h('button', { class: 'retry sl', type: 'button' }, 'Delete');
  if (showRetry) {
    const again = h('button', { class: 'retry sl', type: 'button' }, 'Retry');
    again.addEventListener('click', () => {
      const { cid, text, sending, reply } = item;
      removePending(cid);
      deliver(text, sending.filter((a) => a.kind !== 'file' || a.id), reply, cid);
    });
    row.append(again);
  }
  row.append(edit, del);
  edit.addEventListener('click', () => {
    const { cid, text, reply } = item;
    removePending(cid);
    if (text) { input.value = input.value ? `${text}\n${input.value}` : text; autosize(); updateComposer(); saveDraft(
      true); }
    if (reply) replyIn(reply.id); else input.focus();
    hello();
  });
  del.addEventListener('click', () => { removePending(item.cid); hello(); });
  item.node.append(row);
}
function queueOffline(text, reply = null, existingCid = null, scroll = true) {
  const cid = existingCid || Math.random().toString(36).slice(2, 12);
  if (pending.has(cid)) return;
  const node = pendingBubble(cid, text, [], reply);
  node.classList.add('queued');
  const item = { cid, text, sending: [], reply, node, queued: true, failed: false, inflight: false };
  pending.set(cid, node);
  outbox.set(cid, item);
  attachPendingActions(item, 'Queued. Sends when online.', false);
  saveOutbox();
  if (scroll) {
    if (S.lane !== 'c') showLane('c');
    thread.append(node);
    if (live?.parentNode === thread && !liveRe) thread.append(live);
    hello();
    toBottom();
  }
}
function restoreOutbox(events = []) {
  if (outboxRestored) return;
  outboxRestored = true;
  let saved;
  try { saved = JSON.parse(localStorage.getItem(OUTBOX_KEY) || '[]'); } catch { saved = []; }
  if (!Array.isArray(saved) || !saved.length) return;
  const echoed = new Set(events.filter((e) => e.type === 'user' && e.cid).map((e) => e.cid));
  for (const s of saved) if (s?.cid && s?.text && !echoed.has(s.cid)) queueOffline(s.text, s.reply || null, s.cid,
    false);
  saveOutbox();
}
async function flushPending() {
  if (flushingOutbox || !S.online) return;
  flushingOutbox = true;
  try {
    const todo = [...outbox.values()].filter((it) => !it.inflight && (it.queued || it.failed));
    for (const it of todo) {
      if (!S.online) break;
      if (!outbox.has(it.cid)) continue;
      const ready = it.sending.filter((a) => a.kind !== 'file' || a.id);
      if (it.sending.some((a) => a.kind === 'file' && !a.id)) continue;
      removePending(it.cid);
      await deliver(it.text, ready, it.reply, it.cid);
    }
  } finally { flushingOutbox = false; }
}
hooks.flushPending = flushPending;
async function deliver(text, sending, reply = null, retryCid = null) {
  const cid = retryCid || Math.random().toString(36).slice(2, 12);
  const node = pendingBubble(cid, text, sending, reply);
  const item = { cid, text, sending, reply, node, queued: false, failed: false, inflight: true };
  pending.set(cid, node);
  outbox.set(cid, item);
  if (S.lane !== 'c') showLane('c');
  thread.append(node);
  if (live?.parentNode === thread && !liveRe) thread.append(live);
  hello();
  toBottom();
  try {
    await Promise.all(sending.map((a) => a.upload).filter(Boolean));
    if (sending.some((a) => a.kind === 'file' && !a.id)) throw new Error('upload');
    await post('api/send', { text, cid, reply: reply?.id, images: sending.filter((a) => a.kind === 'image').map((a) => (
      { data: a.data })), files: sending.filter((a) => a.kind === 'file').map((a) => a.id) });
    item.inflight = false;
  } catch {
    item.inflight = false;
    if (!pending.has(cid)) return;
    item.failed = true;
    node.classList.add('failed');
    attachPendingActions(item, 'Failed to send.', true);
    saveOutbox();
  }
}

// ---------- slash commands ----------
const slashMenu = $('slash-menu');
let slashCommands = [], slashItems = [], slashActive = 0, slashDismissed = null;
export function setCommands(list) {
  slashCommands = Array.isArray(list) ? list.filter((c) => c && typeof c.name === 'string' && c.name.trim()) : [];
  updateSlashMenu();
}
function closeSlashMenu() {
  if (!slashMenu) return;
  slashMenu.hidden = true;
  slashMenu.replaceChildren();
  slashItems = [];
  slashActive = 0;
}
function renderSlashMenu() {
  if (!slashMenu) return;
  if (!slashItems.length) return closeSlashMenu();
  slashMenu.replaceChildren();
  slashItems.forEach((cmd, idx) => {
    const row = h('button', { class: `slash-item sl${idx === slashActive ? ' on' : ''}`, type: 'button', role: 'option',
      'aria-selected': idx === slashActive ? 'true' : 'false' },
      h('span', { class: 'slash-head' }, h('span', { class: 'slash-name' }, `/${cmd.name}`), cmd.args ? h('span', {
        class: 'slash-args' }, cmd.args) : null),
      cmd.summary ? h('span', { class: 'slash-summary' }, cmd.summary) : null);
    row.addEventListener('mousedown', (e) => e.preventDefault());
    row.addEventListener('mouseenter', () => {
      if (slashActive === idx) return;
      slashActive = idx;
      for (let i = 0; i < slashMenu.children.length; i++) {
        slashMenu.children[i].classList.toggle('on', i === slashActive);
        slashMenu.children[i].setAttribute('aria-selected', i === slashActive ? 'true' : 'false');
      }
    });
    row.addEventListener('click', () => pickSlashCommand(cmd, true));
    slashMenu.append(row);
  });
  slashMenu.hidden = false;
  slashMenu.children[slashActive]?.scrollIntoView?.({ block: 'nearest' });
}
function updateSlashMenu() {
  if (!slashMenu || !slashCommands.length) return closeSlashMenu();
  const val = input.value;
  if (slashDismissed != null && val !== slashDismissed) slashDismissed = null;
  if (slashDismissed != null || !/^\/[^\s]*$/.test(val)) return closeSlashMenu();
  const prefix = val.slice(1).toLowerCase();
  const prevName = slashItems[slashActive]?.name;
  slashItems = slashCommands.filter((c) => c.name.toLowerCase().startsWith(prefix));
  if (!slashItems.length) return closeSlashMenu();
  const kept = prevName ? slashItems.findIndex((c) => c.name === prevName) : -1;
  slashActive = kept >= 0 ? kept : 0;
  renderSlashMenu();
}
function pickSlashCommand(cmd, runIfNoArgs) {
  closeSlashMenu();
  slashDismissed = null;
  if (!cmd.args && runIfNoArgs) {
    input.value = `/${cmd.name}`;
    autosize(); updateComposer(); saveDraft(true);
    $('composer').requestSubmit();
    return;
  }
  input.value = `/${cmd.name}${cmd.args ? ' ' : ''}`;
  autosize(); updateComposer(); saveDraft();
  input.focus();
  input.setSelectionRange?.(input.value.length, input.value.length);
}
input.addEventListener('input', () => { autosize(); updateComposer(); saveDraft(); updateSlashMenu(); });
input.addEventListener('blur', () => { closeSlashMenu(); });
input.addEventListener('keydown', (e) => {
  if (slashMenu && !slashMenu.hidden && slashItems.length && !e.isComposing) {
    if (e.key === 'ArrowDown') { e.preventDefault(); slashActive = (slashActive + 1) % slashItems.length;
      renderSlashMenu(); return; }
    if (e.key === 'ArrowUp') { e.preventDefault(); slashActive = (slashActive - 1 +
      slashItems.length) % slashItems.length; renderSlashMenu(); return; }
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); slashDismissed = input.value; closeSlashMenu();
      return; }
    if (e.key === 'Tab') { e.preventDefault(); pickSlashCommand(slashItems[slashActive], false); return; }
    if (e.key === 'Enter' && !e.shiftKey) {
      const active = slashItems[slashActive];
      const exact = input.value.toLowerCase() === `/${active.name.toLowerCase()}`;
      if (!exact || (active.args || '').startsWith('<')) { e.preventDefault(); pickSlashCommand(active, true); return; }
      closeSlashMenu();
      e.preventDefault();
      $('composer').requestSubmit();
      return;
    }
  }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && finePointer) { e.preventDefault(); $(
    'composer').requestSubmit(); }
});
stopBtn.addEventListener('click', async () => {
  if (stopping || !S.session.busy) return;
  stopping = true;
  updateComposer();
  stopTimer = setTimeout(() => { if (!stopping) return; clearStopping(); updateComposer(); }, 3000);
  try { await post('api/interrupt', {}); }
  catch {
    if (!stopping) return;
    clearStopping(); updateComposer();
    snack("Couldn't stop right now");
  }
});

// ---------- images ----------
const MAX_SIDE = 1568, attachments = [];
const toBase64 = (blob) => new Promise((resolve, reject) => {
  const r = new FileReader();
  r.onload = () => resolve(String(r.result).split(',')[1]);
  r.onerror = reject;
  r.readAsDataURL(blob);
});
const MAX_MODEL_BYTES = 5 << 20;
function isAnimatedGif(bytes) {
  if (bytes.length < 14 || bytes[0] !== 0x47 || bytes[1] !== 0x49 || bytes[2] !== 0x46 || bytes[3] !== 0x38 || (
    bytes[4] !== 0x37 && bytes[4] !== 0x39) || bytes[5] !== 0x61) return false;
  const packed = bytes[10];
  let i = 13 + ((packed & 0x80) ? 3 * (1 << ((packed & 0x07) + 1)) : 0);
  let frames = 0;
  while (i < bytes.length) {
    const b = bytes[i];
    if (b === 0x3b) return false;
    if (b === 0x00) { i++; continue; }
    if (b === 0x2c) {
      if (++frames > 1) return true;
      if (i + 10 > bytes.length) return false;
      const lp = bytes[i + 9];
      i += 10 + ((lp & 0x80) ? 3 * (1 << ((lp & 0x07) + 1)) : 0);
      if (i >= bytes.length) return false;
      i++;
      while (i < bytes.length) { const len = bytes[i++]; if (len === 0) break; i += len; }
    } else if (b === 0x21) {
      if (i + 2 >= bytes.length) return false;
      i += 2;
      while (i < bytes.length) { const len = bytes[i++]; if (len === 0) break; i += len; }
    } else return false;
  }
  return false;
}
async function prepare(file) {
  const bmp = await createImageBitmap(file);
  const scale = Math.min(1, MAX_SIDE / Math.max(bmp.width, bmp.height));
  let blob = file;
  const lossless = /^image\/(png|gif|webp)$/.test(file.type);
  if (scale < 1 || !lossless || file.size > 3.5e6) {
    const c = document.createElement('canvas');
    c.width = Math.round(bmp.width * scale);
    c.height = Math.round(bmp.height * scale);
    const ctx = c.getContext('2d');
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, c.width, c.height);
    ctx.drawImage(bmp, 0, 0, c.width, c.height);
    blob = await new Promise((resolve) => c.toBlob(resolve, 'image/jpeg', 0.85));
  }
  bmp.close?.();
  return { kind: 'image', data: await toBase64(blob), url: URL.createObjectURL(blob) };
}
const MAX_FILE = 50 << 20, PICTURE = /^image\/(jpeg|png|webp|gif)$/;
const isGifFile = (f) => f.type === 'image/gif' || /\.gif$/i.test(f.name || '');
function uploadFile(f) {
  const isImg = f.type.startsWith('image/') || isGifFile(f);
  const a = { kind: 'file', name: f.name || 'file', size: f.size, id: null, url: isImg ? URL.createObjectURL(f) :
    null };
  a.upload = fetch(`api/upload?name=${encodeURIComponent(a.name)}`, { method: 'POST', headers: { 'Content-Type':
    'application/octet-stream' }, body: f }).then(async (r) => {
    if (r.status === 401) toLogin();
    const body = await r.json().catch(() => null);
    if (!r.ok || !body?.id) throw new Error(body?.error || 'upload failed');
    Object.assign(a, { id: body.id, kind: 'file', fkind: body.kind });
  }).catch((e) => {
    if (a.url) URL.revokeObjectURL(a.url);
    attachments.splice(attachments.indexOf(a) >>> 0, attachments.includes(a) ? 1 : 0);
    main.add({ type: 'system', level: 'error', text: `Couldn't upload ${a.name}: ${e.message}` });
  }).finally(() => { a.upload = null; renderAttachments(); });
  return a;
}
async function addFiles(list) {
  for (const f of list) {
    const pics = attachments.filter((a) => a.kind === 'image').length;
    const files = attachments.length - pics;
    try {
      const gif = isGifFile(f);
      if (gif && isAnimatedGif(new Uint8Array(await f.arrayBuffer()))) {
        if (f.size <= MAX_MODEL_BYTES && pics < 6) attachments.push({ kind: 'image', data: await toBase64(f), url:
          URL.createObjectURL(f) });
        else if (f.size > MAX_FILE) main.add({ type: 'system', level: 'error', text:
          `${f.name} is larger than 50 MB.` });
        else if (files < 10) attachments.push(uploadFile(f));
      } else if ((PICTURE.test(f.type) || gif) && pics < 6) attachments.push(await prepare(f));
      else if (f.size > MAX_FILE) main.add({ type: 'system', level: 'error', text: `${f.name} is larger than 50 MB.` });
      else if (files < 10) attachments.push(uploadFile(f));
    } catch { main.add({ type: 'system', level: 'error', text: `Couldn't read ${f.name || 'that file'}` }); }
  }
  renderAttachments();
}
window.addEventListener('seimei:voice-note', (e) => { if (e.detail) addFiles([e.detail]); });
function renderAttachments() {
  const box = $('attachments');
  box.replaceChildren();
  attachments.forEach((a, i) => {
    const hasImg = !!a.url;
    const item = h('div', { class: `att${hasImg ? '' : ' file'}${a.upload ? ' busy' : ''}` });
    if (hasImg) item.append(h('img', { src: a.url, alt: a.name || '' }));
    else item.append(svg(fileIcon(a.fkind), 20), h('span', { class: 'fname' }, a.name));
    const x = h('button', { class: 'remove sl', type: 'button', 'aria-label': 'Remove' }, svg(ICON.close, 14));
    x.addEventListener('click', () => { if (a.url) URL.revokeObjectURL(a.url); attachments.splice(i, 1);
      renderAttachments(); });
    item.append(x);
    box.append(item);
  });
  box.hidden = attachments.length === 0;
  updateComposer();
  if (pinned) log.scrollTop = log.scrollHeight;
  if (!jump.hidden) positionJump();
}
$('attach').addEventListener('click', () => $('file').click());
$('file').addEventListener('change', (e) => { addFiles([...e.target.files]); e.target.value = ''; });
input.addEventListener('paste', (e) => {
  const imgs = [...(e.clipboardData?.files || [])].filter((f) => f.type.startsWith('image/') || isGifFile(f));
  if (imgs.length) { e.preventDefault(); addFiles(imgs); }
});
$('composer').addEventListener('dragover', (e) => e.preventDefault());
$('composer').addEventListener('drop', (e) => { e.preventDefault(); addFiles([...(e.dataTransfer?.files || [])]); });

function onTap(e) {
  if (press?.fired) return;
  const goto = e.target.closest('[data-goto]');
  if (goto) return showLane(goto.dataset.lane, +goto.dataset.goto);
  const reply = e.target.closest('.reply-btn, .rbtn');
  if (reply) return replyIn(+reply.dataset.reply);
  const side = e.target.closest('[data-thread]');
  if (side) return openThread(side.dataset.thread);
  const offer = e.target.closest('[data-ask]');
  if (offer) return askOnSide(+offer.dataset.ask);
  if (e.target.matches('img.local-pic')) return;
  if (e.target.matches('img.pic')) {
    const n = e.target.dataset.name;
    return view(e.target.src, n ? { full: `api/files/${n}`, save: `api/files/${n}?download=1` } : {});
  }
  const settleBtn = e.target.closest('[data-settle]');
  if (settleBtn) {
    settleBtn.disabled = true;
    return postJSON(`api/workers/${encodeURIComponent(settleBtn.dataset.settle)}/settle`, {}).then((r) => { if (
      !r.ok) settleBtn.disabled = false; }, () => { settleBtn.disabled = false; });
  }
  const card = e.target.closest('.wcard, .report, .evline, .run-agent');
  if (card?.dataset.worker && !e.target.closest('a, .more') && !getSelection().toString()) {
    const go = openWorker(card.dataset.worker);
    if (e.target.closest('[data-answer]')) go.then(() => $('spage').querySelector('textarea')?.focus());
    return go;
  }
  const msg = e.target.closest('.msg');
  if (!msg || e.target.closest('a') || getSelection().toString()) return;
  const t = msg.querySelector(':scope > .time');
  if (t) t.remove();
  else if (msg.dataset.t) msg.append(h('span', { class: 'time' }, clock(+msg.dataset.t)));
}
thread.addEventListener('click', onTap);
traj.addEventListener('click', onTap);

function askOnSide(id) {
  const text = said.get(id) || quotable.get(id)?.text || '';
  openDraft({ id, text });
}
const COPY = ICON.copy;
function msgMenu(id) {
  const q = quotable.get(id) || { text: said.get(id) || '' };
  const flat = q.text.replace(/\s+/g, ' ').trim();
  const items = [{ icon: REPLY, label: 'Reply', run: () => replyIn(id) }];
  if (q.type === 'assistant') items.push({ icon: THR, label: 'Ask on the side', run: () => askOnSide(id) });
  items.push({ icon: COPY, label: 'Copy', run: () => navigator.clipboard?.writeText(q.text).then(() => snack('Copied'),
    () => null) });
  sheetMenu(mdInline(flat.length > 90 ? `${flat.slice(0, 90)}…` : flat), items, { html: true });
}
const PRESS = 450;
let press = null;
function pressStart(e) {
  const node = e.target.closest('.replyable');
  if (e.pointerType !== 'touch' || !node || e.target.closest('a, button, input, textarea, pre')) return;
  const p = { x: e.clientX, y: e.clientY, fired: false };
  p.timer = setTimeout(() => { p.fired = true; navigator.vibrate?.(12); msgMenu(+node.dataset.rid); }, PRESS);
  press = p;
}
function pressMove(e) { if (press && !press.fired && Math.hypot(e.clientX - press.x,
  e.clientY - press.y) > 10) pressEnd(); }
function pressEnd() {
  if (!press) return;
  clearTimeout(press.timer);
  if (press.fired) setTimeout(() => { press = null; }, 400); else press = null;
}
for (const box of [thread, traj]) {
  box.addEventListener('pointerdown', pressStart);
  box.addEventListener('pointermove', pressMove);
  box.addEventListener('pointerup', pressEnd);
  box.addEventListener('pointercancel', pressEnd);
  box.addEventListener('contextmenu', (e) => {
    if (press?.fired) return e.preventDefault();
    const node = e.target.closest('.replyable');
    if (!node || e.target.closest('a, pre') || getSelection().toString()) return;
    e.preventDefault();
    msgMenu(+node.dataset.rid);
  });
}
