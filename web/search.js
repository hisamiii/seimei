// The Search page (api/search): what was said in the chat, side threads and shikigami, newest first.
import { $, h, svg, patch, ICON } from './dom.js';
import { brand, clock, dayKey, dayLabel, getJSON, finePointer } from './core.js';
import { mdInline } from './md.js';
import { nav } from './drawer.js';
import { THR } from './threads.js';
import { openAt } from './agents.js';

const WAIT = 250;
const page = $('search');
let query = '', hits = [], more = false, run = 0, timer = 0, input = null, list = null;

function build() {
  input = h('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search chat, side threads, and agents' });
  input.addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(() => find(input.value.trim()), WAIT); });
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') { clearTimeout(timer); find(input.value.trim()); } });
  list = h('div', { class: 'slist' });
  page.replaceChildren(h('label', { class: 'asearch' }, svg(ICON.search, 20), input), list);
  list.addEventListener('click', (e) => {
    const row = e.target.closest('[data-hit]');
    if (row) { open(hits[+row.dataset.hit]); return; }
    const older = e.target.closest('[data-older]');
    if (older) {
      older.disabled = true;
      find(query, hits.at(-1).t).then(() => { older.disabled = false; });
    }
  });
}

export function showSearch() {
  if (!input) build();
  draw();
  if (!input.value && finePointer) input.focus();
}

async function find(q, before = null) {
  const mine = ++run;
  if (!q) { query = ''; hits = []; more = false; return draw(); }
  const r = await getJSON(`api/search?q=${encodeURIComponent(q)}${before != null ? `&before=${before}` : ''}`);
  if (!r || mine !== run) return;
  query = q;
  hits = before != null ? hits.concat(r.hits) : r.hits;
  more = r.more;
  draw();
}

function place(hit) {
  if (hit.in === 'chat') {
    return { icon: h('i', { class: 'glyph g22', 'aria-hidden': 'true' }), name: brand(), tag: hit.lane === 't' ? 'Trajectory' : '' };
  }
  return { icon: svg(hit.in === 'thread' ? THR : ICON.bot, 20), name: hit.name, tag: hit.in === 'thread' ? 'Side thread' : 'Agent' };
}

function row(hit, idx) {
  const { icon, name, tag } = place(hit);
  const top = h('span', { class: 'top' }, h('b', null, name), tag ? h('span', { class: 'tag' }, tag) : null, h('time', null, clock(hit.t)));
  const sub = h('span', { class: 'sub' });
  if (hit.type === 'user' || (hit.type === 'voice' && hit.who === 'user')) sub.append(h('span', { class: 'who' }, 'You: '));
  sub.append(h('span', { class: 'md-snip', html: (hit.parts || []).map((p, i) => (i % 2 ? `<mark>${mdInline(p)}</mark>` : mdInline(p))).join('') }));
  return h('button', { class: 'agent shit sl', type: 'button', dataset: { key: `${hit.in}:${hit.id}`, hit: String(idx) } },
    h('span', { class: 'tile done' }, icon), h('span', { class: 'txt' }, top, sub));
}

function open(hit) {
  if (hit.in === 'chat') nav.chatEvent(hit.lane === 't' ? 't' : 'c', hit.id);
  else openAt(hit.in, hit.log, hit.id);
}

function draw() {
  if (!list) return;
  const parts = [];
  let day = null, sec = null;
  hits.forEach((hit, idx) => {
    if (dayKey(hit.t) !== day) {
      day = dayKey(hit.t);
      sec = h('section', { class: 'agroup', dataset: { key: `d:${day}`, patch: '' } }, h('h2', null, dayLabel(hit.t)));
      parts.push(sec);
    }
    sec.append(row(hit, idx));
  });
  if (more) parts.push(h('button', { class: 'older sl', type: 'button', dataset: { older: '' } }, 'Older matches'));
  if (!hits.length) {
    parts.push(h('div', { class: 'empty' },
      h('b', null, query ? 'No matches' : 'Search your history'),
      h('span', null, query ? 'All search terms must appear in the same message.' : 'Search messages, side threads, and agents')));
  }
  patch(list, parts, 'key');
}
