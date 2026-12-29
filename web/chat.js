// The conversation with seimei: rendering events, live text, approval cards, and the composer.
import { md, mdBlocks, mdInline } from './md.js';
import { $, S, hooks, brand, whoName, el, svg, clock, dayKey, dayLabel, fmtPct, home, humanEffort, humanModel, plural, post, view, snack, finePointer, toLogin, ICON, wearShape, say, reduced, flash, autosizeField } from './util.js';
import { openWorker, openThread, openDraft } from './agents.js';
import { THR } from './threads.js';
import { sheet, showSheet, closeSheet } from './sheet.js';
import { artifactCard } from './artifact.js';
import { sentDictated } from './mic.js';

const log = $('log');
const trajLog = $('trajectory');
const thread = $('thread');
const traj = $('traj');
const older = $('older'), olderT = $('older-t'), working = $('working');
const input = $('input'), sendBtn = $('send'), stopBtn = $('stop');

let live = null;
let liveText = '';
let liveFrozenNodes = 0;
let liveRe = null;

const activeLog = () => (S.lane === 't' ? trajLog : log);
export const nearBottom = (sc = activeLog()) => sc.scrollHeight - sc.scrollTop - sc.clientHeight < 120;
// Whether the reader sits at the bottom; content that grows later (pictures loading) keeps them there.
let pinned = true;
let pinnedT = true;
export const toBottom = () => {
  if (S.lane === 'k') return;
  const sc = activeLog();
  sc.scrollTop = sc.scrollHeight;
  if (S.lane === 't') pinnedT = true;
  else pinned = true;
  jumpState();
};
export const following = () => (S.lane === 't' ? pinnedT : S.lane === 'c' && pinned);
// Only a move up lets go: a scroll event can come late (a background tab fires it on return), after the thread grew below.
let lastTop = 0;
let lastTopT = 0;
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

// Jump to latest: while the reader is scrolled up, a button above the composer counts the rows that came in below.
// It goes to the newest unanswered card above the view, else to the end.
let missed = 0;
const jump = el('button', 'jump sl');
jump.type = 'button';
jump.hidden = true;
jump.append(svg('M12 5v14M6 13l6 6 6-6', 20), el('span', null, 'Latest'), el('b'));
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
  if (sh === undefined) {
    sh = sc.scrollHeight;
    st = sc.scrollTop;
    ch = sc.clientHeight;
  }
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
  const open = [...(S.lane === 't' ? traj : thread).querySelectorAll('.wcard.approval:not(.settled), .wcard.asking')].pop();
  if (open && open.getBoundingClientRect().bottom < viewRect.top) {
    open.scrollIntoView({ block: 'center', behavior });
    return;
  }
  sc.scrollTo({ top: sc.scrollHeight, behavior });
});
addEventListener('resize', () => {
  jumpState();
  if (!jump.hidden) positionJump();
});
// Pictures loading, fonts swapping in and card buttons all grow the thread after it is drawn.
new ResizeObserver(() => { if (pinned && S.tab === 'chat') log.scrollTop = log.scrollHeight; }).observe(thread);
new ResizeObserver(() => { if (pinnedT && S.tab === 'trajectory') trajLog.scrollTop = trajLog.scrollHeight; }).observe(traj);

// ---------- tool activity ----------

const ICONS = {
  Bash: 'M4 17l5-5-5-5M11 19h9',
  Read: 'M6 3h9l4 4v14H6zM14 3v5h5',
  Edit: 'M4 20h4L19 9l-4-4L4 16zM13 7l4 4',
  Search: 'M11 18a7 7 0 1 1 0-14 7 7 0 0 1 0 14zM16 16l4 4',
  Web: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM3 12h18M12 3c3 3.5 3 14.5 0 18M12 3c-3 3.5-3 14.5 0 18',
  Tool: 'M14.7 6.3a4 4 0 0 0-5.4 5.4L3 18l3 3 6.3-6.3a4 4 0 0 0 5.4-5.4l-2.6 2.6-2.4-2.4z',
  Think: 'M9 18h6M10 21h4M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2.1h5c0-.9.4-1.6 1-2.1A6 6 0 0 0 12 3z',
  Peer: 'M5 12h14M13 6l6 6-6 6',
  Channel: 'M4 9h16M4 15h16M10 3 8 21M16 3l-2 18',
};

// Map built-in plugin tool prefixes onto mcp__seimei__ for shared phrasing.
const ours = name => name.replace(/^mcp__(desktop|browser|music|queue|watch)__/, 'mcp__seimei__');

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
  if (name === 'AskUserQuestion' || name === 'mcp__seimei__ask') return n === 1 ? 'asked you a question' : `asked you ${n} questions`;
  if (name === 'mcp__seimei__workers') return 'checked the shikigami';
  if (name === 'mcp__seimei__peek') return n === 1 ? 'checked a shikigami' : `checked shikigami ${n} times`;
  if (name === 'mcp__seimei__session_peek') return n === 1 ? 'checked a session' : `checked sessions ${n} times`;
  if (name === 'mcp__seimei__screenshot') return n === 1 ? 'took a screenshot' : `took ${n} screenshots`;
  if (name === 'mcp__seimei__message') return n === 1 ? 'messaged a shikigami' : `sent ${n} shikigami messages`;
  if (name === 'mcp__shikigami__message_peer') return n === 1 ? 'messaged a peer' : `sent ${n} peer messages`;
  if (name === 'mcp__shikigami__broadcast_channel') return n === 1 ? 'broadcast to a channel' : `sent ${n} channel broadcasts`;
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

// What a call that is still running does, for the live pill and the Agents list.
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

// How long something has run: 42s, 4m 12s, 1h 5m.
export function elapsed(since) {
  const s = Math.max(0, Math.floor(Date.now() / 1000 - since));
  return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor(s % 3600 / 60)}m`;
}

function iconFor(name) {
  if (name === 'Bash') return ICONS.Bash;
  if (name === 'Read') return ICONS.Read;
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return ICONS.Edit;
  if (/^(Grep|Glob)$/.test(name)) return ICONS.Search;
  if (/^Web/.test(name)) return ICONS.Web;
  return ICONS.Tool;
}

class Activity {
  constructor() {
    this.node = el('div', 'activity');
    this.chip = el('button', 'chip sl');
    this.chip.type = 'button';
    this.lead = null;
    this.leadKey = null;
    this.lbl = el('span');
    this.clockEl = el('span', 'clock');
    this.clockEl.hidden = true;
    this.chev = svg(ICON.down);
    this.chev.classList.add('chev');
    this.chip.append(this.lbl, this.clockEl, this.chev);
    this.calls = el('div', 'calls');
    this.calls.hidden = true;
    this.node.append(this.chip, this.calls);
    this.counts = new Map();
    this.rows = new Map();
    this.running = 0;
    this.failed = 0;
    this.first = null;
    this.thoughts = 0;
    this.chip.addEventListener('click', () => {
      this.calls.hidden = !this.calls.hidden;
      this.node.classList.toggle('open', !this.calls.hidden);
    });
  }

  add(ev) {
    this.first ??= ev.name;
    this.counts.set(ev.name, (this.counts.get(ev.name) || 0) + 1);
    const row = el('button', 'call sl run');
    row.type = 'button';
    row.append(el('b', null, ev.name.startsWith('mcp__') ? ev.name.split('__').pop() : ev.name), el('span', null, ev.summary));
    const detail = el('div', 'call-detail');
    detail.hidden = true;
    let cmd = null;
    if (ev.command) {
      cmd = el('pre', 'cmd-full', `$ ${ev.command}`);
      detail.append(cmd);
    }
    const out = el('pre', 'out');
    out.hidden = true;
    detail.append(out);
    row.addEventListener('click', () => {
      if (cmd || !out.hidden) {
        detail.hidden = !detail.hidden;
        row.classList.toggle('open', !detail.hidden);
      }
    });
    this.calls.append(row, detail);
    this.rows.set(ev.tool_id, { row, detail, cmd, out, name: ev.name });
    this.running++;
    this.label();
  }

  addThought(text) {
    this.thoughts++;
    const row = el('button', 'thought-row sl');
    row.type = 'button';
    const span = el('span', null, text);
    row.append(svg(ICONS.Think, 16), span);
    row.addEventListener('click', () => row.classList.toggle('open'));
    this.calls.append(row);
    this.label();
    return span;
  }

  // The call still running, under the chip: its command and its last output lines, and how long it has run.
  live(id, info) {
    const r = this.rows.get(id);
    if (!r || !r.row.classList.contains('run')) return false;
    if (!this.box) {
      this.box = el('div', 'livebox');
      this.cmd = el('code', 'cmd');
      this.tail = el('pre', 'tail');
      this.box.append(this.cmd, this.tail);
      this.chip.after(this.box);
    }
    const changed = this.live_ !== id;
    this.live_ = id;
    this.liveName = info.tool;
    this.since = info.since;
    this.cmd.textContent = info.what || '';
    this.tail.textContent = (info.output || []).join('\n');
    this.tail.hidden = !info.output?.length;
    this.node.classList.add('running');
    if (changed) this.label();
    this.tick();
    return true;
  }

  tick() {
    if (this.clock && this.since) this.clock.textContent = elapsed(this.since);
  }

  unlive() {
    this.box?.remove();
    this.box = null;
    this.live_ = null;
    this.node.classList.remove('running');
    this.label();
  }

  finish() {
    if (this.live_) this.unlive();
    if (!this.running) return;
    for (const r of this.rows.values()) r.row.classList.remove('run');
    this.running = 0;
    this.label();
  }

  result(ev) {
    const r = this.rows.get(ev.tool_id);
    if (ev.tool_id === this.live_) this.unlive();
    if (!r || !r.row.classList.contains('run')) return;
    r.row.classList.remove('run');
    r.row.classList.toggle('err', ev.error);
    const text = ev.text || '';
    if (text || !r.cmd) {
      r.out.textContent = text || 'No output';
      r.out.hidden = false;
    }
    this.running--;
    if (ev.error) this.failed++;
    this.label();
  }

  label() {
    const thoughtOnly = this.counts.size === 0;
    this.node.classList.toggle('thought-only', thoughtOnly);
    let text;
    if (thoughtOnly) {
      text = 'Thought';
    } else {
      // The call under way reads in the present, live box or not yet
      const now = this.live_ ? this.liveName : [...this.rows.values()].reverse().find((r) => r.row.classList.contains('run'))?.name;
      const counts = new Map(this.counts);
      if (now) counts.set(now, counts.get(now) - 1);
      const parts = [...counts].filter(([, n]) => n > 0).map(([name, n]) => phrase(name, n));
      if (now) parts.push(`${doing(now)}…`);
      text = parts.join(', ') + (this.failed ? `, ${this.failed} failed` : '');
    }
    // A failure shows on the collapsed chip too, not only in its row.
    this.chip.classList.toggle('err', this.failed > 0);
    const nextKey = this.running ? 'run' : (thoughtOnly ? 'think' : iconFor(this.first));
    if (nextKey !== this.leadKey) {
      const nextLead = this.running ? loader('bare small') : svg(thoughtOnly ? ICONS.Think : iconFor(this.first));
      if (this.lead) this.lead.replaceWith(nextLead);
      else this.chip.prepend(nextLead);
      this.lead = nextLead;
      this.leadKey = nextKey;
    }
    this.lbl.textContent = text.charAt(0).toUpperCase() + text.slice(1);
    this.clock = this.live_ ? this.clockEl : null;
    this.clockEl.hidden = !this.live_;
    this.tick();
  }
}

// ---------- cards ----------

const loader = (cls = '') => {
  const l = el('span', `loader ${cls}`.trim());
  l.append(el('i'));
  return l;
};

// One quiet expandable pill in default Chat for any contiguous run of non-conversational tools, thoughts, and agent status updates.
class RunPill {
  constructor() {
    this.node = el('div', 'run-pill');
    this.btn = el('button', 'run-btn sl');
    this.btn.type = 'button';
    this.btn.setAttribute('aria-expanded', 'false');
    this.lead = null;
    this.leadKey = null;
    this.lbl = el('span', 'run-lbl');
    this.chev = svg(ICON.chev, 16);
    this.chev.classList.add('chev');
    this.btn.append(this.lbl, this.chev);
    this.drawer = el('div', 'run-drawer');
    this.drawer.hidden = true;
    this.list = el('div', 'run-list');
    this.trajBtn = el('button', 'run-traj sl');
    this.trajBtn.type = 'button';
    this.trajBtn.hidden = true;
    this.trajBtn.dataset.lane = 't';
    this.trajBtn.append(el('span', null, 'Open in Trajectory'), svg(ICON.chev, 16));
    this.drawer.append(this.list, this.trajBtn);
    this.node.append(this.btn, this.drawer);

    this.doneAgents = new Set();
    this.failedAgents = new Set();
    this.startedAgents = new Set();
    this.otherAgents = new Set();
    this.toolRows = new Map();
    this.toolsTotal = 0;
    this.toolsRunning = 0;
    this.toolsFailed = 0;
    this.thoughts = 0;
    this.hops = 0;
    this.notes = [];
    this.trajReplies = 0;
    this.firstTrajId = null;

    this.btn.addEventListener('click', () => {
      const open = this.drawer.hidden;
      this.drawer.hidden = !open;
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
    this.toolsTotal++;
    this.toolsRunning++;
    const row = el('div', 'run-row run-tool');
    const name = ev.name.startsWith('mcp__') ? ev.name.split('__').pop().replace(/_/g, ' ') : ev.name;
    row.append(svg(iconFor(ev.name), 15), el('b', null, name), el('span', null, ev.summary || ''));
    this.list.append(row);
    if (ev.tool_id) this.toolRows.set(ev.tool_id, { row, running: true });
    this.update();
  }

  toolResult(ev) {
    const rec = ev.tool_id && this.toolRows.get(ev.tool_id);
    if (!rec || !rec.running) return;
    rec.running = false;
    this.toolsRunning = Math.max(0, this.toolsRunning - 1);
    if (ev.error) {
      this.toolsFailed++;
      rec.row.classList.add('err');
    }
    this.update();
  }

  addThought(text) {
    this.thoughts++;
    const row = el('div', 'run-row run-thought');
    const span = el('span', null, text);
    row.append(svg(ICONS.Think, 15), span);
    this.list.append(row);
    this.update();
    return span;
  }

  addWorker(ev) {
    const key = ev.worker || ev.name || String(ev.id || Math.random());
    if (ev.event === 'done') this.doneAgents.add(key);
    else if (ev.event === 'failed') this.failedAgents.add(key);
    else if (ev.event === 'summoned') this.startedAgents.add(key);
    else this.otherAgents.add(key);
    const row = el('button', `run-row run-agent sl${ev.event === 'failed' ? ' err' : ''}`);
    row.type = 'button';
    if (ev.worker) row.dataset.worker = ev.worker;
    const status = ev.event === 'done' ? 'finished' : ev.event === 'failed' ? 'failed' : ev.event === 'summoned' ? 'started' : (ENDED[ev.event] || ev.event);
    const detail = ev.event === 'summoned' ? model(ev) : oneSentence(firstLine(ev.text || ''));
    row.append(el('b', null, ev.name || 'Agent'), el('span', null, detail ? `${status}: ${detail}` : status), svg(ICON.chev, 15));
    this.list.append(row);
    this.update();
  }

  addHop(ev) {
    this.hops++;
    const isChan = ev.type === 'channel_message' || !!ev.channel;
    const from = ev.from_name || ev.from_worker || 'agent';
    const to = isChan ? `#${ev.channel}` : (ev.to_name || ev.to_worker || 'agent');
    const row = el('div', 'run-row');
    row.append(svg(isChan ? ICONS.Channel : ICONS.Peer, 15), el('b', null, `${from} -> ${to}`), el('span', null, firstLine(ev.text || '')));
    this.list.append(row);
    this.update();
  }

  addNote(text, err = false) {
    if (!text) return;
    if (!this.notes.includes(text)) this.notes.push(text);
    const row = el('div', `run-row${err ? ' err' : ''}`);
    row.append(el('span', null, text));
    this.list.append(row);
    this.update();
  }

  addTrajReply(ev) {
    this.trajReplies++;
    const line = firstLine(ev.text || '');
    if (line) {
      const row = el('div', 'run-row');
      row.append(el('span', null, line));
      this.list.append(row);
    }
    this.update();
  }

  update() {
    const parts = [];
    if (this.doneAgents.size) parts.push(`${plural(this.doneAgents.size, '1 agent', 'agents')} finished`);
    if (this.failedAgents.size) parts.push(`${plural(this.failedAgents.size, '1 agent', 'agents')} failed`);
    if (this.startedAgents.size) parts.push(`${plural(this.startedAgents.size, '1 agent', 'agents')} started`);
    if (this.otherAgents.size && !this.doneAgents.size && !this.failedAgents.size) parts.push(`${plural(this.otherAgents.size, '1 agent', 'agents')} updated`);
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
      if (this.lead) this.lead.replaceWith(ico);
      else this.btn.prepend(ico);
      this.lead = ico;
      this.leadKey = nextKey;
    }
    const text = parts.join(', ') || 'Activity';
    this.lbl.textContent = this.toolsRunning ? `Working, ${text}` : text;
  }
}

// The question glyph of the Agents and Tasks ask tiles
const ASK = 'M4 5h16v11H9l-5 4zM10 9.2a2 2 0 1 1 2.6 1.9c-.4.2-.6.5-.6.9M12 13.6v.1';
const CHEV = 'M9.5 6l6 6-6 6';
// The model as its product name ("opus" as "Opus"), then the effort
const model = (ev) => [ev.model && humanModel(ev.model), ev.effort && humanEffort(ev.effort)].filter(Boolean).join(', ');
const oneSentence = (t) => (t || '').trim().split(/(?<=[.!?])\s/)[0].replace(/\.$/, '');

// Incremental markdown update for a streaming bubble: completed top-level blocks are appended once and left untouched.
function richLive() {
  if (!live) return;
  const { norm, blocks } = mdBlocks(liveText);
  // Keep the last block (and an immediately preceding list that a next token could continue) mutable.
  let freezeCount = Math.max(0, blocks.length - 1);
  if (freezeCount > 0 && blocks[freezeCount - 1].isList) freezeCount--;

  const tpl = document.createElement('template');
  // Drop old mutable tail nodes; frozen nodes stay untouched in the DOM.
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
  if (liveHtml) {
    tpl.innerHTML = liveHtml;
    live.append(tpl.content);
  }
}
// A quiet line naming a shikigami, one tap from its page: what seimei's own sentence above didn't say.
function evline(ev, cls, ...parts) {
  const b = el('button', `evline ${cls}sl`);
  b.type = 'button';
  b.dataset.worker = ev.worker;
  const text = el('span');
  text.append(...parts);
  b.append(text, svg(CHEV, 20));
  return b;
}

// The side thread a message of the user's came from.
function threadLine(ev) {
  const b = el('button', 'evline sl');
  b.type = 'button';
  b.dataset.thread = ev.thread;
  const text = el('span');
  text.append(el('b', null, ev.thread_name || 'Side thread'), el('small', null, 'Side thread'));
  b.append(text, svg(CHEV, 20));
  return b;
}

// What a shikigami event shows in chat, or nothing: the user wrote their own reply on its page.
function workerCard(ev) {
  const name = el('b', null, ev.name);
  if (ev.event === 'replied' || ev.event === 'settled') return null;
  if (ev.event === 'summoned') return evline(ev, '', name, el('small', null, model(ev)));
  if (ev.event === 'failed') return evline(ev, 'failed ', name, ' failed', el('small', null, oneSentence(firstLine(ev.text))));
  if (ev.event === 'done') {
    const report = el('div', 'report');
    report.dataset.worker = ev.worker;
    report.append(evline(ev, '', name, ' finished'));
    if (ev.text) {
      const body = el('div', 'rbody');
      body.innerHTML = md(ev.text);
      report.append(body);
      clipWatch.observe(body);
    }
    return report;
  }
  if (ev.event !== 'asking') return el('div', 'note', `${ev.name} ${ev.event === 'stopped' ? 'was stopped' : 'was interrupted by a restart'}`);
  // A decision: the warm card, the asker's name as its title, the question its body, the answer one tap away
  const card = el('div', 'wcard asking');
  card.dataset.worker = ev.worker;
  const badge = el('span', 'badge');
  wearShape(badge, ev.name);
  badge.append(svg(ASK, 22));
  const head = el('div', 'head');
  const title = el('div', 'title');
  title.append(name);
  // A question that went stale is marked done here, with nothing sent.
  const done = el('button', 'btn icon settle');
  done.type = 'button';
  done.title = 'Mark done';
  done.setAttribute('aria-label', done.title);
  done.dataset.settle = ev.worker;
  done.append(svg(ICON.check, 18));
  head.append(badge, title, done);
  card.append(head);
  if (ev.text) {
    const body = el('div', 'body');
    body.innerHTML = md(ev.text);
    card.append(body);
    clipWatch.observe(body);
  }
  const foot = el('div', 'foot');
  const open = el('button', 'btn tonal sl morph', 'Open');
  open.setAttribute('aria-label', `Open ${ev.name}`);
  const answer = el('button', 'btn filled sl morph', 'Answer');
  open.type = answer.type = 'button';
  answer.dataset.answer = '1';
  foot.append(open, answer);
  card.append(foot);
  return card;
}

// Long card bodies get "Show more", right under the text (above a question's buttons).
// Watched while the card lives: a card drawn on a hidden tab has no size yet, and a new text size can clip a body or free it.
export function unobserveClips(root) {
  if (!root) return;
  if (root.matches?.('.rbody, .body')) clipWatch.unobserve(root);
  for (const b of root.querySelectorAll('.rbody, .body')) clipWatch.unobserve(b);
}

const clipWatch = new ResizeObserver((entries) => {
  // Batch layout reads before DOM writes so a burst of cards does not thrash layout.
  const updates = [];
  for (const { target: body } of entries) {
    if (!body.isConnected) {
      clipWatch.unobserve(body);
      continue;
    }
    const card = body.parentElement;
    if (!card || !body.clientHeight || card.classList.contains('open')) continue;
    updates.push([card, body, body.scrollHeight > body.clientHeight + 4]);
  }
  for (const [card, body, clipped] of updates) {
    card.classList.toggle('clipped', clipped);
    let more = card.querySelector(':scope > .more');
    if (clipped && !more) {
      more = el('button', 'more sl', 'Show more');
      more.type = 'button';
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

function capSet(set, limit) {
  while (set.size > limit) set.delete(set.values().next().value);
}

// Cards by approval id, and outcomes seen so far (an older page can load a card after its outcome).
const approvals = new Map();
const outcomes = new Map();
const LOCK = 'M7 11V8a5 5 0 0 1 10 0v3M6 11h12a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-8a1 1 0 0 1 1-1z';
const PLAN = 'M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01';
const PEN = 'M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4';
const OUTCOME = { approved: 'Allowed', denied: 'Denied', restart: 'Canceled (server restarted)', cancelled: 'Canceled' };
const KEY = 'M14.5 3.5a6 6 0 1 1-5.6 8.1L3 17.5V21h3.5v-2h2v-2h2l1.9-1.9A6 6 0 0 1 14.5 3.5zM16.5 7.5h.01';

const SUB = { desktop: 'Desktop action', browser: 'Browser action' };

function approvalSub(ev) {
  if (ev.options) return ev.sub || (ev.action === 'edit' ? home((ev.detail || '').split('\n')[0]).split('/').pop() : '');
  if (ev.action === 'edit') return home((ev.detail || '').split('\n')[0]);
  if (ev.action !== 'command') return SUB[ev.action] || '';
  const words = new Set((ev.detail || '').split(/[\s'"=]+/));
  const s = (S.sessions || []).find((x) => x.name && words.has(x.name));
  return s ? `session ${s.name}${s.project ? ` (${s.project})` : ''}` : '';
}

// An edit's detail: the path, a blank line, then a diff (- and + lines) or the new file.
function diffBody(detail) {
  const body = el('div', 'body cmd');
  const [path, ...rest] = (detail || '').split('\n');
  body.append(el('span', 'path', home(path)), '\n');
  for (const line of rest.slice(rest[0] === '' ? 1 : 0)) {
    const cls = line.startsWith('-') ? 'del' : line.startsWith('+') ? 'add' : null;
    body.append(cls ? el('span', cls, line) : line, '\n');
  }
  return body;
}

// A rule option: "Always allow <code>rule</code> in this project", marked when the rule lets it run anything.
function choice(o) {
  const b = el('button', 'choice sl');
  b.type = 'button';
  if (o.kind === 'rule' && o.rule) {
    b.append(o.label.startsWith('Always') ? 'Always allow ' : 'Allow ', el('code', null, o.rule), ' ', el('small', null, o.where || ''));
    if (o.broad) b.append(' ', el('small', 'warn', 'Allows arbitrary commands'));
  } else if (o.kind === 'choice') {
    b.append(el('b', null, o.label));
    if (o.sub) b.append(el('small', null, o.sub));
  } else if (o.where && o.label.endsWith(o.where)) {
    b.append(o.label.slice(0, -o.where.length).trim(), ' ', el('small', null, o.where));
  } else b.textContent = o.label;
  return b;
}

// A secret card: the value goes in its own POST, never in the chat; Refuse denies the card.
function secretCard(ev) {
  const s = ev.secret || {};
  const card = el('div', 'wcard approval secret');
  card.dataset.name = s.name || '';
  const badge = el('span', 'badge');
  badge.append(svg(KEY, 18));
  const title = el('div', 'title');
  title.append(el('b', null, `${whoName(ev.who)} requested a secret`), el('span', 'sub', s.name ? `saved as ${s.name}` : ''));
  const head = el('div', 'head');
  head.append(badge, title);
  const body = el('div', 'body task');
  if (s.label) body.append(el('b', null, s.label));
  if (s.reason) {
    const r = el('div', 'md-body');
    r.innerHTML = md(s.reason);
    body.append(r);
  }
  // Typed here, the value is not spoken. A new password to the browser, and the password managers' own opt-outs:
  // none fills the seimei login into it, and none offers to save it.
  const field = el(s.multiline ? 'textarea' : 'input', 'secret-value');
  if (s.multiline) field.rows = 4;
  else field.type = 'password';
  field.autocomplete = 'new-password';
  for (const [k, v] of [['data-1p-ignore', ''], ['data-lpignore', 'true'], ['data-bwignore', ''], ['data-form-type', 'other']]) field.setAttribute(k, v);
  field.spellcheck = false;
  field.setAttribute('autocapitalize', 'off');
  field.setAttribute('aria-label', s.label || 'Secret');
  field.placeholder = s.multiline ? 'Paste secret' : 'Enter or paste secret';
  const err = el('p', 'err');
  err.hidden = true;
  const box = el('div', 'secret-box');
  // The warning sits by the field, never below a long reason's scroll.
  if (s.replaces) box.append(el('p', 'warn', `Replaces existing secret ${s.name}.`));
  box.append(field, el('small', null, 'Stored in a private file on the server and never posted to chat.'), err);
  const foot = el('div', 'foot');
  const refuse = el('button', 'btn tonal sl morph', 'Refuse');
  const give = el('button', 'btn filled sl morph');
  give.append(svg(ICON.check, 20), 'Give');
  refuse.type = give.type = 'button';
  give.disabled = true;
  foot.append(el('span', 'left'), refuse, give);
  card.append(head, body, box, foot);
  const buttons = [refuse, give];
  let inFlight = false;
  const busy = (on) => {
    inFlight = on;
    field.disabled = on;
    buttons.forEach((b) => { b.disabled = on || (b === give && !field.value.trim()); });
  };
  field.addEventListener('input', () => { err.hidden = true; if (!inFlight) busy(false); });
  const send = async (url, body, what) => {
    if (inFlight) return;
    busy(true);
    try {
      const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
      if (r.status === 401) return toLogin();
      // Saved or already settled: the page lets go of it at once, so nothing is left to save when the field goes.
      if (r.ok || r.status === 409) {
        field.value = '';
        return;
      }
      const said = await r.json().catch(() => ({}));
      if (said.error) {
        err.textContent = said.error;
        err.hidden = false;
      } else snack(`Couldn't ${what}`);
    } catch {
      snack(`Couldn't ${what}`);
    }
    busy(false);
  };
  give.addEventListener('click', () => field.value.trim() && send(`api/approvals/${ev.aid}/secret`, { value: field.value }, 'send it'));
  refuse.addEventListener('click', () => send(`api/approvals/${ev.aid}`, { decision: 'deny' }, 'send your answer'));
  // Enter gives a one-line value; a key of many lines takes its line breaks.
  field.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !s.multiline && !e.isComposing) {
      e.preventDefault();
      give.click();
    }
  });
  card.expires = ev.expires || 0;
  approvals.set(ev.aid, card);
  capMap(approvals, 256, (k) => openApprovals.has(k));
  if (outcomes.has(ev.aid)) settle(outcomes.get(ev.aid));
  else openApprovals.add(ev.aid);
  return card;
}

function approvalCard(ev) {
  if (ev.action === 'secret') return secretCard(ev);
  const perm = Array.isArray(ev.options);
  // seimei's AskUserQuestion: the options are the answers, the note writes one, Skip leaves it
  const question = ev.action === 'question';
  const card = el('div', `wcard approval${perm ? ' perm' : ''}${ev.action === 'plan' ? ' plan' : ''}${question ? ' question' : ''}`);
  const badge = el('span', 'badge');
  badge.append(svg(ev.action === 'plan' ? PLAN : question ? ASK : LOCK, 18));
  const head = el('div', 'head');
  const title = el('div', 'title');
  const actor = whoName(ev.who);
  const who = ev.subagent ? `${actor}'s subagent` : actor;
  title.append(el('b', null, question ? `${who} asked a question` : `${who} wants to ${ev.target}`));
  // The subtitle names what it touches, not the title again: the session a command names, the file an edit writes.
  const sub = approvalSub(ev);
  if (sub) title.append(el('span', 'sub', sub));
  head.append(badge, title);
  let body;
  if (perm && ev.action === 'edit') body = diffBody(ev.detail);
  else if (perm && ev.action === 'plan') {
    body = el('div', 'body plan');
    body.innerHTML = md(ev.detail || '');
  } else if (question) {
    body = el('div', 'body task md-body');
    body.innerHTML = md(ev.detail || '');
  } else body = el('div', 'body cmd', ev.detail);
  card.append(head, body);

  const opts = perm ? ev.options : [{ id: 'deny', label: 'Deny' }, { id: 'once', label: 'Allow' }];
  const once = opts.find((o) => o.id === 'once');
  const denyOpt = opts.find((o) => o.id === 'deny');
  const buttons = [];
  const answer = async (decision, option, note, btn) => {
    // The others step back while the tapped one is on its way
    buttons.forEach((b) => { b.disabled = true; b.classList.toggle('held', b !== btn); });
    // Past 200 ms the tapped button shows the answer is on its way.
    const slow = setTimeout(() => {
      if (!btn) return;
      btn.classList.add('busy');
      btn.append(loader('bare'));
    }, 200);
    try {
      await post(`api/approvals/${ev.aid}`, { decision, ...(perm ? { option } : {}), ...(note ? { note } : {}) });
    } catch (e) {
      // 409: answered elsewhere, the event stream settles the card.
      if (e.message === '409' || outcomes.has(ev.aid)) return;
      buttons.forEach((b) => { b.disabled = false; b.classList.remove('held'); });
      snack("Couldn't send your answer", { label: 'Retry', run: () => answer(decision, option, note, btn) });
    } finally {
      clearTimeout(slow);
      btn?.classList.remove('busy');
      btn?.querySelector('.loader')?.remove();
    }
  };
  const extra = opts.filter((o) => o.id !== 'once' && o.id !== 'deny');
  if (extra.length) {
    const list = el('div', 'choices m3x-seg');
    for (const o of extra) {
      const b = choice(o);
      b.addEventListener('click', () => answer('approve', o.id, '', b));
      buttons.push(b);
      list.append(b);
    }
    card.append(list);
  }
  const foot = el('div', 'foot');
  const left = el('span', 'left');
  const deny = el('button', 'btn tonal sl morph', denyOpt?.label || 'Deny');
  const ok = el('button', 'btn filled sl morph');
  ok.append(svg(ICON.check, 20), once?.label || 'Allow');
  deny.type = ok.type = 'button';
  deny.addEventListener('click', () => answer('deny', 'deny', '', deny));
  ok.addEventListener('click', () => answer('approve', 'once', '', ok));
  buttons.push(deny, ok);
  foot.append(left);
  if (perm) {
    // The note goes to the agent with a deny, like the note the agent's own terminal prompt takes.
    const pen = el('button', 'btn icon sl morph');
    pen.type = 'button';
    pen.title = question ? 'Write an answer' : 'Add a note';
    pen.setAttribute('aria-label', pen.title);
    pen.append(svg(PEN, 18));
    buttons.push(pen);
    pen.addEventListener('click', () => {
      const field = el('textarea', 'note');
      field.rows = 2;
      field.placeholder = question ? `Answer ${actor}` : `Note for ${actor}`;
      const cancel = el('button', 'btn text sl', 'Cancel');
      const send = el('button', 'btn filled sl', question ? 'Answer' : ev.action === 'plan' ? 'Keep planning' : 'Deny with note');
      cancel.type = send.type = 'button';
      const noteFoot = el('div', 'foot');
      noteFoot.append(el('span', 'left'), cancel, send);
      buttons.push(cancel, send);
      cancel.addEventListener('click', () => { field.remove(); noteFoot.remove(); foot.hidden = false; });
      send.addEventListener('click', () => (question ? answer('approve', 'other', field.value.trim(), send)
        : answer('deny', 'deny', field.value.trim(), send)));
      foot.hidden = true;
      card.append(field, noteFoot);
      field.focus();
    });
    foot.append(pen);
  }
  foot.append(deny);
  if (!question) foot.append(ok);
  card.append(foot);
  // 0 for a shikigami's permission card, which waits.
  card.expires = ev.expires || 0;
  approvals.set(ev.aid, card);
  capMap(approvals, 256, (k) => openApprovals.has(k));
  if (outcomes.has(ev.aid)) settle(outcomes.get(ev.aid));
  else openApprovals.add(ev.aid);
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
  // A secret field is emptied before it goes: a password field that leaves with text in it reads as a login to save.
  card.querySelectorAll('.secret-value').forEach((f) => { f.value = ''; });
  card.querySelectorAll('.foot, .choices, textarea.note, .secret-box').forEach((n) => n !== card.querySelector('.foot') && n.remove());
  const foot = card.querySelector('.foot');
  foot.hidden = false;
  const had = card.contains(document.activeElement);
  foot.querySelectorAll('button').forEach((b) => b.remove());
  let text = OUTCOME[outcome] || outcome;
  if (outcome === 'expired') text = card.expires ? 'Timed out (denied)' : 'No answer (denied)';
  if (outcome === 'approved' && card.classList.contains('plan')) text = 'Approved';
  if (outcome === 'approved' && done.chosen === 'Allow') text = 'Allowed once';
  else if (outcome === 'approved' && done.chosen) text = done.chosen.replace(/^Always allow/, 'Always allowed').replace(/^Allow /, 'Allowed ');
  if (outcome === 'denied' && done.by === 'chat') text = 'Denied (replied in chat)';
  else if (outcome === 'denied' && done.note) text = `Denied: “${done.note}”`;
  if (card.classList.contains('question')) {
    text = { approved: `Answered: ${done.chosen || `“${done.note || ''}”`}`, expired: 'Timed out',
      denied: done.by === 'chat' ? 'Answered in chat' : 'Skipped' }[outcome] || text;
    // Answered, it is the question and its answer: no header, no warm card
    card.querySelector('.head')?.remove();
  }
  if (card.classList.contains('secret')) {
    text = { approved: `Saved as ${card.dataset.name}`, denied: 'Refused', expired: 'Timed out (not given)' }[outcome] || text;
  }
  const left = foot.querySelector('.left');
  left.textContent = text;
  left.tabIndex = -1;
  if (had) left.focus();
  if (!batching) render();
}

export const waitingApprovals = () => [...openApprovals].map((aid) => [aid, approvals.get(aid)]);

function pic(name, size) {
  const img = el('img', 'pic');
  // The aspect ratio reserves the picture's space before it loads, so the thread does not jump.
  if (size?.[0] && size?.[1]) img.style.aspectRatio = `${size[0]} / ${size[1]}`;
  img.src = `api/files/${name}?w=thumb`;
  img.dataset.name = name;
  img.loading = 'lazy';
  img.alt = '';
  return img;
}

// ---------- files ----------

const FILE_ICON = {
  archive: 'M4 7.5 12 3.5l8 4v9l-8 4-8-4zM4 7.5l8 4 8-4M12 11.5v9',
  audio: 'M9 18V5.5l10-2v12.5M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0zM19 16a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z',
  video: 'M4 6.5h11v11H4zM15 10.5l5-3v9l-5-3',
  image: 'M6.5 4.5h11a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3h-11a3 3 0 0 1-3-3v-9a3 3 0 0 1 3-3zM20.5 15.5l-4.2-4.2a1.5 1.5 0 0 0-2.1 0L5.5 19.5',
  code: 'M9 8l-4 4 4 4M15 8l4 4-4 4',
  doc: 'M6 3h9l4 4v14H6zM14 3v5h5M9 13h6M9 17h6',
};
const fileIcon = (kind) => FILE_ICON[kind] || FILE_ICON.doc;
const size = (n) => (n >= 1 << 20 ? `${(n / (1 << 20)).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`);
const KIND_LABEL = { pdf: 'PDF', archive: 'Zip', audio: 'Audio', video: 'Video', image: 'Image', code: 'Code', text: 'Text', file: 'File' };

// The server deletes files after 30 days (uploads.rs KEEP_DAYS); older chips show as expired.
const KEEP = 30 * 86400;

// A file as a download chip; the server always serves it as an attachment, never rendered.
export function fileChip(f, t, from = null) {
  const expired = t && Date.now() / 1000 - t > KEEP;
  const a = el(expired ? 'div' : 'a', `fchip${expired ? ' expired' : ' sl'}`);
  if (!expired) {
    a.href = `api/uploads/${f.id}`;
    a.download = f.name;
  }
  const what = from ? `${from}, ${size(f.size)}` : `${size(f.size)} ${KIND_LABEL[f.kind] || 'File'}`;
  chipBody(a, f.kind, f.name, expired ? `${what} (Expired)` : what, !expired);
  return a;
}

function chipBody(a, kind, name, what, arrow) {
  const ic = el('span', 'ic');
  ic.append(svg(fileIcon(kind), 20));
  const txt = el('span', 'txt');
  txt.append(el('b', null, name), el('small', null, what));
  a.append(ic, txt);
  if (arrow) a.append(svg('M12 4v11M7 10.5l5 5 5-5M5 20h14', 18));
}

// A file a session's prompt attached from the host: local.js previews or downloads it, as a file:// link.
function localChip(f) {
  const a = el(f.path ? 'a' : 'div', `fchip${f.path ? ' sl file-link' : ' expired'}`);
  if (f.path) {
    a.href = '#file';
    a.dataset.filePath = f.path;
    a.title = f.path;
  }
  const label = KIND_LABEL[f.kind] || 'File';
  const what = f.denied ? 'Denied path' : f.size != null ? `${size(f.size)} ${label}` : `${label} (Missing)`;
  chipBody(a, f.kind, f.name || 'file', what, !!f.path);
  return a;
}

// A picture a session's prompt attached from the host; a tap opens it in local.js's viewer.
function localPic(f) {
  const img = el('img', 'local-pic');
  img.src = `api/local?raw=1&w=thumb&path=${encodeURIComponent(f.path)}`;
  img.dataset.localPath = f.path;
  img.loading = 'lazy';
  img.alt = f.name || '';
  return img;
}

// Whose picture or file it is when not seimei's: a shikigami's line opens its page, a session's only names it.
function sharer(ev, what) {
  if (!ev.from) return [];
  if (ev.worker) return [evline(ev, '', el('b', null, ev.from), ` ${what}`)];
  return [el('small', 'from', `${ev.from} ${what}`)];
}

function sentFile(ev) {
  const fig = el('figure', 'shown file');
  fig.append(...sharer(ev, 'sent you a file'), fileChip({ ...ev, id: ev.file }, ev.t));
  if (ev.caption) fig.append(el('figcaption', null, ev.caption));
  return fig;
}

function shownArtifact(ev) {
  const fig = el('figure', 'shown artifact');
  fig.append(...sharer(ev, 'showed you an artifact'), artifactCard(ev));
  return fig;
}

const PEER_PREFIX = /^\[from peer [^\]]+\]\s*\n?/;

function message(ev) {
  if (ev.type === 'user' && ev.from_worker) {
    const node = el('div', 'msg peer');
    const head = el('button', 'peer-head sl');
    head.type = 'button';
    head.dataset.worker = ev.from_worker;
    head.append(el('b', null, ev.from_name || ev.from_worker));
    if (ev.peer_cap > 0 && ev.peer_hop > 0) head.append(el('span', 'peer-hop', `Hop ${ev.peer_hop}/${ev.peer_cap}`));
    head.append(svg(ICON.chev, 14));
    const body = el('div', 'peer-body');
    body.innerHTML = md(String(ev.text || '').replace(PEER_PREFIX, ''));
    node.append(head, body);
    node.dataset.t = ev.t;
    return node;
  }
  const node = el('div', `msg ${ev.type}`);
  if (ev.type === 'assistant') node.innerHTML = md(ev.text);
  else {
    if (ev.quote) node.append(anchor(ev.quote, ev.quote_id, ev.quote_lane || 't'));
    const local = ev.attachments || [];
    const shots = local.filter((f) => f.kind === 'image' && f.path);
    const docs = local.filter((f) => !shots.includes(f));
    if (ev.images?.length || shots.length) {
      const n = (ev.images?.length || 0) + shots.length;
      const pics = el('div', `pics n${Math.min(n, 3)}${ev.text ? '' : ' only'}`);
      (ev.images || []).forEach((name, i) => pics.append(pic(name, ev.sizes?.[i])));
      shots.forEach((f) => pics.append(localPic(f)));
      node.append(pics);
    }
    if (ev.files?.length || docs.length) {
      const box = el('div', 'files');
      (ev.files || []).forEach((f) => box.append(fileChip(f, ev.t)));
      docs.forEach((f) => box.append(localChip(f)));
      node.append(box);
    }
    if (ev.text) {
      const body = el('div', 'ubody');
      body.innerHTML = md(ev.text);
      node.append(body);
    }
  }
  node.dataset.t = ev.t;
  return node;
}

function shown(ev) {
  const fig = el('figure', 'shown');
  const img = pic(ev.file, ev.w && [ev.w, ev.h]);
  // As wide as it fits, never upscaled, and no taller than 60vh: the same box the loaded picture gets.
  if (ev.w && ev.h) img.style.width = `min(100%, ${ev.w}px, calc(60vh * ${(ev.w / ev.h).toFixed(4)}))`;
  fig.append(...sharer(ev, 'showed you an image'), img);
  if (ev.caption) fig.append(el('figcaption', null, ev.caption));
  return fig;
}

function limitText(ev) {
  const name = { five_hour: '5-hour', seven_day: 'Weekly' }[ev.window] || ev.window;
  // A warning comes when usage runs ahead of pace for the window, at any level, so it says how much is used.
  const used = typeof ev.utilization === 'number' ? `${fmtPct(ev.utilization)} used, ` : '';
  const what =
    ev.status === 'rejected' ? 'limit reached' : ev.status === 'allowed' ? 'limit cleared' : `${used}ahead of pace`;
  return `${name} ${what}${ev.resets_at && ev.status !== 'allowed' ? `. Resets ${resets(ev.resets_at)}` : ''}`;
}

// "8:32 PM" today, "Tue 8:32 PM" on another day.
function resets(t) {
  const d = new Date(t * 1000);
  if (d.toDateString() === new Date().toDateString()) return clock(t);
  return `${d.toLocaleDateString('en', { weekday: 'short' })} ${clock(t)}`;
}

// A system line repeated within this many seconds counts up on the first one instead of showing again.
const REPEAT = 900;

// Events in lane "t" happened on their own (crates/core/src/events.rs): the trajectory renders them, the chat folds each run into one line.
const inTraj = (ev) => ev.lane === 't';

// Texts of the user's and seimei's messages by event id, for reply anchors and quotes.
const said = new Map();
const REPLY = 'M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11';

const ENDED = { done: 'finished', failed: 'failed', stopped: 'was stopped', interrupted: 'was interrupted' };

// A server note's times in this device's clock: clock pairs each time with its text in the note.
function noteText(ev) {
  let text = ev.text;
  for (const [t, was] of ev.clock || []) text = text.replace(was, clock(t));
  return text;
}

function stripPeerHeader(text) {
  return String(text || '').replace(/^\[from (?:peer|#)[^\]]*\]\n?/, '');
}

// Compact expandable pill for a peer-to-peer or shared-channel message hop.
function hopCard(ev) {
  const isChan = ev.type === 'channel_message' || (ev.type === 'user' && !!ev.channel);
  const from = ev.from_name || ev.from_worker || 'peer';
  const to = isChan ? `#${ev.channel}` : (ev.to_name || ev.to_worker || 'peer');
  const hop = ev.hop ?? ev.peer_hop ?? 0;
  const cap = ev.cap ?? ev.peer_cap ?? 0;
  const rawText = ev.type === 'user' ? stripPeerHeader(ev.text) : (ev.text || '');
  const node = el('div', `hop ${isChan ? 'channel' : 'peer'}`);
  const chip = el('button', 'hop-chip sl');
  chip.type = 'button';
  chip.setAttribute('aria-expanded', 'false');
  const ico = el('span', 'hop-ico');
  ico.append(svg(isChan ? ICONS.Channel : ICONS.Peer, 15));
  const route = el('span', 'hop-route');
  route.append(el('b', null, from), el('span', 'hop-arrow', '→'), el('b', 'hop-dst', to));
  chip.append(ico, route);
  if (ev.rotated) chip.append(el('span', 'hop-tag', 'rotated'));
  if (hop > 0 && cap > 0) chip.append(el('span', 'hop-meta', `${hop}/${cap}`));
  const chev = svg(ICON.down, 16);
  chev.classList.add('chev');
  chip.append(chev);
  node.append(chip);
  const snippet = firstLine(rawText);
  if (snippet) node.append(el('div', 'hop-preview', snippet));
  const body = el('div', 'hop-body');
  body.hidden = true;
  if (isChan && Array.isArray(ev.recipients) && ev.recipients.length) {
    body.append(el('div', 'hop-sub', `To: ${ev.recipients.join(', ')}`));
  } else if (!isChan && ev.channel) {
    body.append(el('div', 'hop-sub', `via #${ev.channel}`));
  }
  const textEl = el('div', 'hop-text');
  textEl.innerHTML = md(rawText);
  body.append(textEl);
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
  // A reply of the user's turn that seimei marked trajectory:.
  if (ev.type === 'assistant' && ev.re) return 'a reply to you';
  return '';
}

// What the user can answer: seimei's messages and the report, question and approval cards.
// Each gets a reply button on hover; a long press opens its menu (Reply, Ask on the side, Copy).
// Event id -> the composer's quote and the lane it shows in.
const quotable = new Map();
const VERB = { done: 'finished' };

function replyable(node, ev, text) {
  quotable.set(ev.id, { text, lane: ev.lane === 't' ? 't' : 'c', type: ev.type });
  capMap(quotable, 600);
  node.classList.add('replyable');
  node.dataset.rid = ev.id;
  const b = el('button', 'rbtn sl');
  b.type = 'button';
  b.title = 'Reply';
  b.setAttribute('aria-label', 'Reply');
  b.dataset.reply = ev.id;
  b.append(svg(REPLY, 16));
  node.append(b);
}

const firstLine = (t) => ((t || '').split('\n').find((x) => x.trim()) || '').replace(/^[#>*\-\s]+/, '').trim();

// A chip quoting the message this one answers; a tap goes to it (lane c: the chat, t: the trajectory).
function anchor(text, id, lane) {
  const b = el('button', 're sl');
  b.type = 'button';
  b.dataset.goto = id;
  b.dataset.lane = lane;
  const flat = text.replace(/\s+/g, ' ').trim();
  b.append(svg(REPLY, 14), el('span', null, flat.length > 60 ? `${flat.slice(0, 60)}…` : flat));
  return b;
}

// One instance appends live; a fresh one renders older pages for prepending.
// The chat and the trajectory share the open question cards (asks), so a report in one settles a card in the other.
// What the trajectory does within this long after a card settles is the card's own doing: its outcome line says it, no fold line.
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
    // Drawn events by id, so streaming reasoning and assistant messages update in place.
    this.byId = new Map();
    // Shikigami whose "asks" card is still open: any later event about them settles it.
    this.asks = asks;
    // Chat: the open activity run pill, the last message of the user's, and whether something sits after it.
    this.runPill = null;
    this.lastUser = null;
    this.between = false;
    // Recent user message anchors so a late reply from an earlier turn renders before the next user message.
    this.users = [];
    this.maxAnsweredRe = 0;
    // Trajectory: the dispatcher turn being drawn.
    this.turn = null;
    this.cur = null;
    // The user's spoken messages in a voice call, by event id: seimei's replies to them carry the voice mark too.
    this.spoken = new Set();
  }

  reset() {
    this.day = null;
    this.activity = null;
    this.liveAct = null;
    this.tools.clear();
    this.notes.clear();
    this.byId.clear();
    this.runPill = null;
    this.lastUser = null;
    this.between = false;
    this.users = [];
    this.maxAnsweredRe = 0;
    this.turn = null;
    this.from = null;
    this.cur = null;
    this.card = null;
    this.said = null;
    this.spoken.clear();
  }

  put(node, before = this.before) {
    // The last thing drawn, when it is an approval card (add sets it after this)
    this.card = null;
    if (this.cur && !node.dataset.id) node.dataset.id = this.cur;
    this.target.insertBefore(node, before);
    // What the last drawn node says happened ("dev finished"): a trigger line naming it right after repeats it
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
    this.put(el('div', 'trig', text));
  }

  daily(ev) {
    if (ev.t && dayKey(ev.t) !== this.day) {
      this.day = dayKey(ev.t);
      this.put(el('div', 'note day', dayLabel(ev.t)));
    }
  }

  ensureRunPill(ev) {
    if (!this.runPill?.node.isConnected) {
      this.cur = ev.id;
      this.daily(ev);
      this.runPill = new RunPill();
      this.put(this.runPill.node);
      this.activity = null;
      this.between = true;
    }
    return this.runPill;
  }

  // Non-conversational trajectory events fold into the same contiguous quiet pill in default Chat.
  fold(ev) {
    if (ev.type === 'approval_done') return;
    if (this.card?.done && (ev.t || 0) - this.card.done <= AFTER_CARD) return;
    if (ev.type === 'tool_result') {
      this.tools.get(ev.tool_id)?.toolResult?.(ev);
      return;
    }
    if (ev.type === 'tool') {
      if (ev.name === 'mcp__seimei__summon' || ev.name === 'AskUserQuestion' || ev.name === 'mcp__seimei__ask') return;
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      p.addTool(ev);
      if (ev.tool_id) {
        this.tools.set(ev.tool_id, p);
        capMap(this.tools, 512);
      }
      return;
    }
    if (ev.type === 'reasoning' || ev.type === 'update') {
      const text = (ev.text || '').trim();
      if (!text) return;
      const p = this.ensureRunPill(ev);
      p.noteTraj(ev.id);
      const span = p.addThought(text);
      if (ev.id != null) {
        this.byId.set(String(ev.id), { type: ev.type, span });
        capMap(this.byId, 512);
      }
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
    const node = this.put(el('div', `note ${ev.level || ''}`, noteText(ev)));
    this.notes.set(ev.text, { node, t: ev.t || 0, n: 1 });
    capMap(this.notes, 256);
  }

  // The call that runs now (a session's open tool call); false when it is not drawn here.
  live(info) {
    const a = info && this.tools.get(info.tool_id);
    if (this.liveAct && this.liveAct !== a) this.liveAct.unlive();
    this.liveAct = a && a.live(info.tool_id, info) ? a : null;
    return !!this.liveAct;
  }

  tick() {
    this.liveAct?.tick();
  }

  // Update a streaming reasoning or assistant event in place when its step grows on a later poll.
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

  // seimei's offer of a side thread: a tonal button under the reply it is about.
  offer(ev) {
    const at = this.target.querySelector(`[data-id="${ev.re}"]`);
    if (!at || at.nextElementSibling?.dataset.ask) return;
    const b = el('button', 'btn tonal sl offerbtn');
    b.type = 'button';
    b.dataset.ask = ev.re;
    b.append(svg(THR, 20), el('span', null, 'Ask on the side'));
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
    // The summoned and question cards already say it.
    if (ev.type === 'tool' && (ev.name === 'mcp__seimei__summon' || ev.name === 'AskUserQuestion' || ev.name === 'mcp__seimei__ask')) return;
    // In default Chat, fold contiguous non-conversational tools, thoughts, hops, and non-asking worker lifecycle items into one quiet pill.
    if (compactChat) {
      if (ev.type === 'tool') {
        const p = this.ensureRunPill(ev);
        p.addTool(ev);
        if (ev.tool_id) {
          this.tools.set(ev.tool_id, p);
          capMap(this.tools, 512);
        }
        return;
      }
      if (ev.type === 'tool_result') {
        const t = this.tools.get(ev.tool_id);
        if (t?.toolResult) t.toolResult(ev);
        else t?.result?.(ev);
        return;
      }
      if (ev.type === 'update' || ev.type === 'reasoning') {
        const text = (ev.text || '').trim();
        if (!text) return;
        const p = this.ensureRunPill(ev);
        const span = p.addThought(text);
        if (ev.id != null) {
          this.byId.set(String(ev.id), { type: ev.type, span });
          capMap(this.byId, 512);
        }
        return;
      }
      if (ev.type === 'peer_message' || ev.type === 'channel_message') {
        this.ensureRunPill(ev).addHop(ev);
        return;
      }
      if (ev.type === 'worker' && ev.event !== 'asking') {
        const open = this.asks.get(ev.worker);
        if (open && ev.event !== 'summoned') {
          open.classList.replace('asking', 'asked');
          open.querySelector('.foot')?.remove();
          open.querySelector('.settle')?.remove();
          const word = ev.event === 'settled' && ev.by === 'user' ? 'Done' : ['replied', 'done', 'settled'].includes(ev.event) ? 'Answered' : 'Closed';
          open.querySelector('.title').append(el('span', 'meta', word));
          this.asks.delete(ev.worker);
        }
        if (ev.event === 'replied' || ev.event === 'settled') return;
        this.ensureRunPill(ev).addWorker(ev);
        return;
      }
    }
    if (ev.type !== 'tool_result' && !hoist) this.runPill = null;
    if (!hoist) this.daily(ev);
    // Each dispatcher turn in the trajectory opens with what started it (never emit raw wakeup echo lines in default Chat).
    if (this.lane === 't' && ev.turn && ev.turn !== this.turn && ev.type !== 'tool_result') {
      this.turn = ev.turn;
      this.activity?.finish();
      this.activity = null;
      this.trig(ev);
    } else if (this.lane === 't' && !ev.turn) this.turn = null;
    if (ev.type === 'tool') {
      if (!this.activity) {
        this.activity = new Activity();
        this.put(this.activity.node);
      }
      this.activity.add(ev);
      this.tools.set(ev.tool_id, this.activity);
      capMap(this.tools, 512);
      return;
    }
    if (ev.type === 'tool_result') {
      this.tools.get(ev.tool_id)?.result?.(ev);
      return;
    }
    // Thinking and short updates fold inside the activity drawer chronologically between tool calls.
    if (ev.type === 'update' || ev.type === 'reasoning') {
      const text = (ev.text || '').trim();
      if (!text) return;
      if (!this.activity) {
        this.activity = new Activity();
        this.put(this.activity.node);
      }
      const span = this.activity.addThought(text);
      if (ev.id != null) {
        this.byId.set(String(ev.id), { type: ev.type, span });
        capMap(this.byId, 512);
      }
      return;
    }
    if (!hoist && !ev.command) this.activity = null;
    // A voice call flows into the chat like typed messages, with a voice mark: no card, no summary.
    if (ev.type === 'voice_end' || ev.type === 'voice_summary') return;
    // A Phonic call's own lines, from before direct calls: the user's words and the partner's, as messages.
    if (ev.type === 'voice') ev = { ...ev, type: ev.who === 'user' ? 'user' : 'assistant', voice: true };
    if (ev.type === 'user' && ev.from_worker) {
      this.put(hopCard(ev));
      return;
    }
    if (ev.type === 'user' || ev.type === 'assistant') {
      if (this.global && ev.text) {
        said.set(ev.id, ev.text);
        capMap(said, 600);
      }
      let userStart = null;
      // Sent from a side thread: the thread's name above the message, one tap from it
      if (ev.type === 'user' && ev.thread) userStart = this.put(threadLine(ev));
      // In a side thread: what seimei wrote to it, over its message
      if (ev.type === 'user' && ev.from) {
        const trig = this.put(el('div', 'trig sender', ev.from === 'seimei' ? brand() : ev.from));
        userStart ??= trig;
      }
      const node = this.put(message(ev), hoist ? hoist.start : this.before);
      userStart ??= node;
      if (ev.type === 'assistant' && ev.id != null) {
        this.byId.set(String(ev.id), { type: 'assistant', node });
        capMap(this.byId, 512);
      }
      if (ev.type === 'user' && ev.voice) {
        this.spoken.add(ev.id);
        capSet(this.spoken, 512);
      }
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
      } else if (ev.re && (ev.re_pin || ev.re !== this.lastUser || this.between) && ((this.global && said.has(ev.re)) || ev.re_text)) {
        // A reply far from what it answers says which message that was.
        // re_pin: seimei named the message (re:), so the chip shows even right after it.
        if (ev.re > this.maxAnsweredRe) this.maxAnsweredRe = ev.re;
        node.prepend(anchor((this.global && said.get(ev.re)) || ev.re_text, ev.re, 'c'));
        this.between = false;
      } else if (ev.re && ev.re > this.maxAnsweredRe) {
        this.maxAnsweredRe = ev.re;
      }
      if (this.global && ev.type === 'assistant') replyable(node, ev, ev.text || '');
      if (this.lane === 't' && ev.type === 'assistant') {
        const b = el('button', 'reply-btn sl', 'Reply in chat');
        b.type = 'button';
        b.dataset.reply = ev.id;
        node.append(b);
      }
      return;
    }
    // What the turn itself shows (lane c: a summoned card, a picture) does not come between.
    if (ev.lane !== 'c') this.between = true;
    if (ev.type === 'system') this.note(ev);
    else if (ev.type === 'peer_message' || ev.type === 'channel_message') this.put(hopCard(ev));
    else if (ev.type === 'worker') {
      const open = this.asks.get(ev.worker);
      if (open && ev.event !== 'summoned') {
        open.classList.replace('asking', 'asked');
        open.querySelector('.foot')?.remove();
        open.querySelector('.settle')?.remove();
        const word = ev.event === 'settled' && ev.by === 'user' ? 'Done' : ['replied', 'done', 'settled'].includes(ev.event) ? 'Answered' : 'Closed';
        open.querySelector('.title').append(el('span', 'meta', word));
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
    }
    else if (ev.type === 'image') this.put(shown(ev));
    else if (ev.type === 'file') this.put(sentFile(ev));
    else if (ev.type === 'artifact') this.put(shownArtifact(ev));
    else if (ev.type === 'approval') {
      const label = ev.action === 'question' ? `${whoName(ev.who)} asked a question`
        : ev.action === 'secret' ? `${whoName(ev.who)} requested a secret`
        : `${whoName(ev.who)} wants to ${ev.target}`;
      replyable(this.put(approvalCard(ev)), ev, label);
      this.card = { aid: ev.aid, done: outcomes.get(ev.aid)?.t ?? null };
    }
    else if (ev.type === 'rate_limit') this.put(el('div', `note ${ev.status === 'rejected' ? 'error' : 'warn'}`, limitText(ev)));
  }
}

const asks = new Map();
export const main = new Renderer(thread, null, { asks, global: true });
const trail = new Renderer(traj, null, { lane: 't', asks, global: true });

// One event, drawn where it belongs: the trajectory gets it whole, the chat a fold line.
function route(ev, chat = main, t = trail) {
  if (inTraj(ev)) {
    t.add(ev);
    chat.fold(ev);
  } else chat.add(ev);
}

// ---------- live state ----------

let lastComposer = '';
let stopping = false;
let stopTimer = 0;

function clearStopping() {
  stopping = false;
  clearTimeout(stopTimer);
  stopTimer = 0;
}

function updateComposer() {
  if (!S.session.busy && stopping) clearStopping();
  const typing = input.value.trim() !== '' || attachments.length > 0;
  const stop = !!(S.session.busy && !typing);
  // Keep Send in the composer slot so an empty double-tap never triggers a voice call.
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
  const s = !S.online ? (S.awaySince ? 'away' : 'connecting')
    : !S.session.connected ? 'starting'
    : waitingApprovals().length ? 'waiting'
    : S.session.busy ? 'working' : 'idle';
  const text = { away: '', connecting: 'Connecting…', starting: 'Session starting…', waiting: '', working: 'Working', idle: '' }[s];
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
let frame = 0;
let liveTimer = 0;
let liveDirty = false;
let liveLastFlush = 0;
let stickLive = false;

function flushLive() {
  frame = 0;
  liveTimer = 0;
  liveDirty = false;
  liveLastFlush = performance.now();
  const stick = stickLive || pinned;
  stickLive = false;
  if (live) richLive();
  if (stick) toBottom();
}

function scheduleLive() {
  liveDirty = true;
  if (document.hidden || frame || liveTimer) return;
  const wait = Math.max(0, STREAM_FLUSH_MS - (performance.now() - liveLastFlush));
  if (wait <= 4) {
    frame = requestAnimationFrame(flushLive);
  } else {
    liveTimer = setTimeout(() => {
      liveTimer = 0;
      if (!document.hidden && liveDirty && !frame) frame = requestAnimationFrame(flushLive);
    }, wait);
  }
}

document.addEventListener('visibilitychange', () => {
  if (!document.hidden && live && liveDirty) scheduleLive();
});

export function clearLive() {
  if (frame) {
    cancelAnimationFrame(frame);
    frame = 0;
  }
  if (liveTimer) {
    clearTimeout(liveTimer);
    liveTimer = 0;
  }
  liveDirty = false;
  stickLive = false;
  if (live) {
    unobserveClips(live);
    live.remove();
  }
  live = null;
  liveText = '';
  liveFrozenNodes = 0;
  liveRe = null;
}

// Streaming text of the running turn, in the lane the turn belongs to.
export function onDelta(text, lane, re = null) {
  liveText += text;
  if (!live) {
    stickLive = pinned;
    live = el('div', 'msg assistant live');
    live.hidden = lane !== (S.lane === 't' ? 't' : 'c');
    liveFrozenNodes = 0;
    liveRe = typeof re === 'number' && re > 0 ? re : null;
    if (lane === 't') {
      traj.append(live);
    } else {
      const before = liveRe
        ? (main.hoistTarget(liveRe)?.start || (pending.size && main.lastUser === liveRe ? thread.querySelector(':scope > .msg.user.pending') : null))
        : null;
      thread.insertBefore(live, before);
    }
    syncWorking();
    if (document.hidden) {
      liveDirty = true;
    } else {
      flushLive();
    }
    return;
  }
  scheduleLive();
}

const MAX_DOM = 600;
const TRIM_TO = 450;
// Hard ceiling even when scrolled up so long unpinned sessions never grow DOM unbounded.
const HARD_MAX_DOM = 1600;
const HARD_TRIM_TO = 1200;

function trimLane(box, maxDom = MAX_DOM, trimTo = TRIM_TO) {
  if (box.childElementCount <= maxDom) return false;
  const kids = box.children;
  let cutId = 0;
  for (let i = Math.max(0, kids.length - trimTo); i < kids.length; i++) {
    const id = Number(kids[i].dataset.id);
    if (id > 0) { cutId = id; break; }
  }
  if (!cutId) return false;
  let removed = false;
  let cur = box.firstElementChild;
  while (cur) {
    const next = cur.nextElementSibling;
    const id = Number(cur.dataset.id);
    if (id >= cutId) break;
    const keep = cur.classList.contains('older') || cur.classList.contains('empty')
      || cur.classList.contains('traj-empty') || cur.classList.contains('live')
      || cur.classList.contains('asking')
      || (cur.classList.contains('approval') && !cur.classList.contains('settled'));
    if (!keep) {
      unobserveClips(cur);
      cur.remove();
      removed = true;
    }
    cur = next;
  }
  return removed;
}

function trimLiveDom(hard = false) {
  const maxDom = hard ? HARD_MAX_DOM : MAX_DOM;
  const trimTo = hard ? HARD_TRIM_TO : TRIM_TO;
  const trimmed = trimLane(thread, maxDom, trimTo) | trimLane(traj, maxDom, trimTo);
  if (!trimmed) return;
  // Clamp firstId to the oldest kept DOM element across both lanes so loadOlder never duplicates kept cards or messages.
  let minId = Infinity;
  for (const box of [thread, traj]) {
    for (let cur = box.firstElementChild; cur; cur = cur.nextElementSibling) {
      const id = Number(cur.dataset.id);
      if (id > 0) {
        if (id < minId) minId = id;
        break;
      }
    }
  }
  if (Number.isFinite(minId) && (!firstId || minId > firstId)) firstId = minId;
  older.hidden = olderT.hidden = !firstId || firstId <= 1;
}

export function finishReplay() {
  trimLiveDom();
  if (pinned || nearBottom()) toBottom();
}

// A logged event: draw it, keep the streaming reply last, and follow the bottom.
export function addEvent(ev, replaying = false) {
  // The user's own message always comes into view, even sent while scrolled up.
  const stick = pinned || nearBottom() || ev.type === 'user';
  if (ev.id && firstId === null) {
    firstId = ev.id;
    older.hidden = olderT.hidden = firstId <= 1;
  }
  if (ev.type === 'user' && ev.cid && pending.has(ev.cid)) {
    removePending(ev.cid);
  }
  if (ev.type === 'assistant' && !ev.command) clearLive();
  const firstPending = ev.type === 'assistant' && !ev.re_pin && ev.re && !inTraj(ev) && pending.size > 0 && main.lastUser === ev.re
    ? thread.querySelector(':scope > .msg.user.pending')
    : null;
  if (firstPending) main.before = firstPending;
  try {
    route(ev);
  } finally {
    if (firstPending) main.before = null;
  }
  // Keep an active turn's streaming bubble above a newer user message sent mid-turn (even while still pending).
  const liveHoisted = live && live.parentNode === thread && liveRe
    && (main.hoistTarget(liveRe) || (pending.size > 0 && main.lastUser === liveRe));
  if (live && !liveHoisted) live.parentNode.append(live);
  hello();
  if (stick) {
    if (!replaying) trimLiveDom(false);
    toBottom();
  } else {
    if (!replaying && (thread.childElementCount > HARD_MAX_DOM || traj.childElementCount > HARD_MAX_DOM)) {
      trimLiveDom(true);
    }
    if (!replaying && /^(user|assistant|approval|worker|image|artifact)$/.test(ev.type) && !/^(replied|settled)$/.test(ev.event) && inTraj(ev) === (S.lane === 't')) {
      missed++;
      jumpState();
    }
  }
  if (!replaying) say(spoken(ev));
}

// The line the live region reads for an event: a card that arrives, a reply, a card that settles
function spoken(ev) {
  if (ev.type === 'assistant') return `${brand()} replied`;
  if (ev.type === 'approval') return `${whoName(ev.who)} wants to ${ev.target || ev.action}`;
  if (ev.type === 'approval_done') return approvals.get(ev.aid)?.querySelector('.foot .left')?.textContent || '';
  if (ev.type === 'worker' && ev.event === 'asking') return `${ev.name} asks: ${oneSentence(ev.text || '')}`;
  if (ev.type === 'worker' && ev.event === 'done') return `${ev.name} finished`;
  if (ev.type === 'worker' && ev.event === 'failed') return `${ev.name} failed`;
  return '';
}

// An empty chat greets instead of showing a blank sheet; an empty trajectory says what will show.
function hello() {
  const empty = (t) => {
    for (let c = t.firstElementChild; c; c = c.nextElementSibling) {
      if (!c.matches('.older, .note.day, .traj-empty, [hidden]')) return false;
    }
    return true;
  };
  const isEmpty = empty(thread);
  const connecting = $('connecting');
  const showConnecting = S.lane === 'c' && isEmpty && !S.online && !S.awaySince;
  if (connecting) connecting.hidden = !showConnecting;
  $('hello').hidden = S.lane !== 'c' || !isEmpty || showConnecting;
  $('traj-empty').hidden = !empty(traj);
}

// ---------- chat | trajectory ----------

S.lane = 'c';

export function showLane(lane, goto = null) {
  const targetTab = lane === 't' ? 'trajectory' : lane === 'k' ? 'tasks' : 'chat';
  if (S.tab !== targetTab) {
    S.lane = lane;
    hooks.goTab?.(targetTab);
  } else {
    S.lane = lane;
    document.body.dataset.lane = lane;
  }
  if (live) live.hidden = live.parentNode !== (lane === 't' ? traj : thread);
  syncWorking();
  hello();
  if (goto) {
    requestAnimationFrame(() => {
      const sc = lane === 't' ? trajLog : log;
      if (flash(lane === 't' ? traj : thread, goto)) {
        if (lane === 't') pinnedT = nearBottom(sc);
        else pinned = nearBottom(sc);
      }
      jumpState();
      hooks.lift?.();
    });
  } else if (lane === 't' && pinnedT) {
    requestAnimationFrame(() => { trajLog.scrollTop = trajLog.scrollHeight; jumpState(); hooks.lift?.(); });
  } else {
    jumpState();
    hooks.lift?.();
  }
}

// ---------- history ----------

let firstId = null;
let loadingOlder = false;

export function resetChat() {
  clearLive();
  asks.clear();
  approvals.clear();
  openApprovals.clear();
  outcomes.clear();
  said.clear();
  quotable.clear();
  for (const box of [thread, traj]) {
    let cur = box.firstElementChild;
    while (cur) {
      const next = cur.nextElementSibling;
      const keep = cur === older || cur === olderT || cur.classList.contains('traj-empty') || cur.classList.contains('pending');
      if (!keep) {
        unobserveClips(cur);
        cur.remove();
      }
      cur = next;
    }
  }
  main.reset();
  trail.reset();
  if (pending.size) thread.append(...pending.values());
  firstId = null;
  missed = 0;
  older.hidden = olderT.hidden = true;
  jumpState();
  hello();
}

export function loadHistory(r) {
  restoreOutbox(r.events);
  batching = true;
  try {
    r.events.forEach((ev) => {
      if (ev.type === 'user' && ev.cid && pending.has(ev.cid)) {
        removePending(ev.cid);
      }
      route(ev);
    });
  } finally {
    batching = false;
  }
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
    const r = await fetch(`api/history?before=${firstId}&limit=${limit}`).then((x) => x.json()).catch(() => null);
    if (!r || !Array.isArray(r.events)) return;
    if (!r.events.length) {
      older.hidden = olderT.hidden = true;
      return;
    }
    const height = log.scrollHeight;
    const heightT = trajLog.scrollHeight;
    const anchor = older.nextSibling;
    const anchorT = traj.querySelector(':scope > :not(.older, .traj-empty)');
    const frag = document.createDocumentFragment();
    const fragT = document.createDocumentFragment();
    const page = new Renderer(frag, null, { asks, global: true });
    const pageT = new Renderer(fragT, null, { lane: 't', asks, global: true });
    batching = true;
    try {
      r.events.forEach((ev) => route(ev, page, pageT));
    } finally {
      batching = false;
    }
    thread.insertBefore(frag, anchor);
    traj.insertBefore(fragT, anchorT);
    // Drop the day chip that now repeats right after the inserted page.
    for (const a of [anchor, anchorT]) {
      if (a?.classList?.contains('day') && a.textContent === dayLabel(r.events.at(-1).t)) a.remove();
    }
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

// A search hit in the chat (search.js): earlier pages load until its message is in, then its lane shows it.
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

// The draft survives reloads; it lives only in this browser.
const DRAFT = 'seimei.draft';
let draftTimer = 0;
function saveDraft(now = false) {
  const flush = () => {
    draftTimer = 0;
    try {
      if (input.value) localStorage.setItem(DRAFT, input.value);
      else localStorage.removeItem(DRAFT);
    } catch {}
  };
  if (now) {
    if (draftTimer) clearTimeout(draftTimer);
    flush();
  } else if (!draftTimer) {
    draftTimer = setTimeout(flush, 300);
  }
}
try { input.value = localStorage.getItem(DRAFT) || ''; } catch {}

$('composer').addEventListener('submit', async (e) => {
  e.preventDefault();
  const text = input.value.trim();
  const sending = attachments.splice(0);
  if (!text && !sending.length) return;
  if (!S.online && sending.length) {
    attachments.push(...sending);
    snack("You're offline. Draft saved.");
    return;
  }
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
  if (!S.online) {
    queueOffline(text, reply);
  } else {
    deliver(text, sending, reply);
  }
});

// Reply (hover button, long press, or "Reply in chat" in the trajectory): the next message answers that message or card.
let replyTo = null;
function replyIn(id) {
  replyTo = { id, ...(quotable.get(id) || { text: said.get(id) || '', lane: 't' }) };
  $('quote-text').textContent = `Replying to: ${replyTo.text.replace(/\s+/g, ' ').trim()}`;
  $('quote').hidden = false;
  showLane('c');
  input.focus();
}
function quoteOff() {
  replyTo = null;
  $('quote').hidden = true;
}
$('quote-x').addEventListener('click', quoteOff);

// The message shows at once, dimmed, until the server echoes it back; queued and failed ones auto-retry on reconnect reusing cid.
const pending = new Map();
const outbox = new Map();
const OUTBOX_KEY = 'seimei.outbox';
let outboxRestored = false;
let flushingOutbox = false;

function saveOutbox() {
  try {
    const items = [];
    for (const item of outbox.values()) {
      if ((item.queued || item.failed) && !item.sending.length) {
        items.push({ cid: item.cid, text: item.text, reply: item.reply });
      }
    }
    if (items.length) localStorage.setItem(OUTBOX_KEY, JSON.stringify(items));
    else localStorage.removeItem(OUTBOX_KEY);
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
  const node = el('div', 'msg user pending');
  if (reply) node.append(anchor(reply.text, reply.id, reply.lane || 't'));
  const imgs = sending.filter((a) => a.kind === 'image');
  if (imgs.length) {
    const pics = el('div', `pics n${Math.min(imgs.length, 3)}${text ? '' : ' only'}`);
    imgs.forEach((a) => { const i = el('img', 'pic'); i.src = a.url; pics.append(i); });
    node.append(pics);
  }
  const docs = sending.filter((a) => a.kind === 'file');
  if (docs.length) {
    const box = el('div', 'files');
    docs.forEach((a) => box.append(el('div', 'fchip', a.name)));
    node.append(box);
  }
  if (text) node.append(document.createTextNode(text));
  node.dataset.cid = cid;
  return node;
}

function attachPendingActions(item, label, showRetry) {
  item.node.querySelector('.failed-acts')?.remove();
  const row = el('div', 'failed-acts');
  const msg = el('span', null, label);
  const edit = el('button', 'retry sl', 'Edit');
  const del = el('button', 'retry sl', 'Delete');
  edit.type = del.type = 'button';
  if (showRetry) {
    const again = el('button', 'retry sl', 'Retry');
    again.type = 'button';
    again.addEventListener('click', () => {
      const { cid, text, sending, reply } = item;
      removePending(cid);
      // Reuse cid so server-side idempotency prevents double-posting after a lost response.
      deliver(text, sending.filter((a) => a.kind !== 'file' || a.id), reply, cid);
    });
    row.append(msg, again, edit, del);
  } else {
    row.append(msg, edit, del);
  }
  edit.addEventListener('click', () => {
    const { cid, text, reply } = item;
    removePending(cid);
    if (text) {
      input.value = input.value ? `${text}\n${input.value}` : text;
      autosize();
      updateComposer();
      saveDraft(true);
    }
    if (reply) replyIn(reply.id);
    else input.focus();
    hello();
  });
  del.addEventListener('click', () => {
    removePending(item.cid);
    hello();
  });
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
  for (const s of saved) {
    if (!s?.cid || !s?.text || echoed.has(s.cid)) continue;
    queueOffline(s.text, s.reply || null, s.cid, false);
  }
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
  } finally {
    flushingOutbox = false;
  }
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
    // Files upload as soon as they are picked; wait for any still on the way.
    await Promise.all(sending.map((a) => a.upload).filter(Boolean));
    if (sending.some((a) => a.kind === 'file' && !a.id)) throw new Error('upload');
    await post('api/send', { text, cid, reply: reply?.id, images: sending.filter((a) => a.kind === 'image').map((a) => ({ data: a.data })),
      files: sending.filter((a) => a.kind === 'file').map((a) => a.id) });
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
let slashCommands = [];
let slashItems = [];
let slashActive = 0;
let slashDismissed = null;

export function setCommands(list) {
  slashCommands = Array.isArray(list)
    ? list.filter((c) => c && typeof c.name === 'string' && c.name.trim())
    : [];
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
    const row = el('button', `slash-item sl${idx === slashActive ? ' on' : ''}`);
    row.type = 'button';
    row.setAttribute('role', 'option');
    row.setAttribute('aria-selected', idx === slashActive ? 'true' : 'false');
    const head = el('span', 'slash-head');
    head.append(el('span', 'slash-name', `/${cmd.name}`));
    if (cmd.args) head.append(el('span', 'slash-args', cmd.args));
    row.append(head);
    if (cmd.summary) row.append(el('span', 'slash-summary', cmd.summary));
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
    autosize();
    updateComposer();
    saveDraft(true);
    $('composer').requestSubmit();
    return;
  }
  input.value = `/${cmd.name}${cmd.args ? ' ' : ''}`;
  autosize();
  updateComposer();
  saveDraft();
  input.focus();
  input.setSelectionRange?.(input.value.length, input.value.length);
}

input.addEventListener('input', () => { autosize(); updateComposer(); saveDraft(); updateSlashMenu(); });
input.addEventListener('blur', () => { closeSlashMenu(); });
input.addEventListener('keydown', (e) => {
  if (slashMenu && !slashMenu.hidden && slashItems.length && !e.isComposing) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      slashActive = (slashActive + 1) % slashItems.length;
      renderSlashMenu();
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      slashActive = (slashActive - 1 + slashItems.length) % slashItems.length;
      renderSlashMenu();
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      slashDismissed = input.value;
      closeSlashMenu();
      return;
    }
    if (e.key === 'Tab') {
      e.preventDefault();
      pickSlashCommand(slashItems[slashActive], false);
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey) {
      const active = slashItems[slashActive];
      const exact = input.value.toLowerCase() === `/${active.name.toLowerCase()}`;
      if (!exact || (active.args || '').startsWith('<')) {
        e.preventDefault();
        pickSlashCommand(active, true);
        return;
      }
      closeSlashMenu();
      e.preventDefault();
      $('composer').requestSubmit();
      return;
    }
  }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && finePointer) {
    e.preventDefault();
    $('composer').requestSubmit();
  }
});
stopBtn.addEventListener('click', async () => {
  if (stopping || !S.session.busy) return;
  stopping = true;
  updateComposer();
  // Re-enable after a short fallback so the user can retry if the turn stays busy.
  stopTimer = setTimeout(() => {
    if (!stopping) return;
    clearStopping();
    updateComposer();
  }, 3000);
  try {
    await post('api/interrupt', {});
  } catch {
    if (!stopping) return;
    clearStopping();
    updateComposer();
    snack("Couldn't stop right now");
  }
});

// ---------- images ----------

// The model reads images up to 1568 px on the long side; anything bigger only costs upload time.
const MAX_SIDE = 1568;
const attachments = [];

const toBase64 = (blob) => new Promise((resolve, reject) => {
  const r = new FileReader();
  r.onload = () => resolve(String(r.result).split(',')[1]);
  r.onerror = reject;
  r.readAsDataURL(blob);
});

const MAX_MODEL_BYTES = 5 << 20;

// Returns true when bytes are a GIF87a/GIF89a stream with more than one image frame.
function isAnimatedGif(bytes) {
  if (bytes.length < 14 || bytes[0] !== 0x47 || bytes[1] !== 0x49 || bytes[2] !== 0x46
      || bytes[3] !== 0x38 || (bytes[4] !== 0x37 && bytes[4] !== 0x39) || bytes[5] !== 0x61) return false;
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
      i++; // LZW minimum code size
      while (i < bytes.length) {
        const len = bytes[i++];
        if (len === 0) break;
        i += len;
      }
    } else if (b === 0x21) {
      if (i + 2 >= bytes.length) return false;
      i += 2;
      while (i < bytes.length) {
        const len = bytes[i++];
        if (len === 0) break;
        i += len;
      }
    } else {
      return false;
    }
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

const MAX_FILE = 50 << 20;
const PICTURE = /^image\/(jpeg|png|webp|gif)$/;
const isGifFile = (f) => f.type === 'image/gif' || /\.gif$/i.test(f.name || '');

// Any other file goes up to the server right away; the message then names it by id.
function uploadFile(f) {
  const isImg = f.type.startsWith('image/') || isGifFile(f);
  const a = { kind: 'file', name: f.name || 'file', size: f.size, id: null, url: isImg ? URL.createObjectURL(f) : null };
  a.upload = fetch(`api/upload?name=${encodeURIComponent(a.name)}`, {
    method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: f,
  }).then(async (r) => {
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
        // Animated GIFs are never flattened through canvas: keep small ones inline and upload larger ones.
        if (f.size <= MAX_MODEL_BYTES && pics < 6) {
          attachments.push({ kind: 'image', data: await toBase64(f), url: URL.createObjectURL(f) });
        } else if (f.size > MAX_FILE) {
          main.add({ type: 'system', level: 'error', text: `${f.name} is larger than 50 MB.` });
        } else if (files < 10) {
          attachments.push(uploadFile(f));
        }
      } else if ((PICTURE.test(f.type) || gif) && pics < 6) {
        attachments.push(await prepare(f));
      } else if (f.size > MAX_FILE) {
        main.add({ type: 'system', level: 'error', text: `${f.name} is larger than 50 MB.` });
      } else if (files < 10) {
        attachments.push(uploadFile(f));
      }
    } catch {
      main.add({ type: 'system', level: 'error', text: `Couldn't read ${f.name || 'that file'}` });
    }
  }
  renderAttachments();
}
window.addEventListener('seimei:voice-note', (e) => { if (e.detail) addFiles([e.detail]); });

function renderAttachments() {
  const box = $('attachments');
  box.replaceChildren();
  attachments.forEach((a, i) => {
    const hasImg = !!a.url;
    const item = el('div', `att${hasImg ? '' : ' file'}${a.upload ? ' busy' : ''}`);
    if (hasImg) {
      const img = el('img');
      img.src = a.url;
      img.alt = a.name || '';
      item.append(img);
    } else {
      item.append(svg(fileIcon(a.fkind), 20), el('span', 'fname', a.name));
    }
    const x = el('button', 'remove sl');
    x.type = 'button';
    x.setAttribute('aria-label', 'Remove');
    x.append(svg('M6 6l12 12M18 6 6 18', 14));
    x.addEventListener('click', () => {
      if (a.url) URL.revokeObjectURL(a.url);
      attachments.splice(i, 1);
      renderAttachments();
    });
    item.append(x);
    box.append(item);
  });
  box.hidden = attachments.length === 0;
  updateComposer();
  if (pinned) log.scrollTop = log.scrollHeight;
  if (!jump.hidden) positionJump();
}

$('attach').addEventListener('click', () => $('file').click());
$('file').addEventListener('change', (e) => {
  addFiles([...e.target.files]);
  e.target.value = '';
});
input.addEventListener('paste', (e) => {
  const imgs = [...(e.clipboardData?.files || [])].filter((f) => f.type.startsWith('image/') || isGifFile(f));
  if (imgs.length) {
    e.preventDefault();
    addFiles(imgs);
  }
});
$('composer').addEventListener('dragover', (e) => e.preventDefault());
$('composer').addEventListener('drop', (e) => {
  e.preventDefault();
  addFiles([...(e.dataTransfer?.files || [])]);
});

// A tap on a message shows when it was sent; on a shikigami card opens it; on a picture zooms; on a fold line or an anchor goes to what it names.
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
  // A picture from the host: local.js opens it, with its own full-size and save links.
  if (e.target.matches('img.local-pic')) return;
  if (e.target.matches('img.pic')) {
    const n = e.target.dataset.name;
    return view(e.target.src, n ? { full: `api/files/${n}`, save: `api/files/${n}?download=1` } : {});
  }
  const settle = e.target.closest('[data-settle]');
  if (settle) {
    settle.disabled = true;
    return fetch(`api/workers/${encodeURIComponent(settle.dataset.settle)}/settle`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' }).then((r) => { if (!r.ok) settle.disabled = false; }, () => { settle.disabled = false; });
  }
  const card = e.target.closest('.wcard, .report, .evline, .run-agent');
  if (card?.dataset.worker && !e.target.closest('a, .more') && !getSelection().toString()) {
    // Answer opens the page with its answer field ready
    const go = openWorker(card.dataset.worker);
    if (e.target.closest('[data-answer]')) go.then(() => $('spage').querySelector('textarea')?.focus());
    return go;
  }
  const msg = e.target.closest('.msg');
  if (!msg || e.target.closest('a') || getSelection().toString()) return;
  const t = msg.querySelector(':scope > .time');
  if (t) t.remove();
  else if (msg.dataset.t) msg.append(el('span', 'time', clock(+msg.dataset.t)));
}
thread.addEventListener('click', onTap);
traj.addEventListener('click', onTap);

// Ask on the side: a new side thread about this message of seimei's.
function askOnSide(id) {
  const text = said.get(id) || quotable.get(id)?.text || '';
  openDraft({ id, text });
}

// A long press (or a right click) on something answerable: Reply, Ask on the side for seimei's own words, Copy.
const COPY = 'M10 8h8.5A1.5 1.5 0 0 1 20 9.5v9a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 8 18.5V10a2 2 0 0 1 2-2zM16 8V5.5A1.5 1.5 0 0 0 14.5 4h-9A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16H8';
function msgMenu(id) {
  const q = quotable.get(id) || { text: said.get(id) || '' };
  const opt = (icon, label, run) => {
    const b = el('button', 'mopt sl');
    b.type = 'button';
    b.append(svg(icon, 22), el('span', null, label));
    b.addEventListener('click', () => { closeSheet(); run(); });
    return b;
  };
  const flat = q.text.replace(/\s+/g, ' ').trim();
  const opts = [opt(REPLY, 'Reply', () => replyIn(id))];
  if (q.type === 'assistant') opts.push(opt(THR, 'Ask on the side', () => askOnSide(id)));
  opts.push(opt(COPY, 'Copy', () => navigator.clipboard?.writeText(q.text).then(() => snack('Copied'), () => null)));
  const who = el('div', 'mwho');
  who.innerHTML = mdInline(flat.length > 90 ? `${flat.slice(0, 90)}…` : flat);
  sheet.body.replaceChildren(who, ...opts);
  showSheet('rowmenu');
}
const PRESS = 450;
let press = null;
function pressStart(e) {
  const node = e.target.closest('.replyable');
  if (e.pointerType !== 'touch' || !node || e.target.closest('a, button, input, textarea, pre')) return;
  const p = { x: e.clientX, y: e.clientY, fired: false };
  p.timer = setTimeout(() => {
    p.fired = true;
    navigator.vibrate?.(12);
    msgMenu(+node.dataset.rid);
  }, PRESS);
  press = p;
}
function pressMove(e) {
  if (press && !press.fired && Math.hypot(e.clientX - press.x, e.clientY - press.y) > 10) pressEnd();
}
function pressEnd() {
  if (!press) return;
  clearTimeout(press.timer);
  // A fired press swallows the click that may follow it, and no later tap.
  if (press.fired) setTimeout(() => { press = null; }, 400);
  else press = null;
}
for (const box of [thread, traj]) {
  box.addEventListener('pointerdown', pressStart);
  box.addEventListener('pointermove', pressMove);
  box.addEventListener('pointerup', pressEnd);
  box.addEventListener('pointercancel', pressEnd);
  box.addEventListener('contextmenu', (e) => {
    if (press?.fired) return e.preventDefault();
    // A right click with the mouse: the same menu, unless text is selected (the browser's own menu copies it)
    const node = e.target.closest('.replyable');
    if (!node || e.target.closest('a, pre') || getSelection().toString()) return;
    e.preventDefault();
    msgMenu(+node.dataset.rid);
  });
}
