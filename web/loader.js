// Pure-CSS clip-path morphing in loading.css drives the 7-shape M3 loader with zero canvas or sprite memory.

export function spriteUrl() {
  return Promise.resolve(null);
}

// Applies a custom tint to a single .loader element (e.g. a per-project --c color).
export function tintLoader(node, color) {
  if (!node || !color) return;
  node.style.setProperty('--loader-bg', color);
}

export function initLoader() {}
