// Puts the last theme's tokens back before the first paint (theme.js saves them), so a light theme never flashes dark.
// Skips cached vars when no local override is saved and the server's [theme] signature changed, letting fresh CSS vars paint.
try {
  const t = JSON.parse(localStorage.getItem('seimei.themeVars') || 'null');
  const saved = localStorage.getItem('seimei.theme');
  const hasLocal = !!(saved && saved !== '{}' && saved !== 'null');
  const meta = document.querySelector('meta[name="seimei-theme"]')?.content || '';
  const css = document.querySelector('link[rel="stylesheet"]')?.getAttribute('href') || '';
  const sig = `${meta}|${css}`;
  if (t && (hasLocal || (t.sig || '') === sig)) {
    const s = document.documentElement.style;
    for (const k in t.vars) s.setProperty('--' + k, t.vars[k]);
    s.colorScheme = t.dark ? 'dark' : 'light';
    if (t.vars?.surface) document.querySelector('meta[name="theme-color"]')?.setAttribute('content', t.vars.surface);
  }
} catch {}
