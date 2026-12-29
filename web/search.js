// The Search page (api/search): what was said in the chat, the side threads and the shikigami, newest first; a hit opens where it was said.
import { $, brand, el, svg, clock, dayKey, dayLabel, getJSON, finePointer } from './util.js';
import { mdInline } from './md.js';
import { nav } from './drawer.js';
import { THR } from './threads.js';
import { openAt } from './agents.js';

export const SEARCH = 'M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-3.5-3.5';
const BOT = 'M8 8h8a3 3 0 0 1 3 3v5a3 3 0 0 1-3 3H8a3 3 0 0 1-3-3v-5a3 3 0 0 1 3-3zM12 4v4M9.5 13v.5M14.5 13v.5';
const WAIT = 250;

const page = $('search');
let query = '';
let hits = [];
let more = false;
// Only the latest search draws: an answer to an older query is dropped.
let run = 0;
let timer = 0;
let input = null;
let list = null;

function build() {
  const field = el('label', 'asearch');
  input = el('input');
  input.type = 'search';
  input.placeholder = 'Search';
  input.setAttribute('aria-label', 'Search chat, side threads, and agents');
  input.addEventListener('input', () => {
    clearTimeout(timer);
    timer = setTimeout(() => find(input.value.trim()), WAIT);
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      clearTimeout(timer);
      find(input.value.trim());
    }
  });
  field.append(svg(SEARCH, 20), input);
  list = el('div', 'slist');
  page.replaceChildren(field, list);
}

export function showSearch() {
  if (!input) build();
  draw();
  if (!input.value && finePointer) input.focus();
}

async function find(q, before = null) {
  const mine = ++run;
  if (!q) {
    query = '';
    hits = [];
    more = false;
    return draw();
  }
  const r = await getJSON(`api/search?q=${encodeURIComponent(q)}${before != null ? `&before=${before}` : ''}`);
  if (!r || mine !== run) return;
  query = q;
  hits = before != null ? hits.concat(r.hits) : r.hits;
  more = r.more;
  draw();
}

// Where a hit was said, and who said it.
function place(h) {
  if (h.in === 'chat') {
    const g = el('i', 'glyph g22');
    g.setAttribute('aria-hidden', 'true');
    return { icon: g, name: brand(), tag: h.lane === 't' ? 'Trajectory' : '' };
  }
  return { icon: svg(h.in === 'thread' ? THR : BOT, 20), name: h.name, tag: h.in === 'thread' ? 'Side thread' : 'Agent' };
}

function row(h) {
  const b = el('button', 'agent shit sl');
  b.type = 'button';
  const { icon, name, tag } = place(h);
  const t = el('span', 'tile done');
  t.append(icon);
  const top = el('span', 'top');
  top.append(el('b', null, name));
  if (tag) top.append(el('span', 'tag', tag));
  top.append(el('time', null, clock(h.t)));
  const sub = el('span', 'sub');
  if (h.type === 'user' || (h.type === 'voice' && h.who === 'user')) sub.append(el('span', 'who', 'You: '));
  const snippet = el('span', 'md-snip');
  snippet.innerHTML = (h.parts || []).map((p, i) => (i % 2 ? `<mark>${mdInline(p)}</mark>` : mdInline(p))).join('');
  sub.append(snippet);
  const txt = el('span', 'txt');
  txt.append(top, sub);
  b.append(t, txt);
  b.addEventListener('click', () => open(h));
  return b;
}

function open(h) {
  if (h.in === 'chat') nav.chatEvent(h.lane === 't' ? 't' : 'c', h.id);
  else openAt(h.in, h.log, h.id);
}

function draw() {
  if (!list) return;
  const parts = [];
  let day = null;
  let sec = null;
  for (const h of hits) {
    if (dayKey(h.t) !== day) {
      day = dayKey(h.t);
      sec = el('section', 'agroup');
      sec.append(el('h2', null, dayLabel(h.t)));
      parts.push(sec);
    }
    sec.append(row(h));
  }
  if (more) {
    const b = el('button', 'older sl', 'Older matches');
    b.addEventListener('click', () => {
      b.disabled = true;
      find(query, hits.at(-1).t).then(() => { b.disabled = false; });
    });
    parts.push(b);
  }
  if (!hits.length) {
    const empty = el('div', 'empty');
    if (query) empty.append(el('b', null, 'No matches'), el('span', null, 'All search terms must appear in the same message.'));
    else empty.append(el('b', null, 'Search your history'), el('span', null, 'Search messages, side threads, and agents'));
    parts.push(empty);
  }
  list.replaceChildren(...parts);
}
