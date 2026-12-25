// Server config sheet: inspect and save non-secret config.toml sections from Settings.
import { S, el, getJSON, toLogin, snack, ask, EFFORTS as EFFORT_LEVELS } from './util.js';
import { sheet, sheetOpen, showSheet } from './sheet.js';
import { applyServerTheme } from './theme.js';

const BUILTIN_PLUGINS = ['desktop', 'browser', 'music', 'queue', 'watch', 'peers'];
const THEME_PRESETS = ['catppuccin', 'rose-pine', 'gruvbox', 'nord', 'material-you'];
const THEME_MODES = ['system', 'light', 'dark'];
const EFFORTS = ['', ...EFFORT_LEVELS];
const PERM_MODES = ['default', 'acceptEdits', 'plan', 'auto', 'dontAsk', 'bypassPermissions'];
const PERM_LABELS = {
  default: 'Ask first',
  acceptEdits: 'Allow edits',
  plan: 'Plan first',
  auto: 'Auto',
  dontAsk: 'Allowed only',
  bypassPermissions: 'Bypass',
};
const PRESET_LABELS = {
  catppuccin: 'Catppuccin',
  'rose-pine': 'Rosé Pine',
  gruvbox: 'Gruvbox',
  nord: 'Nord',
  'material-you': 'Material You',
};
const MODEL_TIERS = ['opus', 'sonnet', 'haiku', 'fable'];
const CONTEXT_SIZES = ['200k', '256k', '400k', '1m'];
const PROTOCOLS = ['acp', 'codex'];
const VOICE_ENGINES = ['phonic', 'direct'];
const TURN_TAKING = ['eager', 'patient'];
const INTELLIGENCE = ['standard', 'high'];

let reqSeq = 0;

async function putConfig(body) {
  const r = await fetch('api/config', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (r.status === 401) {
    toLogin();
    return null;
  }
  const data = await r.json().catch(() => null);
  if (!r.ok) {
    const msg = data?.error || `Save failed (${r.status})`;
    throw new Error(msg);
  }
  return data;
}

function makeDraft(cfg) {
  const srv = cfg.server || {};
  const host = cfg.host || {};
  const sess = cfg.sessions || {};
  const th = cfg.theme || {};
  const disp = cfg.dispatcher || {};
  const models = cfg.models || {};
  const appr = cfg.approvals || {};
  const workers = cfg.workers || {};
  const agentsObj = cfg.agents || {};
  const plugins = cfg.plugins || {};
  const asr = cfg.asr || {};
  const asrSrc = asr.sources || {};
  const voice = cfg.voice || {};

  const enabled = Array.isArray(plugins.enabled) ? plugins.enabled : [];
  const agents = Object.keys(agentsObj).sort().map((name) => {
    const a = agentsObj[name] || {};
    return {
      name,
      command: a.command || '',
      args: Array.isArray(a.args) ? a.args.join(' ') : '',
      protocol: a.protocol || 'acp',
      model: a.model || '',
      models: Array.isArray(a.models) ? a.models.join(', ') : '',
    };
  });

  return {
    server: {
      name: srv.name || '',
      port: String(srv.port ?? 8417),
      origin: srv.origin || '',
      adb: String(srv.adb ?? 5590),
      web: srv.web !== false,
    },
    host: { about: host.about || 'computer' },
    sessions: { terminal: sess.terminal || '' },
    theme: {
      preset: th.preset || 'catppuccin',
      mode: th.mode || 'system',
      accent: th.accent || '',
      primary: th.primary || '',
      seed: th.seed || '',
      name: th.name || '',
    },
    dispatcher: {
      harness: disp.harness || '',
      model: disp.model || '',
      effort: disp.effort || '',
      cwd: disp.cwd || '~',
      compact_window: String(disp.compact_window ?? 400000),
    },
    models: {
      work: models.work || 'opus',
      routine: models.routine || 'sonnet',
      quick: models.quick || 'haiku',
      context: models.context || '1m',
    },
    approvals: {
      dispatcher: appr.dispatcher || 'default',
      shikigami: appr.shikigami || 'default',
    },
    workers: { harness: workers.harness || '' },
    agents,
    pluginsEnabled: new Set(enabled.filter((p) => BUILTIN_PLUGINS.includes(p))),
    extraPlugins: enabled.filter((p) => !BUILTIN_PLUGINS.includes(p)).join(', '),
    asr: {
      mode: asr.mode || 'transcribe',
      google_model: asr.google_model || '',
      model: asr.model || '',
      fallback: asr.fallback || '',
      language: asr.language || 'en',
      vocab_max: String(asr.vocab_max ?? 100),
      zdr: !!asr.zdr,
      sources: {
        chat: asrSrc.chat !== false,
        names: asrSrc.names !== false,
        board: asrSrc.board !== false,
        window: asrSrc.window !== false,
        draft: asrSrc.draft !== false,
        auto: asrSrc.auto !== false,
      },
    },
    voice: {
      on: !!voice.on,
      engine: voice.engine || 'phonic',
      native_audio: !!voice.native_audio,
      voice: voice.voice || '',
      turn_taking: voice.turn_taking || 'eager',
      intelligence_level: voice.intelligence_level || 'standard',
      audio_speed: String(voice.audio_speed ?? 1.0),
      default_language: voice.default_language || 'en',
      idle: String(voice.idle ?? 300),
      google_tts_model: voice.google_tts_model || '',
      google_tts_voice: voice.google_tts_voice || '',
      google_tts_instructions: voice.google_tts_instructions || '',
      tts_model: voice.tts_model || '',
      tts_voice: voice.tts_voice || '',
      tts_instructions: voice.tts_instructions || '',
      heygen_voice: voice.heygen_voice || '',
      tts_fallback: voice.tts_fallback !== false,
    },
  };
}

function intField(raw, label) {
  const n = Number(String(raw).trim());
  if (!Number.isInteger(n)) throw new Error(`${label} must be an integer`);
  return n;
}

function numField(raw, label) {
  const n = Number(String(raw).trim());
  if (!Number.isFinite(n)) throw new Error(`${label} must be a number`);
  return n;
}

function draftToPayload(d) {
  const agents = {};
  for (const a of d.agents) {
    const name = a.name.trim();
    if (!name) throw new Error('Agent name is required');
    agents[name] = {
      command: a.command.trim(),
      args: a.args.trim() ? a.args.trim().split(/\s+/) : [],
      protocol: a.protocol || 'acp',
      model: a.model.trim(),
      models: a.models.split(',').map((s) => s.trim()).filter(Boolean),
    };
  }
  const enabled = [...BUILTIN_PLUGINS.filter((p) => d.pluginsEnabled.has(p))];
  for (const extra of d.extraPlugins.split(',').map((s) => s.trim()).filter(Boolean)) {
    if (!enabled.includes(extra)) enabled.push(extra);
  }
  return {
    config: {
      server: {
        name: d.server.name.trim(),
        port: intField(d.server.port, '[server] port'),
        origin: d.server.origin.trim(),
        adb: intField(d.server.adb, '[server] adb'),
        web: !!d.server.web,
      },
      host: { about: d.host.about.trim() },
      sessions: { terminal: d.sessions.terminal.trim() },
      theme: {
        preset: d.theme.preset,
        mode: d.theme.mode,
        accent: d.theme.accent.trim(),
        primary: d.theme.primary.trim(),
        seed: d.theme.seed.trim(),
        name: d.theme.name.trim(),
      },
      dispatcher: {
        harness: d.dispatcher.harness.trim(),
        model: d.dispatcher.model.trim(),
        effort: d.dispatcher.effort,
        cwd: d.dispatcher.cwd.trim(),
        compact_window: intField(d.dispatcher.compact_window, '[dispatcher] compact_window'),
      },
      models: { ...d.models },
      approvals: { ...d.approvals },
      workers: { harness: d.workers.harness.trim() },
      agents,
      plugins: { enabled },
      asr: {
        mode: d.asr.mode,
        google_model: d.asr.google_model.trim(),
        model: d.asr.model.trim(),
        fallback: d.asr.fallback.trim(),
        language: d.asr.language.trim(),
        vocab_max: intField(d.asr.vocab_max, '[asr] vocab_max'),
        zdr: !!d.asr.zdr,
        sources: { ...d.asr.sources },
      },
      voice: {
        on: !!d.voice.on,
        engine: d.voice.engine,
        native_audio: !!d.voice.native_audio,
        voice: d.voice.voice.trim(),
        turn_taking: d.voice.turn_taking,
        intelligence_level: d.voice.intelligence_level,
        audio_speed: numField(d.voice.audio_speed, '[voice] audio_speed'),
        default_language: d.voice.default_language.trim(),
        idle: intField(d.voice.idle, '[voice] idle'),
        google_tts_model: d.voice.google_tts_model.trim(),
        google_tts_voice: d.voice.google_tts_voice.trim(),
        google_tts_instructions: d.voice.google_tts_instructions.trim(),
        tts_model: d.voice.tts_model.trim(),
        tts_voice: d.voice.tts_voice.trim(),
        tts_instructions: d.voice.tts_instructions.trim(),
        heygen_voice: d.voice.heygen_voice.trim(),
        tts_fallback: !!d.voice.tts_fallback,
      },
    },
  };
}

function fieldInput(label, value, onInput, { placeholder = '', type = 'text' } = {}) {
  const wrap = el('label', 'cfg-field');
  wrap.append(el('span', 'cfg-lbl', label));
  const inp = el('input', 'cfg-in');
  inp.type = type;
  inp.value = value ?? '';
  if (placeholder) inp.placeholder = placeholder;
  inp.addEventListener('input', () => onInput(inp.value));
  wrap.append(inp);
  return wrap;
}

function fieldSelect(label, value, options, onChange, labelOf = (v) => v) {
  const wrap = el('label', 'cfg-field');
  wrap.append(el('span', 'cfg-lbl', label));
  const sel = el('select', 'cfg-in');
  for (const opt of options) {
    const o = el('option', null, labelOf(opt));
    o.value = opt;
    if (opt === value) o.selected = true;
    sel.append(o);
  }
  sel.addEventListener('change', () => onChange(sel.value));
  wrap.append(sel);
  return wrap;
}

function fieldToggle(label, checked, onChange) {
  const row = el('label', 'cfg-toggle');
  const cb = el('input');
  cb.type = 'checkbox';
  cb.checked = !!checked;
  cb.addEventListener('change', () => onChange(cb.checked));
  row.append(el('span', null, label), cb);
  return row;
}

function sectionBox(title, id, openSecs, buildBody) {
  const det = el('details', 'cfg-sec');
  if (openSecs.has(id)) det.open = true;
  const sum = el('summary', 'cfg-sum sl');
  const tog = el('span', 'cfg-tog');
  tog.setAttribute('aria-hidden', 'true');
  sum.append(el('span', null, title), tog);
  det.addEventListener('toggle', () => {
    if (det.open) openSecs.add(id);
    else openSecs.delete(id);
  });
  const body = el('div', 'cfg-body');
  buildBody(body);
  det.append(sum, body);
  return det;
}

function tomlVal(v) {
  if (typeof v === 'boolean' || typeof v === 'number') return String(v);
  if (Array.isArray(v)) return `[${v.map((x) => JSON.stringify(String(x))).join(', ')}]`;
  return JSON.stringify(String(v ?? ''));
}

function draftToToml(d) {
  const c = draftToPayload(d).config;
  const out = [];
  const sec = (name, obj) => {
    out.push(`[${name}]`);
    for (const [k, v] of Object.entries(obj)) {
      if (v === '' || (Array.isArray(v) && !v.length)) continue;
      out.push(`${k} = ${tomlVal(v)}`);
    }
    out.push('');
  };
  sec('server', c.server);
  sec('host', c.host);
  if (c.sessions.terminal) sec('sessions', c.sessions);
  sec('theme', c.theme);
  sec('dispatcher', c.dispatcher);
  sec('models', c.models);
  sec('approvals', c.approvals);
  if (c.workers.harness) sec('workers', c.workers);
  for (const [name, a] of Object.entries(c.agents)) sec(`agents.${name}`, a);
  sec('plugins', c.plugins);
  const { sources, ...asrRest } = c.asr;
  sec('asr', asrRest);
  sec('asr.sources', sources);
  sec('voice', c.voice);
  return out.join('\n').trim() + '\n';
}

function parseTomlValue(raw) {
  const s = raw.trim();
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (s.startsWith('"') && s.endsWith('"')) {
    try { return JSON.parse(s); } catch { return s.slice(1, -1); }
  }
  if (s.startsWith("'") && s.endsWith("'")) return s.slice(1, -1);
  if (s.startsWith('[') && s.endsWith(']')) {
    const inner = s.slice(1, -1).trim();
    if (!inner) return [];
    return inner.split(',').map((p) => String(parseTomlValue(p.trim()))).filter(Boolean);
  }
  const n = Number(s);
  return Number.isFinite(n) && s !== '' ? n : s;
}

function tomlToDraft(text, fallbackCfg) {
  const cfg = structuredClone(fallbackCfg || {});
  let cur = cfg;
  for (const rawLine of String(text || '').split(/\r?\n/)) {
    const line = rawLine.replace(/#.*$/, '').trim();
    if (!line) continue;
    const mSec = line.match(/^\[([^\]]+)\]$/);
    if (mSec) {
      cur = cfg;
      for (const part of mSec[1].split('.').map((p) => p.trim())) {
        if (!cur[part] || typeof cur[part] !== 'object') cur[part] = {};
        cur = cur[part];
      }
      continue;
    }
    const eq = line.indexOf('=');
    if (eq > 0) {
      const k = line.slice(0, eq).trim();
      const v = parseTomlValue(line.slice(eq + 1));
      cur[k] = v;
    }
  }
  return makeDraft(cfg);
}

export async function openServerConfig() {
  const req = ++reqSeq;
  const data = await getJSON('api/config');
  if (!data || req !== reqSeq || S.tab !== 'settings' || (sheetOpen() && sheet.view !== 'config')) return;

  const state = {
    mode: 'form',
    openSecs: new Set(['server']),
    baseCfg: data.config || {},
    draft: makeDraft(data.config || {}),
    toml: data.toml || '',
    meta: data.meta || {},
    dirtyForm: false,
    dirtyToml: false,
    saving: false,
    error: null,
    savedLive: false,
    restartRequired: false,
    changed: [],
  };
  const markForm = () => { state.dirtyForm = true; state.savedLive = false; };
  const isDirty = () => state.dirtyForm || state.dirtyToml;

  function render({ scrollTop: keepScroll = true } = {}) {
    const prevScroll = keepScroll ? sheet.body.scrollTop : 0;
    const nodes = [el('h2', 'list', 'Server config')];

    if (state.meta.config_path) {
      nodes.push(el('code', 'cfg-path', state.meta.config_path));
    }
    const redacted = Array.isArray(state.meta.redacted) ? state.meta.redacted.length : 0;
    nodes.push(el('p', 'usage-note', redacted
      ? `${redacted} secret ${redacted === 1 ? 'field remains' : 'fields remain'} on disk and ${redacted === 1 ? 'is' : 'are'} never shown or modified here.`
      : 'Secret files and keys are never shown or modified here.'));

    if (state.restartRequired) {
      const b = el('div', 'cfg-banner warn');
      const list = state.changed.length ? ` (${state.changed.join(', ')})` : '';
      b.append(el('b', null, 'Restart required'),
        el('span', null, `Saved configuration${list}. Restart the server to apply changes.`));
      nodes.push(b);
    } else if (state.savedLive) {
      const b = el('div', 'cfg-banner ok');
      b.append(el('b', null, state.changed.length ? 'Saved and applied live' : 'No changes to save'));
      nodes.push(b);
    }
    if (state.error) {
      const b = el('div', 'cfg-banner err');
      b.append(el('b', null, 'Could not save'), el('span', null, state.error));
      nodes.push(b);
    }

    // Form vs Raw TOML toggle with two-way draft sync.
    const seg = el('div', 'tseg');
    seg.setAttribute('role', 'radiogroup');
    seg.setAttribute('aria-label', 'Editor mode');
    for (const [m, label] of [['form', 'Form'], ['toml', 'Raw TOML']]) {
      const btn = el('button', `sl${state.mode === m ? ' on' : ''}`, label);
      btn.type = 'button';
      btn.setAttribute('role', 'radio');
      btn.setAttribute('aria-checked', String(state.mode === m));
      btn.addEventListener('click', () => {
        if (state.mode === m) return;
        state.error = null;
        if (m === 'toml' && state.dirtyForm) {
          try {
            state.toml = draftToToml(state.draft);
            state.dirtyToml = true;
            state.dirtyForm = false;
          } catch (e) {
            state.error = e.message;
            render({ scrollTop: false });
            return;
          }
        } else if (m === 'form' && state.dirtyToml) {
          state.draft = tomlToDraft(state.toml, state.baseCfg);
          state.dirtyForm = true;
          state.dirtyToml = false;
        }
        state.mode = m;
        render({ scrollTop: false });
      });
      seg.append(btn);
    }
    const modeRow = el('div', 'trow');
    modeRow.append(seg);
    nodes.push(modeRow);

    if (state.mode === 'toml') {
      nodes.push(el('p', 'usage-note', 'Non-secret sections only. Comments and secret fields on disk are preserved.'));
      const ta = el('textarea', 'cfg-toml');
      ta.rows = 16;
      ta.spellcheck = false;
      ta.value = state.toml;
      ta.setAttribute('aria-label', 'Raw TOML configuration');
      ta.addEventListener('input', () => { state.toml = ta.value; state.dirtyToml = true; state.savedLive = false; });
      nodes.push(ta);
    } else {
      const d = state.draft;

      nodes.push(sectionBox('Server & branding', 'server', state.openSecs, (b) => {
        b.append(
          fieldInput('Brand name', d.server.name, (v) => { d.server.name = v; markForm(); }, { placeholder: 'seimei' }),
          fieldInput('Port', d.server.port, (v) => { d.server.port = v; markForm(); }, { placeholder: '8417' }),
          fieldInput('Origin', d.server.origin, (v) => { d.server.origin = v; markForm(); }, { placeholder: 'https://...' }),
          fieldInput('Watch ADB port (0 to disable)', d.server.adb, (v) => { d.server.adb = v; markForm(); }, { placeholder: '5590' }),
          fieldInput('Host description', d.host.about, (v) => { d.host.about = v; markForm(); }, { placeholder: 'computer' }),
          fieldInput('Session terminal command', d.sessions.terminal, (v) => { d.sessions.terminal = v; markForm(); }, { placeholder: 'auto' }),
          fieldToggle('Serve web & phone API', d.server.web, (v) => { d.server.web = v; markForm(); }),
        );
      }));

      nodes.push(sectionBox('Theme (applies live)', 'theme', state.openSecs, (b) => {
        b.append(
          fieldSelect('Preset', d.theme.preset, THEME_PRESETS, (v) => { d.theme.preset = v; markForm(); }, (v) => PRESET_LABELS[v] || v),
          fieldSelect('Default mode', d.theme.mode, THEME_MODES, (v) => { d.theme.mode = v; markForm(); }, (v) => v[0].toUpperCase() + v.slice(1)),
          fieldInput('Accent (name or #RRGGBB)', d.theme.accent, (v) => { d.theme.accent = v; markForm(); }, { placeholder: 'mauve' }),
          fieldInput('Primary hex (#RRGGBB)', d.theme.primary, (v) => { d.theme.primary = v; markForm(); }, { placeholder: '#cba6f7' }),
          fieldInput('Material You seed (#RRGGBB)', d.theme.seed, (v) => { d.theme.seed = v; markForm(); }, { placeholder: '#6750a4' }),
          fieldInput('Custom theme name', d.theme.name, (v) => { d.theme.name = v; markForm(); }, { placeholder: 'Custom' }),
        );
      }));

      nodes.push(sectionBox('Dispatcher & models', 'dispatcher', state.openSecs, (b) => {
        b.append(
          fieldInput('Dispatcher harness', d.dispatcher.harness, (v) => { d.dispatcher.harness = v; markForm(); }, { placeholder: 'default or acp:<name>' }),
          fieldInput('Dispatcher model', d.dispatcher.model, (v) => { d.dispatcher.model = v; markForm(); }, { placeholder: 'uses work model' }),
          fieldSelect('Reasoning effort', d.dispatcher.effort, EFFORTS, (v) => { d.dispatcher.effort = v; markForm(); }, (v) => v || 'Default'),
          fieldInput('Working directory', d.dispatcher.cwd, (v) => { d.dispatcher.cwd = v; markForm(); }, { placeholder: '~' }),
          fieldInput('Compact window (tokens)', d.dispatcher.compact_window, (v) => { d.dispatcher.compact_window = v; markForm(); }, { placeholder: '400000' }),
          fieldSelect('Work model', d.models.work, MODEL_TIERS, (v) => { d.models.work = v; markForm(); }),
          fieldSelect('Routine model', d.models.routine, MODEL_TIERS, (v) => { d.models.routine = v; markForm(); }),
          fieldSelect('Quick model', d.models.quick, MODEL_TIERS, (v) => { d.models.quick = v; markForm(); }),
          fieldSelect('Max context', d.models.context, CONTEXT_SIZES, (v) => { d.models.context = v; markForm(); }),
          fieldSelect('Dispatcher approvals', d.approvals.dispatcher, PERM_MODES, (v) => { d.approvals.dispatcher = v; markForm(); }, (v) => PERM_LABELS[v] || v),
          fieldSelect('Shikigami ceiling', d.approvals.shikigami, PERM_MODES, (v) => { d.approvals.shikigami = v; markForm(); }, (v) => PERM_LABELS[v] || v),
        );
      }));

      nodes.push(sectionBox('Agents & workers', 'agents', state.openSecs, (b) => {
        b.append(fieldInput('Default worker harness', d.workers.harness, (v) => { d.workers.harness = v; markForm(); }, { placeholder: 'default or acp:<name>' }));
        d.agents.forEach((a, idx) => {
          const card = el('div', 'cfg-sub');
          const head = el('div', 'cfg-sub-hd');
          head.append(el('b', null, a.name || 'New agent'));
          const rm = el('button', 'btn text danger sl', 'Remove');
          rm.type = 'button';
          rm.addEventListener('click', () => {
            d.agents.splice(idx, 1);
            markForm();
            render();
          });
          head.append(rm);
          card.append(
            head,
            fieldInput('Name', a.name, (v) => { a.name = v; markForm(); }, { placeholder: 'agent' }),
            fieldInput('Command', a.command, (v) => { a.command = v; markForm(); }, { placeholder: 'dsh' }),
            fieldInput('Arguments (space-separated)', a.args, (v) => { a.args = v; markForm(); }, { placeholder: '--profile acp' }),
            fieldSelect('Protocol', a.protocol, PROTOCOLS, (v) => { a.protocol = v; markForm(); }),
            fieldInput('Default model', a.model, (v) => { a.model = v; markForm(); }),
            fieldInput('Models (comma-separated)', a.models, (v) => { a.models = v; markForm(); }),
          );
          b.append(card);
        });
        const add = el('button', 'btn tonal sl', 'Add agent');
        add.type = 'button';
        add.addEventListener('click', () => {
          d.agents.push({ name: '', command: '', args: '', protocol: 'acp', model: '', models: '' });
          state.openSecs.add('agents');
          markForm();
          render();
        });
        b.append(add);
      }));

      nodes.push(sectionBox('Plugins', 'plugins', state.openSecs, (b) => {
        const chips = el('div', 'cfg-chips');
        for (const p of BUILTIN_PLUGINS) {
          const on = d.pluginsEnabled.has(p);
          const chip = el('button', `cfg-chip sl${on ? ' on' : ''}`, p);
          chip.type = 'button';
          chip.setAttribute('aria-pressed', String(on));
          chip.addEventListener('click', () => {
            if (d.pluginsEnabled.has(p)) d.pluginsEnabled.delete(p);
            else d.pluginsEnabled.add(p);
            const active = d.pluginsEnabled.has(p);
            chip.classList.toggle('on', active);
            chip.setAttribute('aria-pressed', String(active));
            markForm();
          });
          chips.append(chip);
        }
        b.append(
          chips,
          fieldInput('Extra external plugins (comma-separated)', d.extraPlugins, (v) => { d.extraPlugins = v; markForm(); }),
        );
      }));

      nodes.push(sectionBox('Dictation & Voice', 'asr_voice', state.openSecs, (b) => {
        b.append(
          el('h3', 'cfg-subh', 'Dictation'),
          fieldSelect('Mic mode', d.asr.mode, ['transcribe', 'voice_note'], (v) => { d.asr.mode = v; markForm(); }),
          fieldInput('Google live model', d.asr.google_model, (v) => { d.asr.google_model = v; markForm(); }),
          fieldInput('Transcription model', d.asr.model, (v) => { d.asr.model = v; markForm(); }),
          fieldInput('Fallback model', d.asr.fallback, (v) => { d.asr.fallback = v; markForm(); }),
          fieldInput('Language', d.asr.language, (v) => { d.asr.language = v; markForm(); }),
          fieldInput('Vocabulary limit (0-1000)', d.asr.vocab_max, (v) => { d.asr.vocab_max = v; markForm(); }),
          fieldToggle('Zero-data-retention providers only', d.asr.zdr, (v) => { d.asr.zdr = v; markForm(); }),
          fieldToggle('Context: chat', d.asr.sources.chat, (v) => { d.asr.sources.chat = v; markForm(); }),
          fieldToggle('Context: names', d.asr.sources.names, (v) => { d.asr.sources.names = v; markForm(); }),
          fieldToggle('Context: board', d.asr.sources.board, (v) => { d.asr.sources.board = v; markForm(); }),
          fieldToggle('Context: window', d.asr.sources.window, (v) => { d.asr.sources.window = v; markForm(); }),
          fieldToggle('Context: draft', d.asr.sources.draft, (v) => { d.asr.sources.draft = v; markForm(); }),
          fieldToggle('Context: auto', d.asr.sources.auto, (v) => { d.asr.sources.auto = v; markForm(); }),
          el('h3', 'cfg-subh', 'Voice calls'),
          fieldToggle('Enable voice mode', d.voice.on, (v) => { d.voice.on = v; markForm(); }),
          fieldSelect('Engine', d.voice.engine, VOICE_ENGINES, (v) => { d.voice.engine = v; markForm(); }),
          fieldToggle('Native audio (zero ASR)', d.voice.native_audio, (v) => { d.voice.native_audio = v; markForm(); }),
          fieldInput('Voice ID', d.voice.voice, (v) => { d.voice.voice = v; markForm(); }),
          fieldSelect('Turn taking', d.voice.turn_taking, TURN_TAKING, (v) => { d.voice.turn_taking = v; markForm(); }),
          fieldSelect('Intelligence', d.voice.intelligence_level, INTELLIGENCE, (v) => { d.voice.intelligence_level = v; markForm(); }),
          fieldInput('Audio speed (0.5-1.5)', d.voice.audio_speed, (v) => { d.voice.audio_speed = v; markForm(); }),
          fieldInput('Default language', d.voice.default_language, (v) => { d.voice.default_language = v; markForm(); }),
          fieldInput('Idle timeout (s)', d.voice.idle, (v) => { d.voice.idle = v; markForm(); }),
          fieldInput('Google TTS model', d.voice.google_tts_model, (v) => { d.voice.google_tts_model = v; markForm(); }),
          fieldInput('Google TTS voice', d.voice.google_tts_voice, (v) => { d.voice.google_tts_voice = v; markForm(); }),
          fieldInput('Google TTS instructions', d.voice.google_tts_instructions, (v) => { d.voice.google_tts_instructions = v; markForm(); }),
          fieldInput('OpenRouter TTS model', d.voice.tts_model, (v) => { d.voice.tts_model = v; markForm(); }),
          fieldInput('OpenRouter TTS voice', d.voice.tts_voice, (v) => { d.voice.tts_voice = v; markForm(); }),
          fieldInput('OpenRouter TTS instructions', d.voice.tts_instructions, (v) => { d.voice.tts_instructions = v; markForm(); }),
          fieldInput('HeyGen voice', d.voice.heygen_voice, (v) => { d.voice.heygen_voice = v; markForm(); }),
          fieldToggle('TTS fallback on OpenRouter', d.voice.tts_fallback, (v) => { d.voice.tts_fallback = v; markForm(); }),
        );
      }));
    }

    const acts = el('div', 'cfg-acts');
    const reload = el('button', 'btn text sl', 'Reload');
    reload.type = 'button';
    reload.disabled = state.saving;
    reload.addEventListener('click', async () => {
      if (isDirty() && !await ask({ headline: 'Discard unsaved changes?', body: 'Reloading will revert your edits.', confirm: 'Discard', danger: true })) return;
      sheet.beforeClose = null;
      openServerConfig();
    });

    const save = el('button', 'btn filled sl', state.saving ? 'Saving…' : 'Save');
    save.type = 'button';
    save.disabled = state.saving;
    save.addEventListener('click', async () => {
      state.error = null;
      state.savedLive = false;
      let body;
      try {
        body = state.mode === 'toml' ? { toml: state.toml } : draftToPayload(state.draft);
      } catch (e) {
        state.error = e.message;
        render({ scrollTop: false });
        return;
      }
      state.saving = true;
      render();
      try {
        const res = await putConfig(body);
        if (!res) return;
        state.baseCfg = res.config || {};
        state.draft = makeDraft(state.baseCfg);
        state.toml = res.toml || '';
        state.dirtyForm = false;
        state.dirtyToml = false;
        state.meta = res.meta || state.meta;
        state.changed = Array.isArray(res.changed) ? res.changed : [];
        if (res.restart_required) {
          state.restartRequired = true;
        } else {
          state.savedLive = true;
        }
        if (state.changed.some((k) => k === 'theme' || k.startsWith('theme.'))) {
          const fresh = await getJSON('api/auth/me');
          if (fresh) applyServerTheme(fresh.theme || null);
        }
        snack(res.restart_required ? 'Saved (restart required)' : 'Config saved');
      } catch (e) {
        state.error = e.message || 'Could not save config';
      } finally {
        state.saving = false;
        if (sheet.view === 'config') render({ scrollTop: false });
      }
    });
    acts.append(reload, save);
    nodes.push(acts);

    sheet.body.replaceChildren(...nodes);
    sheet.body.scrollTop = prevScroll;
  }

  render({ scrollTop: false });
  showSheet('config');
  sheet.beforeClose = () => (!isDirty()
    ? true
    : ask({ headline: 'Discard unsaved changes?', body: 'Your edits to server config have not been saved.', confirm: 'Discard', danger: true }));
}
