// Restores cached theme tokens before first paint so light themes never flash dark.
try {
  const t = JSON.parse(localStorage.getItem('seimei.themeVars') || 'null');
  const saved = localStorage.getItem('seimei.theme');
  const hasLocal = !!(saved && saved !== '{}' && saved !== 'null');
  const meta = document.querySelector('meta[name="seimei-theme"]')?.content || '';
  const css = document.querySelector('link[rel="stylesheet"]')?.getAttribute('href') || '';
  if (t && (hasLocal || (t.sig || '') === `${meta}|${css}`)) {
    const s = document.documentElement.style;
    for (const k in t.vars) s.setProperty('--' + k, t.vars[k]);
    s.colorScheme = t.dark ? 'dark' : 'light';
    if (t.vars?.surface) {
      document.querySelector('meta[name="theme-color"]')?.setAttribute('content', t.vars.surface);
    }
  }
} catch {}
