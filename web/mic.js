// Dictation in the composer: tap the mic, talk, tap the square; the text lands at the cursor.
// When /api/asr/ws is available, audio streams live and words appear as you talk; else phrases.js uses POST /api/asr.
import { $, h, svg, ICON } from './dom.js';
import { post, say, toLogin, getJSON, openSocket } from './core.js';
import { snack } from './ui.js';
import { Phrases } from './phrases.js';
import { Down, FRAME, toPcm16 } from './pcm.js';

const input = $('input'), field = input.closest('.field'), mic = $('mic'), drop = $('mic-drop');
const level = $('mic-level'), time = $('mic-time'), live = $('mic-live');
const BARS = 24, MAX_MS = 600000, IDLE_MS = 60000, SLOW_MS = 6000, PRE_FRAMES_MAX = 250;
let rec = null, busy = false, starting = false, dictated = '', canStream = false, asrMode = 'transcribe';

for (let i = 0; i < BARS; i++) level.append(h('i'));
mic.append(svg(ICON.mic, 22), h('span', { class: 'square' }), h('span', { class: 'loader small bare' }, h('i')));
drop.append(svg(ICON.close, 20));

function show(mode) {
  const recording = mode === 'rec';
  field.classList.toggle('rec', recording);
  $('attach').hidden = recording;
  input.hidden = recording;
  drop.hidden = level.hidden = time.hidden = !recording;
  if (!recording) live.hidden = true;
  mic.classList.toggle('on', recording);
  mic.classList.toggle('busy', mode === 'busy');
  mic.disabled = mode === 'busy';
  mic.setAttribute('aria-label', recording ? 'Stop and transcribe' : mode === 'busy' ? 'Transcribing' : 'Dictate');
  if (!recording) input.dispatchEvent(new Event('input'));
}

function paint(s) {
  const v = input.value;
  const waiting = [...s.slots].some(([seq, slot]) => seq >= s.next && !slot.cancelled) || (!!s.ws && !s.wsReady);
  const mark = h('span', { class: 'wait' }, waiting ? [h('i'), h('i'), h('i')] : null);
  const fresh = h('span', { class: 'new' }, v.slice(s.fresh, s.at));
  const parts = [v.slice(0, s.fresh), fresh];
  if (s.partial) {
    const before = v.slice(0, s.at);
    const lead = before && !/\s$/.test(before) ? ' ' : '';
    parts.push(h('span', { class: 'new' }, lead + s.partial));
  }
  parts.push(mark, v.slice(s.at));
  live.replaceChildren(...parts);
  live.hidden = !v && !s.partial && !waiting;
  live.scrollTop = Math.max(0, mark.offsetTop + mark.offsetHeight + 8 - live.clientHeight);
}

function openStream(s) {
  const ws = openSocket('api/asr/ws', {
    onOpen: () => {
      if (s.dropped || s.ws !== ws) return;
      const draft = input.value.slice(0, s.at).slice(-2000);
      ws.send(JSON.stringify({ type: 'start', client: 'web', chat: 'seimei', screen: 'chat', draft }));
    },
    onMessage: (e) => {
      if (s.dropped || s.ws !== ws || typeof e.data !== 'string') return;
      let m;
      try { m = JSON.parse(e.data); } catch { return; }
      if (m.type === 'ready') {
        s.wsReady = true;
        s.rawFrames = [];
        for (const b of s.wsBuf) if (ws.readyState === WebSocket.OPEN) ws.send(b);
        s.wsBuf = [];
        if (s.ending && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ type: 'end' }));
        if (s.recording) paint(s);
      } else if (m.type === 'partial') {
        s.partial = (m.text || '').trim();
        s.heard = performance.now();
        if (s.recording) paint(s);
      } else if (m.type === 'final') {
        s.partial = '';
        s.heard = performance.now();
        const text = (m.text || '').trim();
        if (text) insert(text, s);
        if (s.recording) paint(s);
      } else if (m.type === 'done') finishStream(s);
      else if (m.type === 'error') {
        if (!s.wsReady) fallbackToPhrases(s);
        else { snack(m.text || "Couldn't transcribe"); finishStream(s); }
      }
    },
    onError: () => { if (!s.dropped && s.ws === ws && !s.wsReady) fallbackToPhrases(s); },
    onClose: (e) => {
      if (s.dropped || s.ws !== ws) return;
      if (!s.wsReady) {
        if (e.code === 1006) getJSON('api/asr');
        fallbackToPhrases(s);
      } else if (s.ending) finishStream(s);
    },
  });
  s.ws = ws;
}

function fallbackToPhrases(s) {
  if (!s.ws) return;
  const ws = s.ws;
  s.ws = null;
  s.wsReady = false;
  s.wsBuf = [];
  try { ws.close(); } catch {}
  if (s.dropped) return;
  s.cut = new Phrases({ send: (seq, frames) => send(s, seq, frames), cancel: (seq) => cancel(s, seq) });
  for (const f of s.rawFrames) s.cut.push(f);
  s.rawFrames = [];
  if (s.ending) {
    s.ending = false;
    clearTimeout(s.endTimer);
    s.cut.end();
    flush(s);
  } else if (s.recording) paint(s);
}

function finishStream(s) {
  if (s.streamFinished || s.dropped) return;
  s.streamFinished = true;
  clearTimeout(s.endTimer);
  if (s.ws) { try { s.ws.close(); } catch {} s.ws = null; }
  if (s.partial) { const t = s.partial; s.partial = ''; insert(t, s); }
  dictated = `${dictated} ${s.said}`.trim();
  busy = false;
  show('idle');
  if (s.said && document.activeElement !== input) {
    input.focus();
    input.setSelectionRange(s.at, s.at);
  }
}

async function start() {
  if (busy || rec || starting) return;
  starting = true;
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true,
      noiseSuppression: true } });
  } catch {
    snack('Allow the microphone to dictate');
    starting = false;
    return;
  }
  let ctx = null;
  try {
    ctx = new AudioContext();
    const src = ctx.createMediaStreamSource(stream);
    const an = ctx.createAnalyser();
    an.fftSize = 1024;
    src.connect(an);
    const proc = ctx.createScriptProcessor(2048, 1, 1);
    src.connect(proc);
    proc.connect(ctx.destination);
    const s = {
      stream, ctx, an, anBuf: new Float32Array(an.fftSize), proc, t0: performance.now(), heard: performance.now(),
        levels: Array(BARS).fill(0), lastSec: -1,
      rate: ctx.sampleRate, per: Math.round(ctx.sampleRate / 50), carry: new Float32Array(0),
      down: new Down(ctx.sampleRate), pcmCarry: new Float32Array(0),
      voiceNote: asrMode === 'voice_note', chunks: [],
      ws: null, wsReady: false, wsBuf: [], rawFrames: [], partial: '', ending: false, streamFinished: false, endTimer:
        0,
      recording: true, slots: new Map(), next: 0, failed: [], cut: null,
      at: input.selectionEnd ?? input.value.length, draft: input.value, said: '',
    };
    s.fresh = s.at;
    if (!s.voiceNote) {
      if (canStream) openStream(s);
      else s.cut = new Phrases({ send: (seq, frames) => send(s, seq, frames), cancel: (seq) => cancel(s, seq) });
    }
    proc.onaudioprocess = (e) => frames(s, e.inputBuffer.getChannelData(0));
    rec = s;
    s.cap = setTimeout(() => finish(true), MAX_MS);
    show('rec');
    paint(s);
    tick();
  } catch {
    stream.getTracks().forEach((t) => t.stop());
    ctx?.close().catch(() => {});
  } finally { starting = false; }
}

function frames(s, x) {
  if (rec !== s) return;
  if (s.voiceNote) { s.chunks.push(new Float32Array(x)); return; }
  if (s.ws) {
    if (!s.wsReady) {
      const buf = new Float32Array(s.carry.length + x.length);
      buf.set(s.carry);
      buf.set(x, s.carry.length);
      let i = 0;
      for (; i + s.per <= buf.length; i += s.per) if (s.rawFrames.length < PRE_FRAMES_MAX) s.rawFrames.push(buf.slice(i,
        i + s.per));
      s.carry = buf.slice(i);
    }
    const down = s.down.push(x);
    const pbuf = new Float32Array(s.pcmCarry.length + down.length);
    pbuf.set(s.pcmCarry);
    pbuf.set(down, s.pcmCarry.length);
    let j = 0;
    for (; j + FRAME <= pbuf.length; j += FRAME) {
      const chunk = toPcm16(pbuf.subarray(j, j + FRAME)).buffer;
      if (s.wsReady && s.ws.readyState === WebSocket.OPEN) s.ws.send(chunk);
      else if (s.wsBuf.length < PRE_FRAMES_MAX) s.wsBuf.push(chunk);
    }
    s.pcmCarry = pbuf.slice(j);
    if (performance.now() - s.heard > IDLE_MS) finish(true);
    return;
  }
  const buf = new Float32Array(s.carry.length + x.length);
  buf.set(s.carry);
  buf.set(x, s.carry.length);
  let i = 0;
  for (; i + s.per <= buf.length; i += s.per) s.cut.push(buf.slice(i, i + s.per));
  s.carry = buf.slice(i);
  const now = performance.now();
  if (s.cut.phrase) s.heard = now;
  else if (now - s.heard > IDLE_MS) finish(true);
}

function tick() {
  if (!rec) return;
  if (document.hidden) { setTimeout(tick, 500); return; }
  const buf = rec.anBuf;
  rec.an.getFloatTimeDomainData(buf);
  let sum = 0;
  for (let i = 0; i < buf.length; i++) sum += buf[i] * buf[i];
  const rms = Math.sqrt(sum / buf.length);
  rec.levels.shift();
  rec.levels.push(Math.min(1, Math.max(0, (20 * Math.log10(rms + 1e-9) + 60) / 50)));
  for (let i = 0; i < BARS; i++) level.children[i].style.transform = `scaleY(${(4 + 26 * rec.levels[i]) / 30})`;
  const sec = Math.floor((performance.now() - rec.t0) / 1000);
  if (sec !== rec.lastSec) {
    rec.lastSec = sec;
    time.textContent = `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, '0')}`;
  }
  setTimeout(tick, 80);
}

async function finish(keep) {
  const s = rec;
  if (!s) return;
  rec = null;
  clearTimeout(s.cap);
  s.proc.onaudioprocess = null;
  s.proc.disconnect();
  s.stream.getTracks().forEach((t) => t.stop());
  s.ctx.close();
  s.recording = false;
  if (!keep) {
    s.dropped = true;
    clearTimeout(s.endTimer);
    if (s.ws) {
      if (s.ws.readyState === WebSocket.OPEN) s.ws.send(JSON.stringify({ type: 'drop' }));
      try { s.ws.close(); } catch {}
      s.ws = null;
    }
    s.chunks = [];
    s.slots.clear();
    s.failed = [];
    s.partial = '';
    if (input.value === s.value) input.value = s.draft;
    return show('idle');
  }
  if (s.voiceNote) {
    const chunks = s.chunks;
    s.chunks = [];
    const total = chunks.reduce((n, c) => n + c.length, 0);
    if (total < Math.round(s.rate * 0.2)) return show('idle');
    busy = true;
    show('busy');
    try {
      const pcm = new Float32Array(total);
      let off = 0;
      for (const c of chunks) { pcm.set(c, off); off += c.length; }
      const wav = await toWav(pcm, s.rate);
      window.dispatchEvent(new CustomEvent('seimei:voice-note', { detail: new File([wav], 'voice-note.wav', { type:
        'audio/wav' }) }));
    } catch { snack("Couldn't encode the voice note"); }
    finally { busy = false; show('idle'); }
    return;
  }
  busy = true;
  show('busy');
  if (s.ws) {
    s.ending = true;
    if (s.wsReady && s.ws.readyState === WebSocket.OPEN) s.ws.send(JSON.stringify({ type: 'end' }));
    s.endTimer = setTimeout(() => finishStream(s), 3000);
    return;
  }
  s.cut.end();
  flush(s);
}

function send(s, seq, frames) {
  const slot = { done: false, cancelled: false, shown: false, text: '', wav: null };
  s.slots.set(seq, slot);
  if (s.recording) paint(s);
  let pcm = new Float32Array(frames.length * s.per);
  frames.forEach((f, i) => pcm.set(f, i * s.per));
  frames = null;
  (async () => {
    try {
      const wav = await toWav(pcm, s.rate);
      pcm = null;
      if (s.dropped || slot.cancelled) return;
      slot.wav = wav;
      slot.text = await ask(wav, s);
      slot.wav = null;
    } catch { pcm = null; slot.failed = true; }
    slot.done = true;
    flush(s);
  })();
}

function cancel(s, seq) {
  const slot = s.slots.get(seq);
  if (!slot || slot.shown) return false;
  slot.cancelled = true;
  slot.wav = null;
  if (s.recording) paint(s);
  return true;
}

function flush(s) {
  if (s.dropped) return;
  while (s.slots.has(s.next)) {
    const slot = s.slots.get(s.next);
    if (!slot.cancelled) {
      if (!slot.done) return;
      slot.shown = true;
      if (slot.failed) s.failed.push(slot.wav);
      else if (slot.text) insert(slot.text, s);
    }
    slot.wav = null;
    s.slots.delete(s.next);
    s.next++;
  }
  if (s.recording) return paint(s);
  if (s.next < s.cut.seq) return;
  dictated = `${dictated} ${s.said}`.trim();
  busy = false;
  show('idle');
  if (s.said && document.activeElement !== input) {
    input.focus();
    input.setSelectionRange(s.at, s.at);
  }
  const lost = s.failed.filter(Boolean);
  if (lost.length) snack(lost.length > 1 ? `Couldn't transcribe ${lost.length} phrases` : "Couldn't transcribe", {
    label: 'Retry', run: () => retry(lost) });
  else if (s.failed.length) snack("Couldn't read the recording");
}

async function retry(wavs) {
  if (busy || rec) return;
  busy = true;
  show('busy');
  const s = { at: input.selectionEnd ?? input.value.length };
  const lost = [];
  for (const w of wavs) {
    try {
      const text = await ask(w, s);
      if (text) { insert(text, s); dictated = `${dictated} ${text}`.trim(); }
    } catch { lost.push(w); }
  }
  busy = false;
  show('idle');
  if (lost.length) snack("Couldn't transcribe", { label: 'Retry', run: () => retry(lost) });
}

async function toWav(samples, rate) {
  const buf = new AudioBuffer({ length: samples.length, numberOfChannels: 1, sampleRate: rate });
  buf.copyToChannel(samples, 0);
  const n = Math.ceil(buf.duration * 16000);
  const off = new OfflineAudioContext(1, n, 16000);
  const src = off.createBufferSource();
  src.buffer = buf;
  src.connect(off.destination);
  src.start();
  const pcm = (await off.startRendering()).getChannelData(0);
  const v = new DataView(new ArrayBuffer(44 + n * 2));
  const str = (at, t) => [...t].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
  str(0, 'RIFF'); v.setUint32(4, 36 + n * 2, true); str(8, 'WAVE');
  str(12, 'fmt '); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, 16000, true); v.setUint32(28, 32000, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
  str(36, 'data'); v.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) v.setInt16(44 + i * 2, Math.max(-1, Math.min(1, pcm[i])) * 32767, true);
  return v.buffer;
}

async function ask(wav, s) {
  const draft = input.value.slice(0, s.at).slice(-2000);
  const hint = { client: 'web', chat: 'seimei', screen: 'chat', draft };
  const hdr = JSON.stringify(hint).replace(/[\u0080-\uffff]/g, (c) =>
    `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
  const go = async () => {
    const r = await fetch('api/asr', { method: 'POST', headers: { 'Content-Type': 'audio/wav', 'X-Seimei-Asr': hdr },
      body: wav });
    if (r.status === 401) toLogin();
    if (!r.ok) throw new Error(`${r.status}`);
    return ((await r.json()).text || '').trim();
  };
  const first = go();
  const late = new Promise((ok) => { setTimeout(ok, SLOW_MS, null); });
  const r = await Promise.race([first.then((text) => ({ text }), () => ({ failed: true })), late]);
  if (r?.text !== undefined) return r.text;
  return r ? go() : Promise.any([first, go()]);
}

function insert(text, s) {
  const at = Math.min(s.at, input.value.length);
  const before = input.value.slice(0, at), after = input.value.slice(at);
  const lead = before && !/\s$/.test(before) ? ' ' : '', trail = after && !/^\s/.test(after) ? ' ' : '';
  input.value = before + lead + text + trail + after;
  s.fresh = at + lead.length;
  s.at = s.fresh + text.length;
  s.said = `${s.said || ''} ${text}`.trim();
  s.value = input.value;
  say(`Dictated: ${text}`);
  if (s.recording) return input.dispatchEvent(new Event('input'));
  input.focus();
  input.setSelectionRange(s.at, s.at);
  input.dispatchEvent(new Event('input'));
  field.classList.add('fresh');
  clearTimeout(insert.fade);
  insert.fade = setTimeout(() => field.classList.remove('fresh'), 2000);
}

export function sentDictated(text) {
  if (!dictated) return;
  const said = dictated;
  dictated = '';
  if (said !== text.trim()) post('api/asr/edit', { dictated: said, sent: text }).catch(() => {});
}

mic.addEventListener('click', () => (rec ? finish(true) : start()));
drop.addEventListener('click', () => finish(false));

if (window.isSecureContext && navigator.mediaDevices?.getUserMedia && window.AudioContext) {
  getJSON('api/asr').then((j) => {
    mic.hidden = !j?.enabled;
    canStream = !!j?.streaming;
    asrMode = j?.mode || 'transcribe';
  });
}
