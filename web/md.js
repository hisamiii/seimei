// Small Markdown renderer for seimei's replies.
// Everything is escaped first; only the tags built here can appear, so raw HTML in a reply never runs.

import { renderMath } from './math.js';

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const esc = (s) => s.replace(/[&<>"']/g, (c) => ESC[c]);

const link = (href, text) => `<a href="${esc(href)}" target="_blank" rel="noopener noreferrer">${text}</a>`;
const LOCAL_IMG_EXT = /\.(png|jpe?g|webp|gif)$/i;

function parseFileUri(raw) {
  const [body, frag = ''] = raw.split('#');
  let path = body.replace(/^file:\/\//, '');
  try { path = decodeURIComponent(path); } catch {}
  const lm = frag.match(/^L(\d+)(?:-L?(\d+))?$/i);
  const start = lm ? +lm[1] : 0;
  const end = lm ? +(lm[2] || lm[1]) : 0;
  return { path, start, end };
}

function fileLink(label, raw) {
  const { path, start, end } = parseFileUri(raw);
  let shown = label;
  if (start && !/[:#]L?\d/.test(shown)) shown += end > start ? `:${start}-${end}` : `:${start}`;
  const range = start ? ` data-file-start="${start}" data-file-end="${end}"` : '';
  return `<a class="file-link" href="#file" data-file-path="${esc(path)}"${range} title="${esc(path)}">${esc(shown)}</a>`;
}

function fileImage(alt, raw) {
  const { path } = parseFileUri(raw);
  if (!LOCAL_IMG_EXT.test(path)) return fileLink(alt || path.split('/').pop() || 'file', raw);
  const src = `api/local?raw=1&w=thumb&path=${encodeURIComponent(path)}`;
  return `<img class="pic local-pic" src="${esc(src)}" data-local-path="${esc(path)}" alt="${esc(alt)}" loading="lazy">`;
}

function inline(src) {
  const slots = [];
  const put = (html) => `\u0000${slots.push(html) - 1}\u0000`;
  // NUL marks the slots, so the text itself may hold none.
  let s = src.replace(/\u0000/g, '').replace(/`([^`\n]+)`/g, (_, c) => put(`<code>${esc(c)}</code>`));
  // Inline math runs before links and emphasis so `_` and `*` inside TeX stay intact.
  s = s.replace(/(?<!\\)\$\$((?:\\\$|[^\n$])+?)(?<!\\)\$\$/g, (_, m) => put(renderMath(m, false)));
  s = s.replace(/\\\(((?:[^\\\n]|\\[^)\n])+?)\\\)/g, (_, m) => put(renderMath(m, false)));
  s = s.replace(/(?<![\\$])\$(?!\s)((?:\\\$|[^\n$])+?)(?<![\s\\])\$(?![0-9$])/g, (_, m) => put(renderMath(m, false)));
  s = s.replace(/!\[([^\]\n]*)\]\((file:\/\/\/[^\s)]+)\)/g, (_, a, u) => put(fileImage(a, u)));
  s = s.replace(/\[([^\]\n]+)\]\((file:\/\/\/[^\s)]+)\)/g, (_, t, u) => put(fileLink(t, u)));
  s = s.replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, t, u) => put(link(u, esc(t))));
  s = s.replace(/https?:\/\/[^\s<>()]*[^\s<>().,;:!?'"]/g, (u) => put(link(u, esc(u))));
  s = esc(s)
    .replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>')
    // Emphasis hugs its text: `a * b * c` stays arithmetic.
    .replace(/(^|[^\w*])\*([^*\s](?:[^*\n]*[^*\s])?)\*(?![\w*])/g, '$1<em>$2</em>')
    .replace(/(^|\W)_([^_\n]+)_(?!\w)/g, '$1<em>$2</em>')
    .replace(/~~([^~\n]+)~~/g, '<del>$1</del>');
  // A slot may hold earlier ones (code in a link's text): each only lower numbers, so this ends.
  const restore = (t) => t.replace(/\u0000(\d+)\u0000/g, (_, i) => restore(slots[i]));
  return restore(s);
}

const FENCE = /^\s*(```|~~~)/;
const isMathBlock = (line) => {
  const t = line.trim();
  if (t.startsWith('$$')) {
    const rest = t.slice(2);
    return !rest.includes('$$') || (rest.endsWith('$$') && rest.indexOf('$$') === rest.length - 2 && rest.length > 2);
  }
  if (t.startsWith('\\[')) {
    const rest = t.slice(2);
    return !rest.includes('\\]') || (rest.endsWith('\\]') && rest.indexOf('\\]') === rest.length - 2 && rest.length > 2);
  }
  return false;
};
const ITEM = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/;
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
const TABLE_SEP = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
const indent = (l) => l.match(/^\s*/)[0].length;
const isTable = (lines, i) => lines[i].includes('|') && i + 1 < lines.length && TABLE_SEP.test(lines[i + 1]);
const startsBlock = (lines, i) =>
  FENCE.test(lines[i]) || isMathBlock(lines[i]) || /^#{1,6}\s/.test(lines[i]) || lines[i].startsWith('>') ||
  ITEM.test(lines[i]) || RULE.test(lines[i]) || isTable(lines, i);

// Strip up to [max] leading whitespace characters without compiling a RegExp per line.
function stripIndent(l, max) {
  let k = 0;
  while (k < max && k < l.length) {
    const c = l.charCodeAt(k);
    if (c === 32 || c === 9) k++;
    else break;
  }
  return k ? l.slice(k) : l;
}

function cells(row) {
  return row.trim().replace(/^\|/, '').replace(/\|$/, '').split(/(?<!\\)\|/).map((c) => inline(c.trim()));
}

function list(lines, i) {
  const first = i;
  const base = indent(lines[i]);
  const ordered = (l) => /^\s*\d/.test(l);
  const tag = ordered(lines[i]) ? 'ol' : 'ul';
  const sameList = (l) => ITEM.test(l) && indent(l) === base && ordered(l) === (tag === 'ol');
  const items = [];
  while (i < lines.length) {
    const l = lines[i];
    const m = l.match(ITEM);
    if (m && m[1].length === base) {
      if (!sameList(l)) break;
      items.push([m[3]]);
    } else if (!l.trim()) {
      const next = lines[i + 1];
      if (next === undefined || !(indent(next) > base || sameList(next))) break;
    } else if (indent(l) > base && items.length) {
      items[items.length - 1].push(stripIndent(l, base + 4));
    } else {
      break;
    }
    i++;
  }
  const lis = items.map(([first, ...rest]) => `<li>${inline(first)}${rest.length ? md(rest.join('\n')) : ''}</li>`);
  // A list that goes on after a code block keeps its numbers (2. after 1.).
  const start = tag === 'ol' ? parseInt(lines[first].trim(), 10) : 1;
  return [`<${tag}${start > 1 ? ` start="${start}"` : ''}>${lis.join('')}</${tag}>`, i];
}

// Top-level blocks with their character end offsets in normalized `src`, so streaming replies can freeze completed blocks.
export function mdBlocks(src) {
  const norm = src.replace(/\r\n?/g, '\n');
  const lines = norm.split('\n');
  const ends = new Int32Array(lines.length);
  let pos = 0;
  for (let k = 0; k < lines.length; k++) {
    pos += lines[k].length;
    ends[k] = pos;
    pos += 1;
  }
  const blocks = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    let m;
    if (!line.trim()) {
      i++;
    } else if ((m = line.match(FENCE))) {
      const body = [];
      for (i++; i < lines.length && !lines[i].trim().startsWith(m[1]); i++) body.push(lines[i]);
      const lastLine = Math.min(i, lines.length - 1);
      i++;
      blocks.push({ html: `<pre><code>${esc(body.join('\n'))}</code></pre>`, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if (isMathBlock(line)) {
      const t = line.trim();
      const close = t.startsWith('$$') ? '$$' : '\\]';
      const rest = t.slice(2).trim();
      if (rest.endsWith(close) && rest.length > close.length) {
        const lastLine = i;
        i++;
        blocks.push({
          html: `<div class="math">${renderMath(rest.slice(0, -close.length), true)}</div>`,
          endChar: ends[lastLine] + (i < lines.length ? 1 : 0),
          isList: false,
        });
      } else {
        const body = rest ? [rest] : [];
        for (i++; i < lines.length; i++) {
          const cur = lines[i].trim();
          if (cur.endsWith(close)) {
            const head = cur.slice(0, -close.length).trim();
            if (head) body.push(head);
            i++;
            break;
          }
          body.push(lines[i]);
        }
        const lastLine = Math.min(i - 1, lines.length - 1);
        blocks.push({
          html: `<div class="math">${renderMath(body.join('\n'), true)}</div>`,
          endChar: ends[lastLine] + (i < lines.length ? 1 : 0),
          isList: false,
        });
      }
    } else if ((m = line.match(/^(#{1,6})\s+(.*)$/))) {
      const level = Math.min(m[1].length + 2, 6);
      const lastLine = i;
      i++;
      blocks.push({ html: `<h${level}>${inline(m[2])}</h${level}>`, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if (RULE.test(line)) {
      const lastLine = i;
      i++;
      blocks.push({ html: '<hr>', endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if (line.startsWith('>')) {
      const body = [];
      while (i < lines.length && lines[i].startsWith('>')) body.push(lines[i++].replace(/^>\s?/, ''));
      const lastLine = i - 1;
      blocks.push({ html: `<blockquote>${md(body.join('\n'))}</blockquote>`, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    } else if (isTable(lines, i)) {
      const head = cells(lines[i]);
      const rows = [];
      for (i += 2; i < lines.length && lines[i].includes('|') && lines[i].trim(); i++) rows.push(cells(lines[i]));
      const lastLine = i - 1;
      const tr = (cs, t) => `<tr>${cs.map((c) => `<${t}>${c}</${t}>`).join('')}</tr>`;
      blocks.push({
        html: `<div class="table"><table><thead>${tr(head, 'th')}</thead><tbody>${rows.map((r) => tr(r, 'td')).join('')}</tbody></table></div>`,
        endChar: ends[lastLine] + (i < lines.length ? 1 : 0),
        isList: false,
      });
    } else if (ITEM.test(line)) {
      const [html, next] = list(lines, i);
      i = next;
      const lastLine = i - 1;
      blocks.push({ html, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: true });
    } else {
      const para = [line];
      for (i++; i < lines.length && lines[i].trim() && !startsBlock(lines, i); i++) para.push(lines[i]);
      const lastLine = i - 1;
      blocks.push({ html: `<p>${para.map(inline).join('<br>')}</p>`, endChar: ends[lastLine] + (i < lines.length ? 1 : 0), isList: false });
    }
  }
  return { norm, blocks };
}

export const mdInline = inline;

export function md(src) {
  const { blocks } = mdBlocks(src);
  let out = '';
  for (let i = 0; i < blocks.length; i++) out += blocks[i].html;
  return out;
}
