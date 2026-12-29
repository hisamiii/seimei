// Server config sheet: inspect and save non-secret config.toml sections from Settings.
import { h, button } from './dom.js';
import { S, getJSON, putJSON, EFFORTS as EFFORT_LEVELS, harnessItems, harnessLabel } from './core.js';
import { sheet, sheetOpen, showSheet, ask, segmented, snack } from './ui.js';
import { applyServerTheme } from './theme.js';

const BUILTIN_PLUGINS = ['desktop', 'browser', 'music', 'queue', 'watch', 'peers'];
const THEME_PRESETS = ['catppuccin', 'oled', 'rose-pine', 'gruvbox', 'nord', 'material-you'];
const THEME_MODES = ['system', 'light', 'dark'];
const EFFORTS = ['', ...EFFORT_LEVELS];
const WORKER_PERMS = ['auto', 'bypass', 'ask'];
const WORKER_PERM_LABELS = { auto: 'Auto (workspace autonomous)', bypass: 'Bypass (hands-off)', ask: 'Ask first' };
const PERM_MODES = ['default', 'acceptEdits', 'plan', 'auto', 'dontAsk', 'bypassPermissions'];
const PERM_LABELS = { default: 'Ask first', acceptEdits: 'Allow edits', plan: 'Plan first', auto: 'Auto', dontAsk:
  'Allowed only', bypassPermissions: 'Bypass' };
const PRESET_LABELS = { catppuccin: 'Catppuccin', oled: 'OLED', 'rose-pine': 'Rosé Pine', gruvbox: 'Gruvbox', nord:
  'Nord', 'material-you': 'Material You' };
const MODEL_TIERS = ['opus', 'sonnet', 'haiku', 'fable'];
const CONTEXT_SIZES = ['200k', '256k', '400k', '1m'];
const PROTOCOLS = ['acp', 'codex'];
let reqSeq = 0;

function makeDraft(cfg) {
  const srv = cfg.server || {}, host = cfg.host || {}, sess = cfg.sessions || {}, th = cfg.theme || {};
  const disp = cfg.dispatcher || {}, models = cfg.models || {}, appr = cfg.approvals || {}, workers = cfg.workers || {};
  const agentsObj = cfg.agents || {}, plugins = cfg.plugins || {}, asr = cfg.asr || {}, asrSrc = asr.sources || {},
    voice = cfg.voice || {};
  const enabled = Array.isArray(plugins.enabled) ? plugins.enabled : [];
  const agents = Object.keys(agentsObj).sort().map((name) => {
    const a = agentsObj[name] || {};
    return {
      name, command: a.command || '', args: Array.isArray(a.args) ? a.args.join(' ') : '',
      protocol: a.protocol || 'acp', model: a.model || '', models: Array.isArray(a.models) ? a.models.join(', ') : '',
    };
  });
  return {
    server: { name: srv.name || '', port: String(srv.port ?? 8417), origin: srv.origin || '', adb: String(srv.adb ??
      5590), web: srv.web !== false },
    host: { about: host.about || 'computer' },
    sessions: { terminal: sess.terminal || '' },
    theme: { preset: th.preset || 'catppuccin', mode: th.mode || 'system', accent: th.accent || '', primary:
      th.primary || '', seed: th.seed || '', name: th.name || '' },
    dispatcher: { harness: String(disp.harness || '').replace(/^acp:/, ''), model: disp.model || '', effort:
      disp.effort || '', cwd: disp.cwd || '~', compact_window: String(disp.compact_window ?? 400000) },
    models: { work: models.work || 'opus', routine: models.routine || 'sonnet', quick: models.quick || 'haiku', context:
      models.context || '1m' },
    approvals: { dispatcher: appr.dispatcher || 'default', shikigami: appr.shikigami || 'default' },
    workers: { harness: String(workers.harness || '').replace(/^acp:/, ''), permissions: workers.permissions ||
      'auto' },
    agents,
    pluginsEnabled: new Set(enabled.filter((p) => BUILTIN_PLUGINS.includes(p))),
    extraPlugins: enabled.filter((p) => !BUILTIN_PLUGINS.includes(p)).join(', '),
    asr: {
      mode: asr.mode || 'transcribe', google_model: asr.google_model || '', model: asr.model || '', fallback:
        asr.fallback || '',
      language: asr.language || 'en', vocab_max: String(asr.vocab_max ?? 100), zdr: !!asr.zdr,
      sources: { chat: asrSrc.chat !== false, names: asrSrc.names !== false, board: asrSrc.board !== false, window:
        asrSrc.window !== false, draft: asrSrc.draft !== false, auto: asrSrc.auto !== false },
    },
    voice: {
      on: !!voice.on, native_audio: !!voice.native_audio, audio_speed: String(voice.audio_speed ?? 1.0),
        default_language: voice.default_language || 'en',
      google_tts_model: voice.google_tts_model || '', google_tts_voice: voice.google_tts_voice || '',
        google_tts_instructions: voice.google_tts_instructions || '',
      tts_model: voice.tts_model || '', tts_voice: voice.tts_voice || '', tts_instructions: voice.tts_instructions ||
        '',
      heygen_voice: voice.heygen_voice || '', tts_fallback: voice.tts_fallback !== false,
    },
  };
}

const intField = (raw, label) => {
  const n = Number(String(raw).trim());
  if (!Number.isInteger(n)) throw new Error(`${label} must be an integer`);
  return n;
};
const numField = (raw, label) => {
  const n = Number(String(raw).trim());
  if (!Number.isFinite(n)) throw new Error(`${label} must be a number`);
  return n;
};

function draftToPayload(d) {
  const agents = {};
  for (const a of d.agents) {
    const name = a.name.trim();
    if (!name) throw new Error('Agent name is required');
    agents[name] = {
      command: a.command.trim(), args: a.args.trim() ? a.args.trim().split(/\s+/) : [],
      protocol: a.protocol || 'acp', model: a.model.trim(), models: a.models.split(',').map((s) => s.trim()).filter(
        Boolean),
    };
  }
  const enabled = [...BUILTIN_PLUGINS.filter((p) => d.pluginsEnabled.has(p))];
  for (const extra of d.extraPlugins.split(',').map((s) => s.trim()).filter(Boolean)) if (!enabled.includes(
    extra)) enabled.push(extra);
  return {
    config: {
      server: { name: d.server.name.trim(), port: intField(d.server.port, '[server] port'), origin:
        d.server.origin.trim(), adb: intField(d.server.adb, '[server] adb'), web: !!d.server.web },
      host: { about: d.host.about.trim() },
      sessions: { terminal: d.sessions.terminal.trim() },
      theme: { preset: d.theme.preset, mode: d.theme.mode, accent: d.theme.accent.trim(), primary: d.theme.primary.trim(
        ), seed: d.theme.seed.trim(), name: d.theme.name.trim() },
      dispatcher: { harness: d.dispatcher.harness.trim(), model: d.dispatcher.model.trim(), effort: d.dispatcher.effort,
        cwd: d.dispatcher.cwd.trim(), compact_window: intField(d.dispatcher.compact_window,
        '[dispatcher] compact_window') },
      models: { ...d.models },
      approvals: { ...d.approvals },
      workers: { harness: d.workers.harness.trim(), permissions: d.workers.permissions || 'auto' },
      agents,
      plugins: { enabled },
      asr: {
        mode: d.asr.mode, google_model: d.asr.google_model.trim(), model: d.asr.model.trim(), fallback:
          d.asr.fallback.trim(),
        language: d.asr.language.trim(), vocab_max: intField(d.asr.vocab_max, '[asr] vocab_max'), zdr: !!d.asr.zdr,
          sources: { ...d.asr.sources },
      },
      voice: {
        on: !!d.voice.on, native_audio: !!d.voice.native_audio, audio_speed: numField(d.voice.audio_speed,
          '[voice] audio_speed'),
        default_language: d.voice.default_language.trim(), google_tts_model: d.voice.google_tts_model.trim(),
          google_tts_voice: d.voice.google_tts_voice.trim(),
        google_tts_instructions: d.voice.google_tts_instructions.trim(), tts_model: d.voice.tts_model.trim(), tts_voice:
          d.voice.tts_voice.trim(),
        tts_instructions: d.voice.tts_instructions.trim(), heygen_voice: d.voice.heygen_voice.trim(), tts_fallback:
          !!d.voice.tts_fallback,
      },
    },
  };
}

const getPath = (o, p) => p.split('.').reduce((x, k) => x?.[k], o);
function setPath(o, p, v) {
  const ks = p.split('.');
  let x = o;
  for (let i = 0; i < ks.length - 1; i++) x = x[ks[i]];
  x[ks[ks.length - 1]] = v;
}

function field(d, desc, markForm) {
  const val = getPath(d, desc.path);
  if (desc.toggle) {
    const cb = h('input', { type: 'checkbox', checked: !!val });
    cb.addEventListener('change', () => { setPath(d, desc.path, cb.checked); markForm(); });
    return h('label', { class: 'cfg-toggle' }, h('span', null, desc.label), cb);
  }
  if (desc.select) {
    const sel = h('select', { class: 'cfg-in' });
    for (const opt of desc.select) sel.append(h('option', { value: opt, selected: opt === val }, desc.labelOf ?
      desc.labelOf(opt) : opt));
    sel.addEventListener('change', () => { setPath(d, desc.path, sel.value); markForm(); });
    return h('label', { class: 'cfg-field' }, h('span', { class: 'cfg-lbl' }, desc.label), sel);
  }
  const inp = h('input', { class: 'cfg-in', type: desc.type || 'text', value: val ?? '', placeholder:
    desc.placeholder || '' });
  inp.addEventListener('input', () => { setPath(d, desc.path, inp.value); markForm(); });
  return h('label', { class: 'cfg-field' }, h('span', { class: 'cfg-lbl' }, desc.label), inp);
}

function sectionBox(title, id, openSecs, buildBody) {
  const det = h('details', { class: 'cfg-sec', open: openSecs.has(id) });
  const sum = h('summary', { class: 'cfg-sum sl' }, h('span', null, title), h('span', { class: 'cfg-tog', 'aria-hidden':
    'true' }));
  det.addEventListener('toggle', () => { if (det.open) openSecs.add(id); else openSecs.delete(id); });
  const body = h('div', { class: 'cfg-body' });
  buildBody(body);
  det.append(sum, body);
  return det;
}

function harnessOptions(d, current) {
  const seen = new Set(['']), opts = [''];
  for (const h of harnessItems()) if (h.id && !seen.has(h.id)) { seen.add(h.id); opts.push(h.id); }
  for (const a of d.agents) {
    const id = a.name.trim().replace(/^acp:/, '');
    if (id && !seen.has(id)) { seen.add(id); opts.push(id); }
  }
  const cur = String(current || '').replace(/^acp:/, '');
  if (cur && !seen.has(cur)) opts.push(cur);
  return opts;
}

const ASR_FIELDS = [
  ['Mic mode', 'asr.mode', { select: ['transcribe', 'voice_note'] }],
  ['Google live model', 'asr.google_model'], ['Transcription model', 'asr.model'], ['Fallback model', 'asr.fallback'],
  ['Language', 'asr.language'], ['Vocabulary limit (0-1000)', 'asr.vocab_max'],
  ['Zero-data-retention providers only', 'asr.zdr', { toggle: true }],
  ['Context: chat', 'asr.sources.chat', { toggle: true }], ['Context: names', 'asr.sources.names', { toggle: true }],
  ['Context: board', 'asr.sources.board', { toggle: true }], ['Context: window', 'asr.sources.window', { toggle:
    true }],
  ['Context: draft', 'asr.sources.draft', { toggle: true }], ['Context: auto', 'asr.sources.auto', { toggle: true }],
];
const VOICE_FIELDS = [
  ['Enable voice mode', 'voice.on', { toggle: true }], ['Native audio (zero ASR)', 'voice.native_audio', { toggle:
    true }],
  ['Audio speed (0.5-1.5)', 'voice.audio_speed'], ['Default language', 'voice.default_language'],
  ['Google TTS model', 'voice.google_tts_model'], ['Google TTS voice', 'voice.google_tts_voice'],
    ['Google TTS instructions', 'voice.google_tts_instructions'],
  ['OpenRouter TTS model', 'voice.tts_model'], ['OpenRouter TTS voice', 'voice.tts_voice'],
    ['OpenRouter TTS instructions', 'voice.tts_instructions'],
  ['HeyGen voice', 'voice.heygen_voice'], ['TTS fallback on OpenRouter', 'voice.tts_fallback', { toggle: true }],
];

export async function openServerConfig() {
  const req = ++reqSeq;
  const data = await getJSON('api/config');
  if (!data || req !== reqSeq || S.tab !== 'settings' || (sheetOpen() && sheet.view !== 'config')) return;
  const state = {
    mode: 'form', openSecs: new Set(['server']), baseCfg: data.config || {}, draft: makeDraft(data.config || {}),
    toml: data.toml || '', serverToml: data.toml || '', meta: data.meta || {},
    dirtyForm: false, dirtyToml: false, saving: false, error: null, savedLive: false, restartRequired: false, changed:
      [],
  };
  const markForm = () => { state.dirtyForm = true; state.savedLive = false; };
  const isDirty = () => state.dirtyForm || state.dirtyToml;

  function render({ scrollTop: keepScroll = true } = {}) {
    const prevScroll = keepScroll ? sheet.body.scrollTop : 0;
    const nodes = [h('h2', { class: 'list' }, 'Server config')];
    if (state.meta.config_path) nodes.push(h('code', { class: 'cfg-path' }, state.meta.config_path));
    const redacted = Array.isArray(state.meta.redacted) ? state.meta.redacted.length : 0;
    const redactedMsg = `${redacted} secret ${redacted === 1 ? 'field remains' : 'fields remain'} on disk and `
      + `${redacted === 1 ? 'is' : 'are'} never shown or modified here.`;
    const secretNote = 'Secret files and keys are never shown or modified here.';
    nodes.push(h('p', { class: 'usage-note' }, redacted ? redactedMsg : secretNote));
    if (state.restartRequired) {
      const list = state.changed.length ? ` (${state.changed.join(', ')})` : '';
      nodes.push(h('div', { class: 'cfg-banner warn' }, h('b', null, 'Restart required'), h('span', null,
        `Saved configuration${list}. Restart the server to apply changes.`)));
    } else if (state.savedLive) {
      nodes.push(h('div', { class: 'cfg-banner ok' }, h('b', null, state.changed.length ? 'Saved and applied live' :
        'No changes to save')));
    }
    if (state.error) nodes.push(h('div', { class: 'cfg-banner err' }, h('b', null, 'Could not save'), h('span', null,
      state.error)));

    const modeSeg = segmented({
      values: ['form', 'toml'], value: state.mode, labelOf: (m) => (m === 'form' ? 'Form' : 'Raw TOML'), ariaLabel:
        'Editor mode', cls: 'tseg',
      onChange: async (m) => {
        if (isDirty()) {
          const ok = await ask({ headline: 'Switch editor mode?', body: 'Unsaved edits in this tab will be discarded.',
            confirm: 'Switch', danger: true });
          if (!ok) { render({ scrollTop: false }); return; }
          state.draft = makeDraft(state.baseCfg);
          state.toml = state.serverToml;
          state.dirtyForm = false;
          state.dirtyToml = false;
        }
        state.error = null;
        state.mode = m;
        render({ scrollTop: false });
      },
    });
    nodes.push(h('div', { class: 'trow' }, modeSeg));

    if (state.mode === 'toml') {
      nodes.push(h('p', { class: 'usage-note' },
        'Non-secret sections only. Comments and secret fields on disk are preserved.'));
      const ta = h('textarea', { class: 'cfg-toml', rows: 16, spellcheck: false, 'aria-label': 'Raw TOML configuration',
        value: state.toml });
      ta.addEventListener('input', () => { state.toml = ta.value; state.dirtyToml = true; state.savedLive = false; });
      nodes.push(ta);
    } else {
      const d = state.draft;
      const fields = (list) => list.map(([label, path, opts]) => field(d, { label, path, ...(opts || {}) }, markForm));
      nodes.push(sectionBox('Server & branding', 'server', state.openSecs, (b) => b.append(...fields([
        ['Brand name', 'server.name', { placeholder: 'seimei' }], ['Port', 'server.port', { placeholder: '8417' }],
        ['Origin', 'server.origin', { placeholder: 'https://...' }], ['Watch ADB port (0 to disable)', 'server.adb', {
          placeholder: '5590' }],
        ['Host description', 'host.about', { placeholder: 'computer' }], ['Session terminal command',
          'sessions.terminal', { placeholder: 'auto' }],
        ['Serve web & phone API', 'server.web', { toggle: true }],
      ]))));
      nodes.push(sectionBox('Theme (applies live)', 'theme', state.openSecs, (b) => b.append(...fields([
        ['Preset', 'theme.preset', { select: THEME_PRESETS, labelOf: (v) => PRESET_LABELS[v] || v }],
        ['Default mode', 'theme.mode', { select: THEME_MODES, labelOf: (v) => v[0].toUpperCase() + v.slice(1) }],
        ['Accent (name or #RRGGBB)', 'theme.accent', { placeholder: 'mauve' }], ['Primary hex (#RRGGBB)',
          'theme.primary', { placeholder: '#cba6f7' }],
        ['Material You seed (#RRGGBB)', 'theme.seed', { placeholder: '#6750a4' }], ['Custom theme name', 'theme.name', {
          placeholder: 'Custom' }],
      ]))));
      nodes.push(sectionBox('Dispatcher & models', 'dispatcher', state.openSecs, (b) => b.append(...fields([
        ['Dispatcher harness', 'dispatcher.harness', { select: harnessOptions(d, d.dispatcher.harness), labelOf: (v) =>
          (v ? harnessLabel(v) : 'Default') }],
        ['Dispatcher model', 'dispatcher.model', { placeholder: 'uses work model' }],
        ['Reasoning effort', 'dispatcher.effort', { select: EFFORTS, labelOf: (v) => v || 'Default' }],
        ['Working directory', 'dispatcher.cwd', { placeholder: '~' }], ['Compact window (tokens)',
          'dispatcher.compact_window', { placeholder: '400000' }],
        ['Work model', 'models.work', { select: MODEL_TIERS }], ['Routine model', 'models.routine', { select:
          MODEL_TIERS }],
        ['Quick model', 'models.quick', { select: MODEL_TIERS }], ['Max context', 'models.context', { select:
          CONTEXT_SIZES }],
        ['Dispatcher approvals', 'approvals.dispatcher', { select: PERM_MODES, labelOf: (v) => PERM_LABELS[v] || v }],
        ['Worker permissions', 'workers.permissions', { select: WORKER_PERMS, labelOf: (v) => WORKER_PERM_LABELS[v] ||
          v }],
      ]))));
      nodes.push(sectionBox('Agents & workers', 'agents', state.openSecs, (b) => {
        b.append(field(d, { label: 'Default worker harness', path: 'workers.harness', select: harnessOptions(d,
          d.workers.harness), labelOf: (v) => (v ? harnessLabel(v) : 'Default') }, markForm));
        d.agents.forEach((a, idx) => {
          const rm = button('btn text danger sl', { onClick: () => { d.agents.splice(idx, 1); markForm(); render(); } },
            'Remove');
          const card = h('div', { class: 'cfg-sub' }, h('div', { class: 'cfg-sub-hd' }, h('b', null, a.name ||
            'New agent'), rm));
          const af = (label, key, opts = {}) => field(a, { label, path: key, ...opts }, markForm);
          card.append(af('Name', 'name', { placeholder: 'agent' }), af('Command', 'command', { placeholder: 'dsh' }),
            af('Arguments (space-separated)', 'args', { placeholder: '--profile acp' }), af('Protocol', 'protocol', {
              select: PROTOCOLS }),
            af('Default model', 'model'), af('Models (comma-separated)', 'models'));
          b.append(card);
        });
        b.append(button('btn tonal sl', { onClick: () => { d.agents.push({ name: '', command: '', args: '', protocol:
          'acp', model: '', models: '' }); state.openSecs.add('agents'); markForm(); render(); } }, 'Add agent'));
      }));
      nodes.push(sectionBox('Plugins', 'plugins', state.openSecs, (b) => {
        const chips = h('div', { class: 'cfg-chips' });
        for (const p of BUILTIN_PLUGINS) {
          const on = d.pluginsEnabled.has(p);
          const chip = button(`cfg-chip sl${on ? ' on' : ''}`, {
            'aria-pressed': String(on),
            onClick: () => {
              if (d.pluginsEnabled.has(p)) d.pluginsEnabled.delete(p);
              else d.pluginsEnabled.add(p);
              const active = d.pluginsEnabled.has(p);
              chip.classList.toggle('on', active);
              chip.setAttribute('aria-pressed', String(active));
              markForm();
            },
          }, p);
          chips.append(chip);
        }
        b.append(chips, field(d, { label: 'Extra external plugins (comma-separated)', path: 'extraPlugins' },
          markForm));
      }));
      nodes.push(sectionBox('Dictation & Voice', 'asr_voice', state.openSecs, (b) => b.append(
        h('h3', { class: 'cfg-subh' }, 'Dictation'), ...fields(ASR_FIELDS),
        h('h3', { class: 'cfg-subh' }, 'Voice calls'), ...fields(VOICE_FIELDS))));
    }

    const reload = button('btn text sl', {
      disabled: state.saving,
      onClick: async () => {
        if (isDirty() && !await ask({ headline: 'Discard unsaved changes?', body: 'Reloading will revert your edits.',
          confirm: 'Discard', danger: true })) return;
        sheet.beforeClose = null;
        openServerConfig();
      },
    }, 'Reload');
    const save = button('btn filled sl', {
      disabled: state.saving,
      onClick: async () => {
        state.error = null;
        state.savedLive = false;
        let body;
        try { body = state.mode === 'toml' ? { toml: state.toml } : draftToPayload(state.draft); }
        catch (e) { state.error = e.message; render({ scrollTop: false }); return; }
        state.saving = true;
        render();
        try {
          const res = await putJSON('api/config', body);
          if (!res) return;
          state.baseCfg = res.config || {};
          state.draft = makeDraft(state.baseCfg);
          state.toml = res.toml || '';
          state.serverToml = state.toml;
          state.dirtyForm = false;
          state.dirtyToml = false;
          state.meta = res.meta || state.meta;
          state.changed = Array.isArray(res.changed) ? res.changed : [];
          if (res.restart_required) state.restartRequired = true;
          else state.savedLive = true;
          if (state.changed.some((k) => k === 'theme' || k.startsWith('theme.'))) {
            const fresh = await getJSON('api/auth/me');
            if (fresh) applyServerTheme(fresh.theme || null);
          }
          snack(res.restart_required ? 'Saved (restart required)' : 'Config saved');
        } catch (e) { state.error = e.message || 'Could not save config'; }
        finally { state.saving = false; if (sheet.view === 'config') render({ scrollTop: false }); }
      },
    }, state.saving ? 'Saving…' : 'Save');
    nodes.push(h('div', { class: 'cfg-acts' }, reload, save));
    sheet.body.replaceChildren(...nodes);
    sheet.body.scrollTop = prevScroll;
  }

  render({ scrollTop: false });
  showSheet('config');
  sheet.beforeClose = () => (!isDirty() ? true
    : ask({ headline: 'Discard unsaved changes?', body: 'Your edits to server config have not been saved.', confirm:
      'Discard', danger: true }));
}
