// Voice call audio without the DOM: microphone down to 16 kHz PCM16, partner PCM16 back to samples, local barge-in.
import { Vad, CUT, frameDb } from './phrases.js';

export const RATE = 16000;
export const FRAME = 320;

export class Down {
  constructor(from) {
    this.r = from / RATE;
    this.carry = new Float32Array(0);
    this.t = 0;
  }
  push(x) {
    const buf = new Float32Array(this.carry.length + x.length);
    buf.set(this.carry);
    buf.set(x, this.carry.length);
    const out = new Float32Array(Math.max(0, Math.floor((buf.length - this.t) / this.r)));
    let t = this.t, k = 0;
    for (; k < out.length; k++, t += this.r) {
      const a = Math.floor(t), b = Math.max(a + 1, Math.floor(t + this.r));
      let s = 0;
      for (let j = a; j < b; j++) s += buf[j];
      out[k] = s / (b - a);
    }
    const keep = Math.floor(t);
    this.carry = buf.slice(keep);
    this.t = t - keep;
    return out;
  }
}

export function toPcm16(f) {
  const out = new Int16Array(f.length);
  for (let i = 0; i < f.length; i++) out[i] = Math.max(-1, Math.min(1, f[i])) * 32767;
  return out;
}
export function fromPcm16(buf) {
  const s = new Int16Array(buf, 0, buf.byteLength >> 1);
  const out = new Float32Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s[i] / 32768;
  return out;
}
export function level(f) {
  let s = 0;
  for (let i = 0; i < f.length; i++) s += f[i] * f[i];
  const db = 10 * Math.log10(s / Math.max(1, f.length) + 1e-12);
  return Math.min(1, Math.max(0, (db + 60) / 50));
}

export const BARGE = { ...CUT, marginDb: 10, minDb: -42, onsetMs: 120, echoDb: 6, echoStart: 10, echoFallDb: 15 };

export class Barge {
  constructor(c = BARGE, echo = c.echoStart) {
    this.c = c;
    this.vad = new Vad(c);
    this.onset = 0;
    this.quiet = 0;
    this.fired = false;
    this.echo = echo;
  }
  push(f, playDb) {
    const c = this.c;
    let v = this.vad.voice(f, this.onset >= c.onsetMs / c.frameMs);
    if (playDb != null) {
      const over = frameDb(f) - playDb;
      if (over > this.echo + c.echoDb) {
        // Louder than the partner's echo can be: the user.
      } else {
        this.echo = Math.max(over, this.echo - c.echoFallDb * c.frameMs / 1000);
        v = false;
      }
    }
    this.onset = v ? this.onset + 1 : 0;
    this.quiet = v ? 0 : this.quiet + 1;
    if (this.quiet * c.frameMs >= c.silenceMs) this.fired = false;
    if (playDb == null || this.fired || this.onset * c.frameMs < c.onsetMs) return false;
    this.fired = true;
    return true;
  }
  talking() { return this.onset * this.c.frameMs >= this.c.onsetMs; }
}
