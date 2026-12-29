// Voice calls (docs/voice.md): the voice button in an empty composer starts a hands-free call with the voice partner over /api/voice/ws.
// The microphone goes up as 16 kHz PCM16 without pause, silence included; the partner's audio comes down and plays at once.
// The page cuts the partner off itself when the user talks over it, well before the partner's own detection does.
import { $, S, brand, el, snack, say, toLogin } from './util.js';
import { render } from './chat.js';
import { sheetForm, closeSheet } from './sheet.js';
import { Down, Barge, BARGE, RATE, FRAME, toPcm16, fromPcm16, level } from './pcm.js';
import { frameDb } from './phrases.js';
import { Stream, streamable } from './stream.js';

const bar = $('callbar'), pill = $('call-pill'), who = $('call-who'), lvl = $('call-level'), time = $('call-time');
const speedBtn = $('call-speed');
const mute = $('call-mute'), end = $('call-end');
const BARS = 26;
// What the speaker has queued starts this far ahead, so a late chunk does not leave a gap.
const LEAD = 0.06;
// What played this long ago can still come back through the microphone: the output's latency plus the room.
const ECHO_S = 0.3;
// The echo learned on this phone, kept between calls (pcm.js Barge).
const ECHO_KEY = 'seimei.voiceEcho';
// The page's own numbers go to the server log this often, and at hang-up.
const STATS_MS = 10000;
// The stream plays outside the browser's audio graph, so its echo canceller never sees it and the partner hears itself.
// There the microphone goes up as silence while the partner plays, and this long after, unless the page hears the user over it.
const GATE_TAIL = 0.3;
// On such a barge the partner gets the microphone's last this many frames too (300 ms): the words that set it off.
const GATE_KEEP = 15;
// How fast the voice talks, kept on this device and sent as audio_speed; a change mid-call goes up too.
const SPEED_KEY = 'seimei.voiceSpeed';
const SPEEDS = [0.9, 1, 1.1, 1.2, 1.3];
// The stream must have started playing by then, or the call falls back to Web Audio.
const STREAM_CHECK_MS = 2000;
const LABEL = { connecting: 'Connecting…', listening: 'Listening', speaking: 'Speaking', reconnecting: 'Reconnecting…' };
const RECONNECT_MS = [500, 1000, 2000, 4000, 4000];
const SILENCE_FRAME = new Int16Array(FRAME);
let call = null;
let starting = false;
let tickTimer = 0;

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
      // A refused upgrade: the login may be gone.
      fetch('api/voice').then((r) => { if (r.status === 401) toLogin(); }).catch(() => {});
      return hangUp("Couldn't start the call");
    }
    // Keep audio alive across brief signal drops and resume the server call within its grace window.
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

for (let i = 0; i < BARS; i++) lvl.append(document.createElement('i'));

function show(on) {
  $('composer').hidden = on;
  bar.hidden = !on;
  S.onCall = on;
  render();
}

// Firefox on Android may play nothing through Web Audio while a media element plays fine (docs/voice.md): there the partner goes through the stream.
// A page cannot hear whether its own Web Audio is audible, so the choice goes by browser; the stream's own start is checked.
function choose() {
  const ua = navigator.userAgent;
  return streamable() && /Android/.test(ua) && /Firefox\//.test(ua) ? 'stream' : 'page';
}

// The partner's clock: the stream's playhead or the context's time.
const clock = (c) => (c.sink.stream ? c.sink.stream.now() : c.sink.ctx.currentTime);

async function start() {
  if (call || starting) return;
  starting = true;
  try {
    // The context and the stream's element are started in the tap: a phone lets them play only then.
    const ctx = new AudioContext();
    ctx.resume().catch(() => {});
    const player = choose() === 'stream' ? new Stream(RATE) : null;
    const started = player?.start();
    started?.catch(() => {});
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    } catch {
      ctx.close();
      player?.close();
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
      // Where the audio goes: a context and the gain node, or the media stream fallback.
      sink: player ? { stream: player, path: 'stream' } : { ctx, out, path: 'page' }, got: 0, fallback: '',
      ctx, stream, ws: null, wasOpen: false, retries: 0, retryTimer: 0, src, proc, out, t0: performance.now(), since: Date.now() / 1000, down: new Down(ctx.sampleRate), barge: new Barge(BARGE, learned()),
      pending: new Float32Array(0), sources: new Set(), until: 0, muted: false, state: 'connecting',
      levels: Array(BARS).fill(0), mic: 0, heard: 0, lock: null, lastSec: -1,
      // What was scheduled to play, as [start, end, dBFS], for the echo check.
      played: [], stats: { played: 0, chunks: 0, barges: 0, cut: 0, flushes: 0, gated: 0 }, held: [], resuming: false,
    };
    // A phone may suspend the context, at a call or a route change: the next tap brings it back.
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
    if (player) {
      // The self-test: a stream that will not play, or whose playhead stands still, gives way to Web Audio.
      const back = (why) => {
        if (call !== c || c.sink.stream !== player) return;
        c.fallback = why;
        cut(c);
        c.sink.stream?.close();
        c.out.connect(c.ctx.destination);
        c.sink = { ctx: c.ctx, out: c.out, path: 'page' };
        c.ctx.resume().catch(() => {});
      };
      started.catch((e) => back(`play() refused, ${e.name}`));
      setTimeout(() => { if (player.now() < 0.2) back(`stood still at ${player.now().toFixed(2)} s`); }, STREAM_CHECK_MS);
    }
    src.connect(proc);
    // A ScriptProcessor runs only while connected; it writes silence.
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

// The microphone: 16 kHz frames up the socket, each one also through the barge-in detection.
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
      for (const h of c.held) upFrame(c, h);
      c.held = [];
    }
    c.mic = c.muted ? 0 : level(f);
    if (c.sink.stream && !c.muted && clock(c) < c.until + GATE_TAIL) {
      // Gated: the frame waits in case it starts a barge, and silence goes up in its place.
      c.held = [...c.held, toPcm16(f)].slice(-GATE_KEEP);
      c.stats.gated += FRAME / RATE;
      upFrame(c, SILENCE_FRAME);
    } else {
      c.held = [];
      upFrame(c, toPcm16(f));
    }
  }
  c.pending = buf.slice(i);
}

function send(c, msg) {
  if (c.ws?.readyState === WebSocket.OPEN) c.ws.send(JSON.stringify(msg));
}

// The partner's audio, played back to back as it comes.
function play(c, data) {
  const f = fromPcm16(data);
  if (!f.length) return;
  if (c.sink.stream) {
    // Only a reply's first chunk counts for the wait: later ones queue behind it.
    const [a, b] = c.sink.stream.push(new Int16Array(data), clock(c) >= c.until);
    c.until = b;
    c.heard = level(f);
    c.played.push([a, b, frameDb(f)]);
    prunePlayed(c);
    c.stats.played += b - a;
    c.stats.chunks++;
    return;
  }
  const { ctx, out } = c.sink;
  const buf = ctx.createBuffer(1, f.length, RATE);
  buf.copyToChannel(f, 0);
  const node = ctx.createBufferSource();
  node.buffer = buf;
  node.connect(out);
  const at = Math.max(ctx.currentTime + (c.until > ctx.currentTime ? 0 : LEAD), c.until);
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
  const cutAt = clock(c) - ECHO_S;
  while (c.played.length && c.played[0][1] < cutAt) c.played.shift();
}

// The loudest sound that played lately, in dBFS, or null when nothing did.
function playLevel(c) {
  prunePlayed(c);
  const now = clock(c);
  let db = null;
  for (const [a, , d] of c.played) if (a <= now) db = Math.max(db ?? -Infinity, d);
  return db;
}

function learned() {
  try {
    const v = localStorage.getItem(ECHO_KEY);
    // A little above what this phone showed last time, never above the cautious start.
    if (v !== null && Number.isFinite(Number(v))) return Math.min(BARGE.echoStart, Number(v) + 3);
  } catch {}
  return BARGE.echoStart;
}

// The page's side of the call, for the server log: whether the audio could play and what cut it.
function stats(c) {
  const t = c.stream.getAudioTracks()[0]?.getSettings() || {};
  send(c, { type: 'stats', context: c.ctx.state, rate: c.ctx.sampleRate, base_latency: c.ctx.baseLatency, output_latency: c.ctx.outputLatency,
    ...c.stats, echo: Math.round(c.barge.echo * 10) / 10, muted: c.muted, got: c.got, path: c.sink.path, fallback: c.fallback,
    out_state: c.sink.stream ? (c.sink.stream.el.paused ? 'paused' : 'playing') : c.sink.ctx.state, out_time: Math.round(clock(c) * 10) / 10,
    stream_wait_ms: c.sink.stream?.wait() ?? undefined, stream_stalls: c.sink.stream?.stalls, agent: navigator.userAgent,
    mic: { echo_cancellation: t.echoCancellation, noise_suppression: t.noiseSuppression, auto_gain: t.autoGainControl, rate: t.sampleRate } });
}

// Everything queued to play stops now.
function cut(c) {
  c.stats.cut += Math.max(0, c.until - clock(c));
  c.sink.stream?.cut();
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
  }
  else if (m.type === 'error') snack(m.text);
}

function label(c) {
  const talking = !c.muted && c.barge.talking();
  const playing = clock(c) < c.until;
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
  const playing = clock(c) < c.until;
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
  c.sink.stream?.close();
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
// The device's speed, or null for the server's default.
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

// The mute button, or seimei muting the mic for the user (a "mute" message): the button shows it either way.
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

// The voice button shows when the server has voice on and the browser can record (https or localhost).
if (window.isSecureContext && navigator.mediaDevices?.getUserMedia && window.AudioContext) {
  fetch('api/voice').then((r) => (r.ok ? r.json() : {})).then((j) => {
    S.voice = !!j.enabled;
    render();
  }).catch(() => {});
}
