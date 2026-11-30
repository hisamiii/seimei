// Lightweight TeX-to-MathML renderer for seimei's web UI (MathML Core, zero dependencies).
// All text is escaped before emission; only fixed MathML tags can appear.

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const esc = (s) => s.replace(/[&<>"']/g, (c) => ESC[c]);

const GREEK = {
  alpha: 'α', beta: 'β', gamma: 'γ', delta: 'δ', epsilon: 'ϵ', varepsilon: 'ε',
  zeta: 'ζ', eta: 'η', theta: 'θ', vartheta: 'ϑ', iota: 'ι', kappa: 'κ',
  lambda: 'λ', mu: 'μ', nu: 'ν', xi: 'ξ', pi: 'π', varpi: 'ϖ',
  rho: 'ρ', varrho: 'ϱ', sigma: 'σ', varsigma: 'ς', tau: 'τ', upsilon: 'υ',
  phi: 'ϕ', varphi: 'φ', chi: 'χ', psi: 'ψ', omega: 'ω',
  Gamma: 'Γ', Delta: 'Δ', Theta: 'Θ', Lambda: 'Λ', Xi: 'Ξ', Pi: 'Π',
  Sigma: 'Σ', Upsilon: 'Υ', Phi: 'Φ', Psi: 'Ψ', Omega: 'Ω',
};

const SYM_ID = {
  infty: '∞', partial: '∂', nabla: '∇', emptyset: '∅', varnothing: '∅',
  aleph: 'ℵ', hbar: 'ℏ', ell: 'ℓ', wp: '℘', Re: 'ℜ', Im: 'ℑ', imath: 'ı', jmath: 'ȷ',
};

const SYM_OP = {
  pm: '±', mp: '∓', times: '×', div: '÷', cdot: '·', cdots: '⋯', ldots: '…', dots: '…',
  vdots: '⋮', ddots: '⋱', circ: '∘', bullet: '•', star: '⋆', ast: '∗',
  oplus: '⊕', ominus: '⊖', otimes: '⊗', oslash: '⊘', odot: '⊙',
  cap: '∩', cup: '∪', setminus: '∖', wedge: '∧', vee: '∨', land: '∧', lor: '∨',
  neg: '¬', lnot: '¬', forall: '∀', exists: '∃', nexists: '∄', top: '⊤', bot: '⊥',
  angle: '∠', triangle: '△', square: '□', diamond: '◇', dagger: '†', ddagger: '‡',
  le: '≤', leq: '≤', ge: '≥', geq: '≥', ne: '≠', neq: '≠',
  approx: '≈', equiv: '≡', sim: '∼', simeq: '≃', cong: '≅', propto: '∝',
  ll: '≪', gg: '≫', prec: '≺', succ: '≻', preceq: '⪯', succeq: '⪰',
  subset: '⊂', supset: '⊃', subseteq: '⊆', supseteq: '⊇',
  in: '∈', notin: '∉', ni: '∋', perp: '⊥', parallel: '∥', mid: '∣', nmid: '∤',
  vdash: '⊢', models: '⊨', doteq: '≐', asymp: '≍', triangleq: '≜',
  to: '→', rightarrow: '→', leftarrow: '←', leftrightarrow: '↔',
  Rightarrow: '⇒', Leftarrow: '⇐', Leftrightarrow: '⇔', mapsto: '↦',
  implies: '⟹', iff: '⟺', longrightarrow: '⟶', longleftarrow: '⟵',
  uparrow: '↑', downarrow: '↓', updownarrow: '↕', Uparrow: '⇑', Downarrow: '⇓',
  nearrow: '↗', searrow: '↘', swarrow: '↙', nwarrow: '↖',
  hookrightarrow: '↪', hookleftarrow: '↩', rightharpoonup: '⇀', rightharpoondown: '⇁',
  langle: '⟨', rangle: '⟩', lfloor: '⌊', rfloor: '⌋', lceil: '⌈', rceil: '⌉',
  lbrace: '{', rbrace: '}', vert: '|', Vert: '‖', backslash: '\\',
};

const BIG_OPS = {
  sum: '∑', prod: '∏', coprod: '∐', int: '∫', iint: '∬', iiint: '∭', oint: '∮',
  bigcup: '⋃', bigcap: '⋂', bigvee: '⋁', bigwedge: '⋀', bigoplus: '⨁', bigotimes: '⨂',
};
const MOVABLE_LIMITS = new Set(['sum', 'prod', 'coprod', 'bigcup', 'bigcap', 'bigvee', 'bigwedge', 'bigoplus', 'bigotimes']);

const FUNCS = new Set([
  'sin', 'cos', 'tan', 'cot', 'sec', 'csc', 'arcsin', 'arccos', 'arctan',
  'sinh', 'cosh', 'tanh', 'log', 'ln', 'exp', 'lg', 'det', 'dim', 'gcd',
  'hom', 'ker', 'lim', 'limsup', 'liminf', 'max', 'min', 'sup', 'inf',
  'arg', 'deg', 'Pr', 'mod', 'bmod',
]);
const LIMIT_FUNCS = new Set(['lim', 'limsup', 'liminf', 'max', 'min', 'sup', 'inf', 'det', 'gcd', 'Pr']);

const ACCENTS = {
  hat: '^', widehat: '^', bar: '¯', overline: '¯', vec: '→', overrightarrow: '→',
  tilde: '~', widetilde: '~', dot: '˙', ddot: '¨', check: 'ˇ', breve: '˘', acute: '´', grave: '`',
};

const SPACES = { ',': '0.167em', ':': '0.222em', ';': '0.278em', '!': '-0.167em', ' ': '0.25em', quad: '1em', qquad: '2em' };
const MATRIX_DELIMS = {
  pmatrix: ['(', ')'], bmatrix: ['[', ']'], Bmatrix: ['{', '}'],
  vmatrix: ['|', '|'], Vmatrix: ['‖', '‖'], matrix: ['', ''], smallmatrix: ['', ''],
};

const BB = {
  C: 'ℂ', H: 'ℍ', N: 'ℕ', P: 'ℙ', Q: 'ℚ', R: 'ℝ', Z: 'ℤ',
};
const CAL = {
  B: 'ℬ', E: 'ℰ', F: 'ℱ', H: 'ℋ', I: 'ℐ', L: 'ℒ', M: 'ℳ', R: 'ℛ',
};

function styleChars(s, kind) {
  let out = '';
  for (const ch of s) {
    const code = ch.codePointAt(0);
    if (kind === 'bb' && code >= 65 && code <= 90) {
      out += BB[ch] || String.fromCodePoint(0x1D538 + (code - 65));
    } else if (kind === 'cal' && code >= 65 && code <= 90) {
      out += CAL[ch] || String.fromCodePoint(0x1D49C + (code - 65));
    } else if (kind === 'frak' && code >= 65 && code <= 90) {
      out += ({ C: 'ℭ', H: 'ℌ', I: 'ℑ', R: 'ℜ', Z: 'ℨ' })[ch] || String.fromCodePoint(0x1D504 + (code - 65));
    } else if (kind === 'frak' && code >= 97 && code <= 122) {
      out += String.fromCodePoint(0x1D51E + (code - 97));
    } else {
      out += ch;
    }
  }
  return out;
}

const TEXT_CMDS = new Set(['text', 'textrm', 'mathrm', 'operatorname']);

// Tokenizes TeX into { t: 'cmd' | 'text' | 'num' | 'id' | 'op' | 'prime' | 'open' | 'close' | 'sub' | 'sup' | 'amp' | 'nl', v }.
function tokenize(src) {
  const toks = [];
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    if (/\s/.test(c)) {
      i++;
    } else if (c === '\\') {
      i++;
      if (i >= src.length) break;
      if (src[i] === '\\') {
        toks.push({ t: 'nl', v: '\\\\' });
        i++;
      } else if (/[A-Za-z]/.test(src[i])) {
        let j = i;
        while (j < src.length && /[A-Za-z]/.test(src[j])) j++;
        const name = src.slice(i, j);
        i = j;
        if (TEXT_CMDS.has(name)) {
          let k = i;
          while (k < src.length && /\s/.test(src[k])) k++;
          if (src[k] === '{') {
            k++;
            const start = k;
            let depth = 1;
            while (k < src.length && depth > 0) {
              if (src[k] === '\\' && k + 1 < src.length) { k += 2; continue; }
              if (src[k] === '{') depth++;
              else if (src[k] === '}') depth--;
              k++;
            }
            const raw = src.slice(start, depth === 0 ? k - 1 : k).replace(/\\([{}%$#&_])/g, '$1');
            toks.push({ t: 'text', v: raw });
            i = k;
            continue;
          }
        }
        toks.push({ t: 'cmd', v: name });
      } else {
        toks.push({ t: 'cmd', v: src[i] });
        i++;
      }
    } else if (c === '{') {
      toks.push({ t: 'open', v: '{' });
      i++;
    } else if (c === '}') {
      toks.push({ t: 'close', v: '}' });
      i++;
    } else if (c === '_') {
      toks.push({ t: 'sub', v: '_' });
      i++;
    } else if (c === '^') {
      toks.push({ t: 'sup', v: '^' });
      i++;
    } else if (c === '&') {
      toks.push({ t: 'amp', v: '&' });
      i++;
    } else if (/[0-9]/.test(c) || (c === '.' && /[0-9]/.test(src[i + 1] || ''))) {
      let j = i + 1;
      while (j < src.length && /[0-9.]/.test(src[j])) j++;
      toks.push({ t: 'num', v: src.slice(i, j) });
      i = j;
    } else if (/[A-Za-z]/.test(c)) {
      toks.push({ t: 'id', v: c });
      i++;
    } else if (c === "'") {
      let j = i;
      while (j < src.length && src[j] === "'") j++;
      toks.push({ t: 'prime', v: '′'.repeat(j - i) });
      i = j;
    } else {
      toks.push({ t: 'op', v: c === '-' ? '−' : c });
      i++;
    }
  }
  return toks;
}

class Parser {
  constructor(toks, display) {
    this.toks = toks;
    this.i = 0;
    this.display = display;
  }

  peek() { return this.toks[this.i]; }
  next() { return this.toks[this.i++]; }

  // Reads a literal text argument (inside `{...}` or next single token) for \text, \begin, \end.
  rawArg() {
    const t = this.peek();
    if (!t) return '';
    if (t.t !== 'open') {
      this.next();
      return t.t === 'cmd' ? `\\${t.v}` : t.v;
    }
    this.next();
    let depth = 1;
    let out = '';
    while (this.i < this.toks.length && depth > 0) {
      const k = this.next();
      if (k.t === 'open') { depth++; out += '{'; }
      else if (k.t === 'close') { depth--; if (depth > 0) out += '}'; }
      else if (k.t === 'cmd') out += k.v.length === 1 ? k.v : (GREEK[k.v] || SYM_OP[k.v] || SYM_ID[k.v] || `\\${k.v}`);
      else out += (out && k.t === 'id' && /[A-Za-z0-9]$/.test(out) ? '' : '') + k.v;
    }
    return out;
  }

  // Reads raw text preserving spaces from the original TeX? For \text{...}, tokens lost spaces, so parse a clean text span.
  // Handled in tokenizeText below via raw source, or simple token join when parsed from tokens.
  delim() {
    const t = this.next();
    if (!t) return '';
    if (t.t === 'op' && t.v === '.') return '';
    if (t.t === 'cmd') {
      if (t.v === '{' || t.v === '}') return t.v;
      if (t.v === '|') return '‖';
      return SYM_OP[t.v] || t.v;
    }
    return t.v;
  }

  seq(stop) {
    const items = [];
    while (this.i < this.toks.length) {
      const t = this.peek();
      if (stop && stop(t)) break;
      const node = this.scripted();
      if (node !== null) items.push(node);
    }
    return items.length === 1 ? items[0] : `<mrow>${items.join('')}</mrow>`;
  }

  arg() {
    const t = this.peek();
    if (!t) return '<mrow></mrow>';
    if (t.t === 'open') {
      this.next();
      const inner = this.seq((k) => k.t === 'close');
      if (this.peek()?.t === 'close') this.next();
      return inner;
    }
    return this.atom() ?? '<mrow></mrow>';
  }

  optArg() {
    if (this.peek()?.t !== 'op' || this.peek().v !== '[') return null;
    this.next();
    const inner = this.seq((k) => k.t === 'op' && k.v === ']');
    if (this.peek()?.t === 'op' && this.peek().v === ']') this.next();
    return inner;
  }

  scripted() {
    const base = this.atom();
    if (base === null) return null;
    let sub = null;
    let sup = null;
    let limits = base._limits || false;
    let html = typeof base === 'string' ? base : base.html;
    while (this.i < this.toks.length) {
      const t = this.peek();
      if (t.t === 'cmd' && t.v === 'limits') { this.next(); limits = true; }
      else if (t.t === 'cmd' && t.v === 'nolimits') { this.next(); limits = false; }
      else if (t.t === 'prime') {
        this.next();
        const p = `<mo>${esc(t.v)}</mo>`;
        sup = sup ? `<mrow>${sup}${p}</mrow>` : p;
      } else if (t.t === 'sub') {
        this.next();
        sub = this.arg();
      } else if (t.t === 'sup') {
        this.next();
        sup = this.arg();
      } else break;
    }
    if (sub && sup) return limits && this.display ? `<munderover>${html}${sub}${sup}</munderover>` : `<msubsup>${html}${sub}${sup}</msubsup>`;
    if (sub) return limits && this.display ? `<munder>${html}${sub}</munder>` : `<msub>${html}${sub}</msub>`;
    if (sup) return limits && this.display ? `<mover>${html}${sup}</mover>` : `<msup>${html}${sup}</msup>`;
    return html;
  }

  atom() {
    const t = this.next();
    if (!t) return null;
    if (t.t === 'open') {
      const inner = this.seq((k) => k.t === 'close');
      if (this.peek()?.t === 'close') this.next();
      return inner;
    }
    if (t.t === 'close' || t.t === 'amp' || t.t === 'nl') return null;
    if (t.t === 'text') return `<mtext>${esc(t.v)}</mtext>`;
    if (t.t === 'num') return `<mn>${esc(t.v)}</mn>`;
    if (t.t === 'id') return `<mi>${esc(t.v)}</mi>`;
    if (t.t === 'prime') return `<mo>${esc(t.v)}</mo>`;
    if (t.t === 'op') return `<mo>${esc(t.v)}</mo>`;
    if (t.t === 'sub' || t.t === 'sup') return `<mo>${esc(t.v)}</mo>`;
    return this.cmd(t.v);
  }

  cmd(name) {
    if (name in SPACES) return `<mspace width="${SPACES[name]}"/>`;
    if (name === 'hspace') { this.rawArg(); return '<mspace width="0.5em"/>'; }
    if (name === 'displaystyle' || name === 'textstyle' || name === 'scriptstyle') return '';
    if (name === 'not') {
      const n = this.peek();
      if (n?.t === 'cmd' && n.v === 'in') { this.next(); return '<mo>∉</mo>'; }
      if (n?.t === 'op' && n.v === '=') { this.next(); return '<mo>≠</mo>'; }
      return '<mo>¬</mo>';
    }
    if (name === 'frac' || name === 'dfrac' || name === 'tfrac' || name === 'cfrac') {
      const num = this.arg();
      const den = this.arg();
      return `<mfrac>${num}${den}</mfrac>`;
    }
    if (name === 'binom' || name === 'dbinom' || name === 'tbinom') {
      const n = this.arg();
      const k = this.arg();
      return `<mrow><mo stretchy="true">(</mo><mfrac linethickness="0">${n}${k}</mfrac><mo stretchy="true">)</mo></mrow>`;
    }
    if (name === 'sqrt') {
      const deg = this.optArg();
      const body = this.arg();
      return deg ? `<mroot>${body}${deg}</mroot>` : `<msqrt>${body}</msqrt>`;
    }
    if (name === 'left') {
      const l = this.delim();
      const inner = this.seq((k) => k.t === 'cmd' && k.v === 'right');
      let r = '';
      if (this.peek()?.t === 'cmd' && this.peek().v === 'right') {
        this.next();
        r = this.delim();
      }
      return `<mrow>${l ? `<mo stretchy="true">${esc(l)}</mo>` : ''}${inner}${r ? `<mo stretchy="true">${esc(r)}</mo>` : ''}</mrow>`;
    }
    if (name === 'right') return '';
    if (name === 'big' || name === 'Big' || name === 'bigg' || name === 'Bigg' || name === 'bigl' || name === 'bigr' || name === 'Bigl' || name === 'Bigr') {
      const d = this.delim();
      return d ? `<mo stretchy="true">${esc(d)}</mo>` : '';
    }
    if (name === 'text' || name === 'textrm' || name === 'mathrm' || name === 'operatorname') {
      return `<mtext>${esc(this.rawArg())}</mtext>`;
    }
    if (name === 'mathbf' || name === 'boldsymbol' || name === 'bm') {
      return `<mrow style="font-weight:700">${this.arg()}</mrow>`;
    }
    if (name === 'mathit') return `<mrow style="font-style:italic">${this.arg()}</mrow>`;
    if (name === 'mathsf') return `<mrow style="font-family:var(--sans)">${this.arg()}</mrow>`;
    if (name === 'mathtt') return `<mrow style="font-family:var(--mono)">${this.arg()}</mrow>`;
    if (name === 'mathbb') return `<mi mathvariant="normal">${esc(styleChars(this.rawArg(), 'bb'))}</mi>`;
    if (name === 'mathcal' || name === 'mathscr') return `<mi mathvariant="normal">${esc(styleChars(this.rawArg(), 'cal'))}</mi>`;
    if (name === 'mathfrak') return `<mi mathvariant="normal">${esc(styleChars(this.rawArg(), 'frak'))}</mi>`;
    if (name === 'pmod') return `<mrow><mspace width="0.5em"/><mo>(</mo><mi mathvariant="normal">mod</mi><mspace width="0.25em"/>${this.arg()}<mo>)</mo></mrow>`;
    if (name in ACCENTS) {
      const body = this.arg();
      const ch = ACCENTS[name];
      const stretch = name.startsWith('wide') || name === 'overline' || name === 'overrightarrow' ? ' stretchy="true"' : '';
      return `<mover accent="true">${body}<mo${stretch}>${esc(ch)}</mo></mover>`;
    }
    if (name === 'underline') return `<munder accentunder="true">${this.arg()}<mo stretchy="true">_</mo></munder>`;
    if (name === 'overbrace') return { html: `<mover>${this.arg()}<mo stretchy="true">⏞</mo></mover>`, _limits: true };
    if (name === 'underbrace') return { html: `<munder>${this.arg()}<mo stretchy="true">⏟</mo></munder>`, _limits: true };
    if (name === 'overset') {
      const top = this.arg();
      const base = this.arg();
      return `<mover>${base}${top}</mover>`;
    }
    if (name === 'underset') {
      const bot = this.arg();
      const base = this.arg();
      return `<munder>${base}${bot}</munder>`;
    }
    if (name === 'begin') return this.env(this.rawArg());
    if (name === 'end') { this.rawArg(); return ''; }
    if (name in BIG_OPS) return { html: `<mo largeop="true" movablelimits="${MOVABLE_LIMITS.has(name)}">${BIG_OPS[name]}</mo>`, _limits: MOVABLE_LIMITS.has(name) };
    if (FUNCS.has(name)) return { html: `<mi mathvariant="normal">${esc(name)}</mi>`, _limits: LIMIT_FUNCS.has(name) };
    if (name in GREEK) {
      const upper = name[0] >= 'A' && name[0] <= 'Z';
      return upper ? `<mi mathvariant="normal">${GREEK[name]}</mi>` : `<mi>${GREEK[name]}</mi>`;
    }
    if (name in SYM_ID) return `<mi mathvariant="normal">${SYM_ID[name]}</mi>`;
    if (name in SYM_OP) return `<mo>${esc(SYM_OP[name])}</mo>`;
    if (name === '{' || name === '}' || name === '%' || name === '$' || name === '#' || name === '&' || name === '_') {
      return `<mo>${esc(name)}</mo>`;
    }
    if (name === '|') return '<mo>‖</mo>';
    return `<mtext>\\${esc(name)}</mtext>`;
  }

  env(kind) {
    if (kind === 'array') this.rawArg();
    const rows = [];
    let row = [];
    while (this.i < this.toks.length) {
      const t = this.peek();
      if (t.t === 'cmd' && t.v === 'end') {
        this.next();
        this.rawArg();
        break;
      }
      const cell = this.seq((k) => k.t === 'amp' || k.t === 'nl' || (k.t === 'cmd' && k.v === 'end'));
      row.push(cell);
      const sep = this.peek();
      if (sep?.t === 'amp') {
        this.next();
      } else if (sep?.t === 'nl') {
        this.next();
        rows.push(row);
        row = [];
      }
    }
    if (row.length && !(row.length === 1 && row[0] === '<mrow></mrow>')) rows.push(row);
    const body = rows.map((r) => `<mtr>${r.map((c) => `<mtd>${c}</mtd>`).join('')}</mtr>`).join('');
    const tbl = `<mtable>${body}</mtable>`;
    if (kind === 'cases') return `<mrow><mo stretchy="true">{</mo>${tbl}</mrow>`;
    const delims = MATRIX_DELIMS[kind];
    if (delims) {
      const [l, r] = delims;
      return `<mrow>${l ? `<mo stretchy="true">${esc(l)}</mo>` : ''}${tbl}${r ? `<mo stretchy="true">${esc(r)}</mo>` : ''}</mrow>`;
    }
    return tbl;
  }
}

export function renderMath(tex, display = false) {
  const body = new Parser(tokenize(tex.trim()), display).seq();
  return display ? `<math display="block">${body}</math>` : `<math>${body}</math>`;
}
