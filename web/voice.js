// 16kHz PCM16 downsampling, VAD/phrases, barge-in echo learning, mic dictation, and live voice calls.
import { $, h, setKids, svg, ICON, S, api, brand, enc, ls, post } from './core.js';
import { ask, snack } from './chat.js';

const RATE = 16000;
const FRAME = 320;
const SPEEDS = [0.9, 1, 1.1, 1.2, 1.3];
const RECONN = [500, 1000, 2000, 4000, 4000];
const canAudio = () => !!(isSecureContext && navigator.mediaDevices?.getUserMedia
  && (window.AudioContext || window.webkitAudioContext));
const mmss = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
const sendWs = (ws, d) => ws?.readyState === 1 && ws.send(
  typeof d === 'object' && !(d instanceof ArrayBuffer) ? JSON.stringify(d) : d,
);
const openWs = (path, cb) => {
  const u = Object.assign(new URL(path, location.href), { protocol: location.protocol === 'https:' ? 'wss:' : 'ws:' });
  return Object.assign(new WebSocket(u.href), {
    binaryType: 'arraybuffer', onopen: () => cb.open?.(), onerror: () => cb.err?.(), onclose: () => cb.close?.(),
    onmessage(e) {
      if (e.data instanceof ArrayBuffer) return cb.bin?.(e.data);
      try { cb.msg?.(JSON.parse(e.data)); } catch {}
    },
  });
};
const frameDb = (f) => {
  let s = 0;
  for (let i = 0; i < f.length; i++) s += f[i] * f[i];
  return 20 * Math.log10(Math.max(f.length ? Math.sqrt(s / f.length) : 0, 1 / 32768));
};
const lvlOf = (f) => Math.min(1, Math.max(0, (frameDb(f) + 60) / 50));
const toPcm = (f) => Int16Array.from(f, (v) => Math.max(-1, Math.min(1, v)) * 32767);
const fromPcm = (b) => Float32Array.from(new Int16Array(b, 0, b.byteLength >> 1), (v) => v / 32768);
const cat = (a, b) => { const o = new Float32Array(a.length + b.length); o.set(a); o.set(b, a.length); return o; };
const makeBars = (el, n) => {
  const bs = Array.from({ length: n }, () => h('i'));
  setKids(el, ...bs);
  return bs;
};

function makeDown(from) {
  let [r, carry, t] = [from / RATE, new Float32Array(0), 0];
  return (x) => {
    const buf = cat(carry, x);
    const out = new Float32Array(Math.max(0, Math.floor((buf.length - t) / r)));
    for (let k = 0; k < out.length; k++, t += r) {
      const [a, b] = [Math.floor(t), Math.max(Math.floor(t) + 1, Math.floor(t + r))];
      let s = 0;
      for (let j = a; j < b; j++) s += buf[j];
      out[k] = s / (b - a);
    }
    carry = buf.slice(Math.floor(t));
    t -= Math.floor(t);
    return out;
  };
}

function encodeWav(chunks) {
  const all = new Float32Array(chunks.reduce((a, c) => a + c.length, 0));
  for (let i = 0, off = 0; i < chunks.length; off += chunks[i++].length) all.set(chunks[i], off);
  const pcm = toPcm(all);
  const buf = new ArrayBuffer(44 + pcm.byteLength);
  const dv = new DataView(buf);
  [0x46464952, 36 + pcm.byteLength, 0x45564157, 0x20746d66, 16, 0x00010001,
    RATE, RATE * 2, 0x00100002, 0x61746164, pcm.byteLength].forEach((v, i) => dv.setUint32(i * 4, v, true));
  new Int16Array(buf, 44).set(pcm);
  return new Blob([buf], { type: 'audio/wav' });
}

function makeVad(margin = 8, hold = 6, minDb = -62) {
  let [noise, n] = [-60, 0];
  return (f, inP) => {
    const db = frameDb(f);
    if (++n <= 20) return ((noise = Math.min(noise, db)), false);
    if (db > -85) noise += (db < noise ? 0.12 : 0.004) * (db - noise);
    return db > Math.max(noise + margin - (inP ? hold : 0), minDb);
  };
}

function makePhrases(onSend) {
  const [vad, s] = [makeVad(), { pre: [], ph: null, v: 0, q: 0, on: 0, seq: 0 }];
  return {
    push(f) {
      const hit = vad(f, !!s.ph);
      if (!s.ph) {
        s.pre.push(f);
        if (s.pre.length > 25) s.pre.shift();
        if ((s.on = hit ? s.on + 1 : 0) >= 3) Object.assign(s, { ph: s.pre, pre: [], v: s.on, q: 0 });
        return;
      }
      s.ph.push(f);
      hit ? ((s.v++), (s.q = 0)) : s.q++;
      if (s.q >= 20 || s.ph.length >= 750) {
        if (s.v >= 15) onSend(s.seq++, s.ph.slice(0, s.ph.length - Math.max(0, s.q - 10)));
        Object.assign(s, { ph: null, v: 0, q: 0, on: 0 });
      }
    },
    end: () => (s.ph && s.v >= 15 && onSend(s.seq++, s.ph), (s.ph = null)),
  };
}

function makeBarge(echo = 10) {
  const [vad, s] = [makeVad(10, 6, -42), { on: 0, q: 0, fired: false, echo }];
  return {
    echo: () => s.echo,
    push(f, playDb) {
      let hit = vad(f, s.on >= 6);
      if (playDb != null && frameDb(f) - playDb <= s.echo + 6) {
        s.echo = Math.max(frameDb(f) - playDb, s.echo - 0.3);
        hit = false;
      }
      s.on = hit ? s.on + 1 : 0;
      s.q = hit ? 0 : s.q + 1;
      if (s.q >= 20) s.fired = false;
      return playDb != null && !s.fired && s.on >= 6 ? (s.fired = true) : false;
    },
  };
}

async function openMic({ bars, timeEl, onSamples, onFrame, onLvl, opts = {} }) {
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, ...opts },
    });
  } catch { return (snack('Microphone permission denied'), null); }
  const ctx = new (window.AudioContext || window.webkitAudioContext)();
  const [proc, down, t0] = [ctx.createScriptProcessor(1024, 1, 1), makeDown(ctx.sampleRate), Date.now()];
  let carry = new Float32Array(0);
  const t = setInterval(() => {
    const s = Math.floor((Date.now() - t0) / 1000);
    timeEl.textContent = mmss(s);
    onLvl?.(0, s);
  }, 500);
  proc.onaudioprocess = (ev) => {
    const x = down(ev.inputBuffer.getChannelData(0));
    const [vis, ph] = [onLvl ? onLvl(lvlOf(x), null) : lvlOf(x), Date.now() / 115];
    bars.forEach((b, i) => {
      b.style.transform = `scaleY(${Math.max(0.12, vis * (0.5 + 0.5 * Math.sin(ph + i * 0.65))).toFixed(2)})`;
    });
    if (onSamples) return onSamples(x);
    const m = cat(carry, x);
    let off = 0;
    for (; off + FRAME <= m.length; off += FRAME) onFrame(m.slice(off, off + FRAME), ctx);
    carry = m.slice(off);
  };
  ctx.createMediaStreamSource(stream).connect(proc);
  proc.connect(ctx.destination);
  return {
    ctx,
    close: () => (clearInterval(t), proc.disconnect(), ctx.close().catch(() => {}),
      stream.getTracks().forEach((tr) => tr.stop())),
  };
}

let lastDict = '';
export function reportDictationEdit(sent) {
  if (!lastDict) return;
  const d = lastDict;
  lastDict = '';
  if (sent && sent.trim() !== d.trim()) post('api/asr/edit', { dictated: d, sent }).catch(() => {});
}

export async function initMic({ input, onResize }) {
  const [mic, drop, live, lvl, time, comp, att] = [
    'mic', 'mic-drop', 'mic-live', 'mic-level', 'mic-time', 'composer', 'attach',
  ].map($);
  setKids(mic, svg(ICON.mic, 20));
  setKids(drop, svg(ICON.trash, 18));
  const cfg = canAudio() ? await api('api/asr').catch(() => null) : null;
  if (!cfg?.enabled) return;
  S.asr = cfg;
  mic.hidden = false;
  const bars = makeBars(lvl, 24);
  const s = {
    on: false, cap: null, ws: null, ready: false, idle: 0, pre: [], raw: [],
    ph: null, slots: new Map(), nx: 0, fin: [], part: '', a: 0, b: 0, done: null,
  };
  const ui = (on) => {
    mic.classList.toggle('rec', on);
    comp.classList.toggle('recording', on);
    att.hidden = on;
    drop.hidden = lvl.hidden = time.hidden = !on;
    live.hidden = !on || cfg.mode === 'voice_note';
  };
  const draw = () => (live.textContent = [...s.fin, s.part].filter(Boolean).join(' ').trim() || 'Listening...');
  const sendHttp = async (seq, frs) => {
    const meta = JSON.stringify({ client: 'web', chat: brand(), screen: S.tab, draft: input.value })
      .replace(/[^\x20-\x7e]/g, '');
    try {
      const r = await fetch('api/asr', {
        method: 'POST', headers: { 'Content-Type': 'audio/wav', 'X-Seimei-Asr': meta }, body: encodeWav(frs),
      });
      s.slots.set(seq, r.ok ? ((await r.json()).text || '').trim() : '');
    } catch { (s.slots.set(seq, ''), snack("Couldn't transcribe audio")); }
    while (s.slots.has(s.nx)) { const t = s.slots.get(s.nx); s.slots.delete(s.nx++); if (t) s.fin.push(t); }
    draw();
  };
  const clean = () => {
    clearTimeout(s.idle);
    s.cap?.close();
    try { s.ws?.close(); } catch {}
    Object.assign(s, { on: false, ready: false, cap: null, ws: null, pre: [], done: null });
    ui(false);
  };
  const stop = (dropIt = false) => {
    if (!s.on) return;
    if (!dropIt && cfg.mode === 'voice_note' && s.raw.length) {
      const f = new File([encodeWav(s.raw)], 'voice-note.wav', { type: 'audio/wav' });
      clean();
      s.raw = [];
      return window.dispatchEvent(new CustomEvent('seimei:voice-note', { detail: f }));
    }
    sendWs(s.ws, { type: dropIt ? 'drop' : 'end' });
    if (!dropIt) s.ph?.end();
    const apply = () => {
      const txt = !dropIt ? [...s.fin, s.part].filter(Boolean).join(' ').trim() : '';
      if (txt) {
        const v = input.value;
        input.value = v.slice(0, s.a) + (s.a > 0 && !/\s$/.test(v.slice(0, s.a)) ? ' ' : '') + txt + v.slice(s.b);
        lastDict = input.value;
        onResize?.();
      }
      clean();
    };
    if (!dropIt && s.ws?.readyState === 1) {
      const t = setTimeout(apply, 1800);
      s.done = () => (clearTimeout(t), apply());
    } else apply();
  };
  const start = async () => {
    if (s.on || S.onCall) return;
    Object.assign(s, {
      on: true, a: input.selectionStart ?? input.value.length, b: input.selectionEnd ?? input.value.length,
      fin: [], part: '', raw: [], slots: new Map(), nx: 0, pre: [], ready: false, ph: null, done: null,
    });
    let usePh = cfg.mode !== 'voice_note' && !cfg.streaming;
    const mkPh = () => !s.ph && ((usePh = true), (s.ph = makePhrases(sendHttp)));
    if (usePh) mkPh();
    const bump = () => (clearTimeout(s.idle), (s.idle = setTimeout(() => stop(false), 60000)));
    s.cap = await openMic({
      bars, timeEl: time, onSamples: cfg.mode === 'voice_note' ? (x) => s.raw.push(x) : null,
      onLvl: (v, sec) => (v > 0.12 && bump(), sec >= 600 && stop(false), v),
      onFrame: (fr) => (usePh ? s.ph.push(fr)
        : s.ready && s.ws?.readyState === 1 ? sendWs(s.ws, toPcm(fr).buffer)
          : s.pre.length < 250 && s.pre.push(fr)),
    });
    if (!s.cap) return (s.on = false);
    bump();
    ui(true);
    time.textContent = '0:00';
    live.textContent = 'Listening...';
    if (cfg.mode !== 'voice_note' && cfg.streaming) {
      s.ws = openWs('api/asr/ws', {
        open: () => sendWs(s.ws, { type: 'start', client: 'web', chat: brand(), screen: S.tab, draft: input.value }),
        msg(m) {
          if (m.type === 'ready') { s.ready = true; s.pre.forEach((f) => sendWs(s.ws, toPcm(f).buffer)); s.pre = []; }
          else if (m.type === 'partial') ((s.part = m.text || ''), draw());
          else if (m.type === 'final') (m.text && s.fin.push(m.text.trim()), (s.part = ''), draw());
          else if (m.type === 'done') s.done?.();
          else if (m.type === 'error') snack(m.text || 'Dictation failed');
        },
        err: () => !s.ready && s.on && (mkPh(), s.pre.forEach((f) => s.ph.push(f)), (s.pre = [])),
      });
    }
  };
  mic.onclick = () => (s.on ? stop(false) : start());
  drop.onclick = () => stop(true);
}

export async function initVoice({ onCallChange }) {
  const [talk, bar, mute, pill, who, lvl, time, spd, end, comp] = [
    'talk', 'callbar', 'call-mute', 'call-pill', 'call-who', 'call-level',
    'call-time', 'call-speed', 'call-end', 'composer',
  ].map($);
  setKids(talk, svg(ICON.talk, 22));
  setKids(mute, svg(ICON.mic, 20));
  setKids(end, svg(ICON.hangup, 20));
  if (!canAudio() || !(await api('api/voice').catch(() => null))?.enabled) return;
  S.voice = true;
  onCallChange?.();
  const bars = makeBars(lvl, 26);
  let speed = SPEEDS.includes(Number(ls.get('seimei.voiceSpeed', 1))) ? Number(ls.get('seimei.voiceSpeed', 1)) : 1;
  spd.textContent = `${speed}x`;
  const s = {
    ws: null, cap: null, wake: null, muted: false, id: '', tries: 0,
    at: 0, srcs: [], hist: [], t: 0, barge: null, sn: 0, rn: 0,
  };
  const setMuted = (on) => ((s.muted = on), mute.classList.toggle('on', on),
    setKids(mute, svg(on ? ICON.mute : ICON.mic, 20)));
  const flush = () => {
    s.srcs.forEach((x) => { try { x.stop(); } catch {} });
    Object.assign(s, { srcs: [], hist: [], at: s.cap?.ctx?.currentTime || 0 });
  };
  const endCall = (notify = true) => {
    if (!S.onCall) return;
    if (notify) (sendWs(s.ws, { type: 'stats', sent: s.sn, recv: s.rn }), sendWs(s.ws, { type: 'end' }));
    S.onCall = false;
    clearInterval(s.t);
    flush();
    s.cap?.close();
    if (s.ws) ((s.ws.onclose = null), (() => { try { s.ws.close(); } catch {} })());
    s.wake?.release().catch(() => {});
    if (s.barge) ls.set('seimei.voiceEcho', Number(s.barge.echo().toFixed(2)));
    Object.assign(s, { cap: null, ws: null, wake: null });
    bar.hidden = !(comp.hidden = false);
    onCallChange?.();
  };
  const dial = (resume = false) => {
    s.ws = openWs(`api/voice/ws?speed=${speed}&${resume ? 'resume' : 'call'}=${enc(s.id)}`, {
      open: () => ((s.tries = 0), (who.textContent = 'Listening...')),
      bin(buf) {
        s.rn++;
        const ctx = s.cap?.ctx;
        if (!ctx) return;
        const [x, ab] = [fromPcm(buf), ctx.createBuffer(1, buf.byteLength >> 1, RATE)];
        ab.getChannelData(0).set(x);
        const src = Object.assign(ctx.createBufferSource(), { buffer: ab });
        src.connect(ctx.destination);
        s.at = Math.max(s.at, ctx.currentTime);
        src.start(s.at);
        s.hist.push({ t: s.at, db: frameDb(x) });
        if (s.hist.length > 40) s.hist.shift();
        s.at += ab.duration;
        s.srcs.push(src);
        src.onended = () => (s.srcs = s.srcs.filter((y) => y !== src));
      },
      msg(m) {
        if (m.type === 'state') {
          who.textContent = m.state === 'speaking' ? brand() : m.state === 'connecting' ? 'Connecting' : 'Listening';
          pill.dataset.state = m.state || '';
          if (m.state === 'ended') endCall(false);
        } else if (m.type === 'flush') flush();
        else if (m.type === 'mute') setMuted(!!m.muted);
        else if (m.type === 'error') snack(m.text || 'Voice call lost');
      },
      close: () => S.onCall && (s.tries >= RECONN.length ? endCall(false)
        : ((who.textContent = 'Reconnecting...'), setTimeout(() => S.onCall && dial(true), RECONN[s.tries++]))),
    });
  };
  const startCall = async () => {
    const saved = Number(ls.get('seimei.voiceEcho', 10));
    s.barge = makeBarge(Number.isFinite(saved) ? saved : 10);
    s.cap = await openMic({
      bars, timeEl: time, opts: { noiseSuppression: true, autoGainControl: true }, onLvl: (v) => (s.muted ? 0 : v),
      onFrame(fr, ctx) {
        const rec = s.hist.filter((x) => ctx.currentTime - x.t >= -0.05 && ctx.currentTime - x.t <= 0.3);
        if (!s.muted && s.barge.push(fr, rec.length ? Math.max(...rec.map((x) => x.db)) : null)) {
          flush();
          sendWs(s.ws, { type: 'barge' });
        }
        if (s.ws?.readyState === 1) {
          sendWs(s.ws, s.muted ? new Int16Array(FRAME).buffer : toPcm(fr).buffer);
          s.sn++;
        }
      },
    });
    if (!s.cap) return;
    S.onCall = true;
    Object.assign(s, { sn: 0, rn: 0, id: `${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}` });
    setMuted(false);
    comp.hidden = true;
    bar.hidden = false;
    who.textContent = 'Connecting...';
    time.textContent = '0:00';
    onCallChange?.();
    navigator.wakeLock?.request?.('screen').then((w) => (s.wake = w)).catch(() => {});
    s.t = setInterval(() => sendWs(s.ws, { type: 'stats', sent: s.sn, recv: s.rn }), 10000);
    dial(false);
  };
  document.addEventListener('pointerdown', () => {
    if (s.cap?.ctx?.state === 'suspended') s.cap.ctx.resume().catch(() => {});
  });
  talk.onclick = async () => (await ask({
    title: `Call ${brand()}?`, body: `Start a live voice call with ${brand()}.`, ok: 'Call',
  })) && startCall();
  mute.onclick = () => (setMuted(!s.muted), sendWs(s.ws, { type: 'mute', muted: s.muted }));
  spd.onclick = () => {
    speed = SPEEDS[(SPEEDS.indexOf(speed) + 1) % SPEEDS.length];
    spd.textContent = `${speed}x`;
    ls.set('seimei.voiceSpeed', speed);
    sendWs(s.ws, { type: 'speed', speed });
  };
  end.onclick = () => endCall(true);
}
