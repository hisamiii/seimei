// Bakes the 7-shape M3 loading indicator into a 21x7 offscreen canvas sprite sheet so the morph runs on the GPU compositor.
// Geometry is drawn once into an alpha mask; each theme color (and any custom tint) is a fast composite blit.

import { current as themeNow, onTheme } from './theme.js';

const STEPS = 20;
const COLS = STEPS + 1;
const ROWS = 7;
const CELL = 80;
const PAD = 2.5;
const DRAW = CELL - PAD * 2;
const MAX_TINTS = 16;

// Exact 17-point M3 spring curve from linear(...) over each shape transition.
const SPRING = [0, .103, .3, .506, .684, .817, .907, .962, .994, 1.009, 1.014, 1.014, 1.012, 1.008, 1.006, 1.003, 1];

// 7 M3 shapes, 48 (x, y) percentage pairs each: soft-burst, cookie-9, pentagon, pill, sunny, cookie-4, oval.
const SHAPES = [
  [50.0, 17.0, 55.1, 11.0, 62.6, 2.8, 68.2, 6.1, 68.6, 17.7, 70.3, 23.6, 79.3, 20.7, 89.4, 19.7, 89.6, 27.1, 82.8, 36.4, 83.0, 41.2, 93.3, 44.3, 100.0, 50.0, 93.3, 55.7, 83.0, 58.8, 82.8, 63.6, 89.6, 72.9, 89.4, 80.3, 79.3, 79.3, 70.3, 76.4, 68.6, 82.3, 68.2, 93.9, 62.6, 97.2, 55.1, 89.0, 50.0, 83.0, 44.9, 89.0, 37.4, 97.2, 31.8, 93.9, 31.4, 82.3, 29.7, 76.4, 20.7, 79.3, 10.6, 80.3, 10.4, 72.9, 17.2, 63.6, 17.0, 58.8, 6.7, 55.7, 0.0, 50.0, 6.7, 44.3, 17.0, 41.2, 17.2, 36.4, 10.4, 27.1, 10.6, 19.7, 20.7, 20.7, 29.7, 23.6, 31.4, 17.7, 31.8, 6.1, 37.4, 2.8, 44.9, 11.0],
  [50.0, 5.5, 56.5, 0.8, 62.5, 3.3, 66.2, 10.8, 69.5, 16.2, 75.8, 16.4, 84.2, 15.8, 89.3, 19.8, 88.5, 27.7, 86.4, 34.9, 89.2, 39.5, 96.2, 43.9, 100.0, 50.0, 96.2, 56.1, 89.2, 60.5, 86.4, 65.1, 88.5, 72.2, 89.3, 80.2, 84.2, 84.2, 75.8, 83.6, 69.5, 83.8, 66.2, 89.2, 62.5, 96.7, 56.5, 99.2, 50.0, 94.5, 44.9, 89.1, 39.5, 89.2, 32.2, 93.1, 25.0, 93.3, 21.6, 87.0, 21.3, 78.7, 18.7, 74.0, 11.5, 72.2, 4.2, 69.0, 3.3, 62.5, 8.0, 55.5, 11.0, 50.0, 8.0, 44.5, 3.3, 37.5, 4.2, 31.0, 11.5, 27.7, 18.7, 26.0, 21.3, 21.3, 21.6, 13.0, 25.0, 6.7, 32.2, 6.9, 39.5, 10.8, 44.9, 10.9],
  [50.0, 0.0, 56.2, 3.0, 61.8, 5.9, 67.0, 8.9, 72.0, 11.9, 76.7, 15.2, 81.2, 18.8, 85.6, 22.7, 90.1, 26.9, 94.7, 31.5, 97.2, 37.4, 96.2, 43.9, 95.1, 50.0, 93.9, 55.8, 92.3, 61.3, 90.5, 66.8, 88.4, 72.2, 86.0, 77.6, 83.2, 83.2, 80.1, 89.2, 73.9, 91.4, 67.6, 92.5, 61.6, 93.2, 55.7, 93.6, 50.0, 93.8, 44.3, 93.6, 38.4, 93.2, 32.4, 92.5, 26.1, 91.4, 19.9, 89.2, 16.8, 83.2, 14.0, 77.6, 11.6, 72.2, 9.5, 66.8, 7.7, 61.3, 6.1, 55.8, 4.9, 50.0, 3.8, 43.9, 2.8, 37.4, 5.3, 31.5, 9.9, 26.9, 14.4, 22.7, 18.8, 18.8, 23.3, 15.2, 28.0, 11.9, 33.0, 8.9, 38.2, 5.9, 43.8, 3.0],
  [50.0, 19.0, 54.1, 19.0, 58.3, 19.0, 62.8, 19.1, 67.7, 19.4, 73.1, 19.8, 79.2, 20.8, 85.6, 22.7, 91.6, 26.0, 96.3, 30.8, 99.0, 36.9, 99.9, 43.4, 100.0, 50.0, 99.9, 56.6, 99.0, 63.1, 96.3, 69.2, 91.6, 74.0, 85.6, 77.3, 79.2, 79.2, 73.1, 80.2, 67.7, 80.6, 62.8, 80.9, 58.3, 81.0, 54.1, 81.0, 50.0, 81.0, 45.9, 81.0, 41.7, 81.0, 37.2, 80.9, 32.3, 80.6, 26.9, 80.2, 20.8, 79.2, 14.4, 77.3, 8.4, 74.0, 3.7, 69.2, 1.0, 63.1, 0.1, 56.6, 0.0, 50.0, 0.1, 43.4, 1.0, 36.9, 3.7, 30.8, 8.4, 26.0, 14.4, 22.7, 20.8, 20.8, 26.9, 19.8, 32.3, 19.4, 37.2, 19.1, 41.7, 19.0, 45.9, 19.0],
  [50.0, 0.0, 56.3, 1.9, 61.8, 6.1, 66.8, 9.3, 72.8, 10.6, 79.5, 11.5, 85.4, 14.6, 88.5, 20.5, 89.4, 27.3, 90.7, 33.2, 93.9, 38.2, 98.1, 43.7, 100.0, 50.0, 98.1, 56.3, 93.9, 61.8, 90.7, 66.8, 89.4, 72.7, 88.5, 79.5, 85.4, 85.4, 79.5, 88.5, 72.8, 89.4, 66.8, 90.7, 61.8, 93.9, 56.3, 98.1, 50.0, 100.0, 43.7, 98.1, 38.2, 93.9, 33.2, 90.7, 27.3, 89.4, 20.5, 88.5, 14.6, 85.4, 11.5, 79.5, 10.6, 72.8, 9.3, 66.8, 6.1, 61.8, 1.9, 56.3, 0.0, 50.0, 1.9, 43.7, 6.1, 38.2, 9.3, 33.2, 10.6, 27.2, 11.5, 20.5, 14.6, 14.6, 20.5, 11.5, 27.2, 10.6, 33.2, 9.3, 38.2, 6.1, 43.7, 1.9],
  [50.0, 0.0, 56.4, 1.3, 62.1, 4.8, 66.6, 9.8, 70.1, 15.1, 73.1, 20.0, 76.2, 23.8, 80.0, 26.9, 84.9, 29.9, 90.2, 33.4, 95.2, 37.9, 98.7, 43.6, 100.0, 50.0, 98.7, 56.4, 95.2, 62.1, 90.2, 66.6, 84.9, 70.1, 80.0, 73.1, 76.2, 76.2, 73.1, 80.0, 70.1, 84.9, 66.6, 90.2, 62.1, 95.2, 56.4, 98.7, 50.0, 100.0, 43.6, 98.7, 37.9, 95.2, 33.4, 90.2, 29.9, 84.9, 26.9, 80.0, 23.8, 76.2, 20.0, 73.1, 15.1, 70.1, 9.8, 66.6, 4.8, 62.1, 1.3, 56.4, 0.0, 50.0, 1.3, 43.6, 4.8, 37.9, 9.8, 33.4, 15.1, 29.9, 20.0, 26.9, 23.8, 23.8, 26.9, 20.0, 29.9, 15.1, 33.4, 9.8, 37.9, 4.8, 43.6, 1.3],
  [50.0, 11.0, 55.1, 11.2, 60.2, 11.8, 65.4, 12.9, 70.5, 14.4, 75.7, 16.5, 80.8, 19.2, 85.6, 22.6, 90.2, 26.8, 94.2, 31.7, 97.3, 37.3, 99.3, 43.5, 100.0, 50.0, 99.3, 56.5, 97.3, 62.7, 94.2, 68.3, 90.2, 73.2, 85.6, 77.4, 80.8, 80.8, 75.7, 83.5, 70.5, 85.6, 65.4, 87.1, 60.2, 88.2, 55.1, 88.8, 50.0, 89.0, 44.9, 88.8, 39.8, 88.2, 34.6, 87.1, 29.5, 85.6, 24.3, 83.5, 19.2, 80.8, 14.4, 77.4, 9.8, 73.2, 5.8, 68.3, 2.7, 62.7, 0.7, 56.5, 0.0, 50.0, 0.7, 43.5, 2.7, 37.3, 5.8, 31.7, 9.8, 26.8, 14.4, 22.6, 19.2, 19.2, 24.3, 16.5, 29.5, 14.4, 34.6, 12.9, 39.8, 11.8, 44.9, 11.2],
];

let mask = null;
let scratch = null;
// color string -> { promise, url } for the small per-color sprite cache.
const sprites = new Map();
// The 3 theme token colors currently installed on :root, so redundant refreshes do no work.
const active = {};
let epoch = 0;

function spring(t) {
  const u = t * (SPRING.length - 1);
  const lo = Math.floor(u);
  const hi = Math.min(SPRING.length - 1, lo + 1);
  return SPRING[lo] + (SPRING[hi] - SPRING[lo]) * (u - lo);
}

function makeMask() {
  if (mask) return mask;
  const c = document.createElement('canvas');
  c.width = COLS * CELL;
  c.height = ROWS * CELL;
  const g = c.getContext('2d');
  if (!g) return null;
  g.fillStyle = '#fff';
  for (let r = 0; r < ROWS; r++) {
    const a = SHAPES[r];
    const b = SHAPES[(r + 1) % ROWS];
    for (let col = 0; col < COLS; col++) {
      const k = col === STEPS ? 1 : spring(col / STEPS);
      const ox = col * CELL + PAD;
      const oy = r * CELL + PAD;
      g.beginPath();
      for (let i = 0; i < a.length; i += 2) {
        const x = ox + (a[i] + (b[i] - a[i]) * k) * 0.01 * DRAW;
        const y = oy + (a[i + 1] + (b[i + 1] - a[i + 1]) * k) * 0.01 * DRAW;
        if (i === 0) g.moveTo(x, y);
        else g.lineTo(x, y);
      }
      g.closePath();
      g.fill();
    }
  }
  mask = c;
  return c;
}

function bakeColor(color) {
  const m = makeMask();
  if (!m) return Promise.resolve(null);
  if (!scratch) {
    scratch = document.createElement('canvas');
    scratch.width = m.width;
    scratch.height = m.height;
  }
  const g = scratch.getContext('2d');
  if (!g) return Promise.resolve(null);
  g.globalCompositeOperation = 'source-over';
  g.clearRect(0, 0, scratch.width, scratch.height);
  g.fillStyle = color;
  g.fillRect(0, 0, scratch.width, scratch.height);
  g.globalCompositeOperation = 'destination-in';
  g.drawImage(m, 0, 0);
  g.globalCompositeOperation = 'source-over';
  return new Promise((resolve) => {
    if (scratch.toBlob) {
      scratch.toBlob((blob) => {
        if (blob) resolve(URL.createObjectURL(blob));
        else resolve(scratch.toDataURL('image/png'));
      }, 'image/png');
    } else {
      resolve(scratch.toDataURL('image/png'));
    }
  });
}

function revoke(url) {
  if (url && url.startsWith('blob:')) URL.revokeObjectURL(url);
}

// Returns a cached CSS url(...) string for [color], baking it on demand.
export function spriteUrl(color) {
  const key = (color || '').trim();
  if (!key) return Promise.resolve(null);
  const hit = sprites.get(key);
  if (hit) return hit.promise;
  // Keep the per-color cache bounded by evicting the oldest non-theme tint.
  if (sprites.size >= MAX_TINTS) {
    const pinned = new Set(Object.values(active));
    for (const [k, v] of sprites) {
      if (!pinned.has(k)) {
        sprites.delete(k);
        revoke(v.url);
        break;
      }
    }
  }
  const entry = { url: null, promise: null };
  entry.promise = bakeColor(key).then((url) => {
    entry.url = url;
    return url ? `url("${url}")` : null;
  });
  sprites.set(key, entry);
  return entry.promise;
}

// Applies a custom tint to a single .loader element (e.g. a per-project --c color).
export function tintLoader(node, color) {
  if (!node || !color) return;
  node.style.setProperty('--loader-bg', color);
  spriteUrl(color).then((u) => {
    if (u) node.style.setProperty('--loader-img', u);
  });
}

const TOKENS = [
  ['primary', '--loader-primary'],
  ['on-primary', '--loader-on-primary'],
  ['on-tonal', '--loader-on-tonal'],
];

async function refresh(t) {
  const my = ++epoch;
  const root = document.documentElement;
  const cs = getComputedStyle(root);
  const next = {};
  for (const [key] of TOKENS) {
    next[key] = (t && t[key]) || cs.getPropertyValue(`--${key}`).trim();
  }
  const jobs = [];
  for (const [key, prop] of TOKENS) {
    const col = next[key];
    if (!col || active[key] === col) continue;
    jobs.push(spriteUrl(col).then((u) => ({ key, prop, col, u })));
  }
  if (!jobs.length) return;
  const done = await Promise.all(jobs);
  if (my !== epoch) return;
  for (const { key, prop, col, u } of done) {
    if (!u) continue;
    active[key] = col;
    root.style.setProperty(prop, u);
  }
  if (active.primary) root.classList.add('loader-ready');
}

export function initLoader() {
  onTheme(refresh);
  const run = () => refresh(themeNow);
  if (typeof requestIdleCallback === 'function') requestIdleCallback(run, { timeout: 300 });
  else setTimeout(run, 50);
}
