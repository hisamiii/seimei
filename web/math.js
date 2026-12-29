// Lightweight math display helper: monospace formula block with Unicode Greek and operator replacements.
// Everything is HTML-escaped first so untrusted TeX never injects markup.

const ESC = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' };
const esc = (s) => s.replace(/[&<>"']/g, (c) => ESC[c]);

const SYM = {
  alpha: 'α', beta: 'β', gamma: 'γ', delta: 'δ', epsilon: 'ε', varepsilon: 'ε',
  zeta: 'ζ', eta: 'η', theta: 'θ', iota: 'ι', kappa: 'κ', lambda: 'λ',
  mu: 'μ', nu: 'ν', xi: 'ξ', pi: 'π', rho: 'ρ', sigma: 'σ', tau: 'τ',
  upsilon: 'υ', phi: 'φ', varphi: 'φ', chi: 'χ', psi: 'ψ', omega: 'ω',
  Gamma: 'Γ', Delta: 'Δ', Theta: 'Θ', Lambda: 'Λ', Xi: 'Ξ', Pi: 'Π',
  Sigma: 'Σ', Phi: 'Φ', Psi: 'Ψ', Omega: 'Ω',
  infty: '∞', partial: '∂', nabla: '∇', emptyset: '∅', hbar: 'ℏ',
  pm: '±', mp: '∓', times: '×', div: '÷', cdot: '∙', dots: '…', ldots: '…', cdots: '⋯',
  le: '≤', leq: '≤', ge: '≥', geq: '≥', ne: '≠', neq: '≠', approx: '≈', equiv: '≡', sim: '∼',
  subset: '⊂', subseteq: '⊆', supset: '⊃', supseteq: '⊇', in: '∈', notin: '∉',
  forall: '∀', exists: '∃', neg: '¬', land: '∧', lor: '∨', cap: '∩', cup: '∪',
  to: '→', rightarrow: '→', leftarrow: '←', leftrightarrow: '↔', Rightarrow: '⇒', mapsto: '↦',
  sum: '∑', prod: '∏', int: '∫', sqrt: '√', deg: '°',
};

function prettyTex(src) {
  return String(src || '')
    .trim()
    .replace(/\\(?:left|right|bigl|bigr|Bigl|Bigr)\s*/g, '')
    .replace(/\\frac\{([^{}]+)\}\{([^{}]+)\}/g, '($1)/($2)')
    .replace(/\\sqrt\{([^{}]+)\}/g, '√($1)')
    .replace(/\\text\{([^{}]*)\}/g, '$1')
    .replace(/\\([A-Za-z]+)\b/g, (m, name) => (Object.prototype.hasOwnProperty.call(SYM, name) ? SYM[name] : m))
    .replace(/\\([{}%$&_#])/g, '$1');
}

export function renderMath(src, display = false) {
  const out = esc(prettyTex(src));
  return display ? `<pre class="math-block"><code>${out}</code></pre>` : `<code class="math-inline">${out}</code>`;
}
