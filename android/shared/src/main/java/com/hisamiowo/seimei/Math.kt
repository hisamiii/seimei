package com.hisamiowo.seimei

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.withStyle

// Lightweight TeX-to-Unicode pass for inline and monospace display math.
private val MATH_SYM =
    mapOf(
        "alpha" to "α",
        "beta" to "β",
        "gamma" to "γ",
        "delta" to "δ",
        "epsilon" to "ε",
        "varepsilon" to "ε",
        "zeta" to "ζ",
        "eta" to "η",
        "theta" to "θ",
        "iota" to "ι",
        "kappa" to "κ",
        "lambda" to "λ",
        "mu" to "μ",
        "nu" to "ν",
        "xi" to "ξ",
        "pi" to "π",
        "rho" to "ρ",
        "sigma" to "σ",
        "tau" to "τ",
        "upsilon" to "υ",
        "phi" to "φ",
        "varphi" to "φ",
        "chi" to "χ",
        "psi" to "ψ",
        "omega" to "ω",
        "Gamma" to "Γ",
        "Delta" to "Δ",
        "Theta" to "Θ",
        "Lambda" to "Λ",
        "Xi" to "Ξ",
        "Pi" to "Π",
        "Sigma" to "Σ",
        "Phi" to "Φ",
        "Psi" to "Ψ",
        "Omega" to "Ω",
        "infty" to "∞",
        "partial" to "∂",
        "nabla" to "∇",
        "pm" to "±",
        "mp" to "∓",
        "times" to "×",
        "div" to "÷",
        "cdot" to "×",
        "leq" to "≤",
        "le" to "≤",
        "geq" to "≥",
        "ge" to "≥",
        "neq" to "≠",
        "ne" to "≠",
        "approx" to "≈",
        "equiv" to "≡",
        "sim" to "∼",
        "to" to "→",
        "rightarrow" to "→",
        "leftarrow" to "←",
        "Rightarrow" to "⇒",
        "iff" to "⇔",
        "in" to "∈",
        "notin" to "∉",
        "subset" to "⊂",
        "subseteq" to "⊆",
        "cup" to "∪",
        "cap" to "∩",
        "forall" to "∀",
        "exists" to "∃",
        "sum" to "∑",
        "prod" to "∏",
        "int" to "∫",
        "sqrt" to "√",
        "dots" to "…",
        "ldots" to "…",
        "cdots" to "⋯",
    )
private val TEX_CMD = Regex("\\\\([a-zA-Z]+)")
private val TEX_FRAC = Regex("\\\\frac\\{([^{}]+)\\}\\{([^{}]+)\\}")
private val TEX_STYLE =
    Regex("\\\\(?:text|mathrm|mathbf|mathit|mathbb|mathcal|operatorname)\\{([^{}]*)\\}")
private val TEX_SPACE = Regex("\\\\[,;:! ]")

fun formatMath(tex: String): String {
    var out = tex.trim().replace(TEX_STYLE, "$1")
    repeat(2) { out = out.replace(TEX_FRAC, "($1)/($2)") }
    out = out.replace("\\left", "").replace("\\right", "").replace(TEX_SPACE, " ")
    out = TEX_CMD.replace(out) { m -> MATH_SYM[m.groupValues[1]] ?: m.value }
    return out.replace("{", "").replace("}", "").replace("  ", " ").trim()
}

fun AnnotatedString.Builder.appendMath(tex: String) {
    withStyle(SpanStyle(fontFamily = FontFamily.Monospace)) { append(formatMath(tex)) }
}

fun renderInlineMath(tex: String): AnnotatedString = buildAnnotatedString { appendMath(tex) }
