// Voice calls (docs/voice.md): hands-free PCM16 call over /api/voice/ws using Web Audio with client-side barge-in.
import { $, S, brand, el, snack, say, toLogin } from './util.js';
import { render } from './chat.js';
import { sheetForm, closeSheet } from './sheet.js';
import { Down, Barge, BARGE, RATE, FRAME, toPcm16, fromPcm16, level } from './pcm.js';
import { frameDb } from './phrases.js';

const bar = $('callbar'), pill = $('call-pill'), who = $('call-who'), lvl = $('call-level'), time = $('call-time');
const speedBtn = $('call-speed'), mute = $('call-mute'), end = $('call-end');
const BARS = 26, LEAD = 0.06, ECHO_S = 0.3, STATS_MS = 10000;
const ECHO_KEY = 'seimei.voiceEcho', SPEED_KEY = 'seimei.voiceSpeed';
const SPEEDS = [0.9, 1, 1.1, 1.2, 1.3];
const LABEL = { connecting: 'Connecting…', listening: 'Listening', speaking: 'Speaking', reconnecting: 'Reconnecting…' };
const RECONNECT_MS = [500, 1000, 2000, 4000, 4000];
let call = null, starting = false, tickTimer = 0;

for (let i = 0; i < BARS; i++) lvl.append(document.createElement('i'));

function voiceWsUrl(c, resume) {
  const url = new URL('api/voice/ws', location.href);
  const sp = speed();
  if (sp) url.searchParams.set('speed', String(sp));
  url.searchParams.set(resume ? 'resume' : 'call', c.id);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  return url;
}

function attachSocket(c, resume = false) {
  const ws = new WebSocket(voiceWsUrl(c, resume));
  ws.binaryType = 'arraybuffer';
  c.ws = ws;
  ws.onopen = () => {
    if (call !== c || c.ws !== ws) return;
    c.wasOpen = true;
    c.retries = 0;
    if (resume && c.muted) send(c, { type: 'mute', muted: true });
  };
  ws.onmessage = (m) => {
    if (call !== c || c.ws !== ws) return;
    if (typeof m.data === 'string') return message(c, JSON.parse(m.data));
    c.got++;
    play(c, m.data);
  };
  ws.onclose = (e) => {
    if (call !== c || c.ws !== ws) return;
    if (e.code === 1006 && !c.wasOpen) {
      fetch('api/voice').then((r) => { if (r.status === 401) toLogin(); }).catch(() => {});
      return hangUp("Couldn't start the call");
    }
    if (c.wasOpen && e.code !== 1000 && c.retries < RECONNECT_MS.length) {
      const wait = RECONNECT_MS[c.retries++];
      c.state = 'reconnecting';
      label(c);
      clearTimeout(c.retryTimer);
      c.retryTimer = setTimeout(() => {
        c.retryTimer = 0;
        if (call === c) attachSocket(c, true);
      }, wait);
      return;
    }
    hangUp(c.wasOpen ? '' : "Couldn't start the call");
  };
}

function show(on) {
  $('composer').hidden = on;
  bar.hidden = !on;
  S.onCall = on;
  render();
}

async function start() {
  if (call || starting) return;
  starting = true;
  try {
    const ctx = new AudioContext();
    ctx.resume().catch(() => {});
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    } catch {
      ctx.close();
      snack('Allow the microphone to talk');
      return;
    }
    showSpeed();
    const src = ctx.createMediaStreamSource(stream);
    const proc = ctx.createScriptProcessor(1024, 1, 1);
    const out = ctx.createGain();
    out.connect(ctx.destination);
    const c = {
      id: `${Math.random().toString(36).slice(2, 10)}${Date.now().toString(36)}`,
      got: 0, ctx, stream, ws: null, wasOpen: false, retries: 0, retryTimer: 0, src, proc, out,
      t0: performance.now(), down: new Down(ctx.sampleRate), barge: new Barge(BARGE, learned()),
      pending: new Float32Array(0), sources: new Set(), until: 0, muted: false, state: 'connecting',
      levels: Array(BARS).fill(0), mic: 0, heard: 0, lock: null, lastSec: -1,
      played: [], stats: { played: 0, chunks: 0, barges: 0, cut: 0, flushes: 0 }, resuming: false,
    };
    ctx.onstatechange = () => {
      if (call !== c || ctx.state === 'running' || c.resuming) return;
      c.resuming = true;
      document.addEventListener('pointerdown', () => {
        c.resuming = false;
        if (call === c) ctx.resume().catch(() => {});
      }, { once: true });
    };
    call = c;
    attachSocket(c, false);
    src.connect(proc);
    proc.connect(ctx.destination);
    proc.onaudioprocess = (e) => up(c, e.inputBuffer.getChannelData(0));
    navigator.wakeLock?.request('screen').then((l) => {
      if (call === c) c.lock = l;
      else l.release().catch(() => {});
    }).catch(() => {});
    mute.classList.remove('on');
    show(true);
    label(c);
    tick();
  } finally {
    starting = false;
  }
}

const upFrame = (c, pcm) => {
  if (c.ws?.readyState === WebSocket.OPEN) c.ws.send(pcm.buffer);
};

function up(c, x) {
  if (call !== c) return;
  const s = c.down.push(x);
  const buf = new Float32Array(c.pending.length + s.length);
  buf.set(c.pending);
  buf.set(s, c.pending.length);
  let i = 0;
  for (; i + FRAME <= buf.length; i += FRAME) {
    const f = buf.subarray(i, i + FRAME);
    if (c.muted) f.fill(0);
    else if (c.barge.push(f, playLevel(c))) {
      c.stats.barges++;
      cut(c);
      send(c, { type: 'barge' });
    }
    c.mic = c.muted ? 0 : level(f);
    upFrame(c, toPcm16(f));
  }
  c.pending = buf.slice(i);
}

function send(c, msg) {
  if (c.ws?.readyState === WebSocket.OPEN) c.ws.send(JSON.stringify(msg));
}

function play(c, data) {
  const f = fromPcm16(data);
  if (!f.length) return;
  const buf = c.ctx.createBuffer(1, f.length, RATE);
  buf.copyToChannel(f, 0);
  const node = c.ctx.createBufferSource();
  node.buffer = buf;
  node.connect(c.out);
  const at = Math.max(c.ctx.currentTime + (c.until > c.ctx.currentTime ? 0 : LEAD), c.until);
  node.start(at);
  c.until = at + buf.duration;
  c.heard = level(f);
  c.played.push([at, c.until, frameDb(f)]);
  prunePlayed(c);
  c.stats.played += buf.duration;
  c.stats.chunks++;
  c.sources.add(node);
  node.onended = () => c.sources.delete(node);
}

function prunePlayed(c) {
  const cutAt = c.ctx.currentTime - ECHO_S;
  while (c.played.length && c.played[0][1] < cutAt) c.played.shift();
}

function playLevel(c) {
  prunePlayed(c);
  const now = c.ctx.currentTime;
  let db = null;
  for (const [a, , d] of c.played) if (a <= now) db = Math.max(db ?? -Infinity, d);
  return db;
}

function learned() {
  try {
    const v = localStorage.getItem(ECHO_KEY);
    if (v !== null && Number.isFinite(Number(v))) return Math.min(BARGE.echoStart, Number(v) + 3);
  } catch {}
  return BARGE.echoStart;
}

function stats(c) {
  const t = c.stream.getAudioTracks()[0]?.getSettings() || {};
  send(c, {
    type: 'stats', context: c.ctx.state, rate: c.ctx.sampleRate, base_latency: c.ctx.baseLatency, output_latency: c.ctx.outputLatency,
    ...c.stats, echo: Math.round(c.barge.echo * 10) / 10, muted: c.muted, got: c.got, path: 'page',
    out_state: c.ctx.state, out_time: Math.round(c.ctx.currentTime * 10) / 10, agent: navigator.userAgent,
    mic: { echo_cancellation: t.echoCancellation, noise_suppression: t.noiseSuppression, auto_gain: t.autoGainControl, rate: t.sampleRate },
  });
}

function cut(c) {
  c.stats.cut += Math.max(0, c.until - c.ctx.currentTime);
  for (const n of c.sources) {
    try { n.stop(); } catch {}
  }
  c.sources.clear();
  c.until = 0;
}

function message(c, m) {
  if (m.type === 'state') {
    c.state = m.state;
    label(c);
    if (m.state === 'ended') hangUp('');
  } else if (m.type === 'mute') {
    setMute(c, m.muted === true);
  } else if (m.type === 'flush') {
    c.stats.flushes++;
    cut(c);
  } else if (m.type === 'error') {
    snack(m.text);
  }
}

function label(c) {
  const talking = !c.muted && c.barge.talking();
  const playing = c.ctx.currentTime < c.until;
  who.textContent = c.muted ? 'Muted' : LABEL[c.state] || '';
  pill.classList.toggle('me', talking);
  pill.classList.toggle('them', playing && !talking);
}

function tick() {
  tickTimer = 0;
  const c = call;
  if (!c) return;
  const now = performance.now();
  if (now - (c.statsAt || c.t0) > STATS_MS) {
    c.statsAt = now;
    stats(c);
  }
  if (document.hidden) {
    tickTimer = setTimeout(tick, 1000);
    return;
  }
  const playing = c.ctx.currentTime < c.until;
  c.levels.shift();
  c.levels.push(c.muted ? 0 : playing && !c.barge.talking() ? c.heard : c.mic);
  for (let i = 0; i < BARS; i++) {
    lvl.children[i].style.transform = `scaleY(${(4 + 24 * c.levels[i]) / 28})`;
  }
  const sec = Math.floor((now - c.t0) / 1000);
  if (sec !== c.lastSec) {
    c.lastSec = sec;
    time.textContent = `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, '0')}`;
  }
  label(c);
  tickTimer = setTimeout(tick, 80);
}

document.addEventListener('visibilitychange', () => {
  if (!document.hidden && call) {
    clearTimeout(tickTimer);
    tick();
  }
});

function hangUp(why) {
  const c = call;
  if (!c) return;
  call = null;
  clearTimeout(c.retryTimer);
  c.retryTimer = 0;
  clearTimeout(tickTimer);
  tickTimer = 0;
  stats(c);
  try { localStorage.setItem(ECHO_KEY, String(c.barge.echo)); } catch {}
  send(c, { type: 'end' });
  c.ws?.close();
  c.proc.onaudioprocess = null;
  c.proc.disconnect();
  c.src.disconnect();
  c.stream.getTracks().forEach((t) => t.stop());
  cut(c);
  c.ctx.close();
  c.played = [];
  c.lock?.release().catch(() => {});
  show(false);
  if (why) snack(why);
  say('Call ended');
}

function confirmCall() {
  if (call) return;
  sheetForm({
    view: 'call-confirm',
    title: 'Start voice call?',
    parts: [el('p', 'usage-note', `Connects your microphone for a live voice conversation with ${brand()}.`)],
    okLabel: 'Start call',
    onOk: async () => {
      closeSheet();
      start();
    },
  });
}

$('talk').addEventListener('click', confirmCall);
end.addEventListener('click', () => hangUp(''));

function speed() {
  try {
    const v = Number(localStorage.getItem(SPEED_KEY));
    return SPEEDS.includes(v) ? v : null;
  } catch {
    return null;
  }
}

const times = (v) => `${v.toFixed(1)}×`;

function showSpeed() {
  const v = speed() ?? 1;
  speedBtn.textContent = times(v);
  speedBtn.setAttribute('aria-label', `Speed ${times(v)}`);
}

speedBtn.addEventListener('click', () => {
  const v = SPEEDS[(SPEEDS.indexOf(speed() ?? 1) + 1) % SPEEDS.length];
  try { localStorage.setItem(SPEED_KEY, String(v)); } catch {}
  showSpeed();
  if (call) send(call, { type: 'speed', speed: v });
});
showSpeed();

function setMute(c, on) {
  c.muted = on;
  mute.classList.toggle('on', on);
  mute.setAttribute('aria-label', on ? 'Unmute' : 'Mute');
  label(c);
}

mute.addEventListener('click', () => {
  if (!call) return;
  setMute(call, !call.muted);
  send(call, { type: 'mute', muted: call.muted });
});

if (window.isSecureContext && navigator.mediaDevices?.getUserMedia && window.AudioContext) {
  fetch('api/voice').then((r) => (r.ok ? r.json() : {})).then((j) => {
    S.voice = !!j.enabled;
    render();
  }).catch(() => {});
}
