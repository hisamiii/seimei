package com.hisamiowo.seimei

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.TextUnitType

/** Parsed TeX math AST shared between inline AnnotatedString rendering and 2D Compose display layout. */
sealed interface MathNode {
    data class Row(val items: List<MathNode>) : MathNode
    data class Ident(val text: String, val italic: Boolean = true) : MathNode
    data class Num(val text: String) : MathNode
    data class Op(val text: String, val large: Boolean = false, val limits: Boolean = false, val spaced: Boolean = false) : MathNode
    data class Text(val text: String) : MathNode
    data class Space(val em: Float) : MathNode
    data class Frac(val num: MathNode, val den: MathNode, val bar: Boolean = true) : MathNode
    data class Sqrt(val body: MathNode, val degree: MathNode? = null) : MathNode
    data class Script(val base: MathNode, val sub: MathNode? = null, val sup: MathNode? = null, val underOver: Boolean = false) : MathNode
    data class Delim(val left: String, val body: MathNode, val right: String) : MathNode
    data class Accent(val body: MathNode, val mark: String, val under: Boolean = false) : MathNode
    data class Styled(val body: MathNode, val bold: Boolean = false, val italic: Boolean = false, val mono: Boolean = false) : MathNode
    data class Matrix(val rows: List<List<MathNode>>, val left: String = "", val right: String = "") : MathNode
}

private val GREEK = mapOf(
    "alpha" to "α", "beta" to "β", "gamma" to "γ", "delta" to "δ", "epsilon" to "ϵ", "varepsilon" to "ε",
    "zeta" to "ζ", "eta" to "η", "theta" to "θ", "vartheta" to "ϑ", "iota" to "ι", "kappa" to "κ",
    "lambda" to "λ", "mu" to "μ", "nu" to "ν", "xi" to "ξ", "pi" to "π", "varpi" to "ϖ",
    "rho" to "ρ", "varrho" to "ϱ", "sigma" to "σ", "varsigma" to "ς", "tau" to "τ", "upsilon" to "υ",
    "phi" to "ϕ", "varphi" to "φ", "chi" to "χ", "psi" to "ψ", "omega" to "ω",
    "Gamma" to "Γ", "Delta" to "Δ", "Theta" to "Θ", "Lambda" to "Λ", "Xi" to "Ξ", "Pi" to "Π",
    "Sigma" to "Σ", "Upsilon" to "Υ", "Phi" to "Φ", "Psi" to "Ψ", "Omega" to "Ω",
)

private val SYM_ID = mapOf(
    "infty" to "∞", "partial" to "∂", "nabla" to "∇", "emptyset" to "∅", "varnothing" to "∅",
    "aleph" to "ℵ", "hbar" to "ℏ", "ell" to "ℓ", "wp" to "℘", "Re" to "ℜ", "Im" to "ℑ", "imath" to "ı", "jmath" to "ȷ",
)

private val SYM_OP = mapOf(
    "pm" to "±", "mp" to "∓", "times" to "×", "div" to "÷", "cdot" to "·", "cdots" to "⋯", "ldots" to "…", "dots" to "…",
    "vdots" to "⋮", "ddots" to "⋱", "circ" to "∘", "bullet" to "•", "star" to "⋆", "ast" to "∗",
    "oplus" to "⊕", "ominus" to "⊖", "otimes" to "⊗", "oslash" to "⊘", "odot" to "⊙",
    "cap" to "∩", "cup" to "∪", "setminus" to "∖", "wedge" to "∧", "vee" to "∨", "land" to "∧", "lor" to "∨",
    "neg" to "¬", "lnot" to "¬", "forall" to "∀", "exists" to "∃", "nexists" to "∄", "top" to "⊤", "bot" to "⊥",
    "angle" to "∠", "triangle" to "△", "square" to "□", "diamond" to "◇", "dagger" to "†", "ddagger" to "‡",
    "le" to "≤", "leq" to "≤", "ge" to "≥", "geq" to "≥", "ne" to "≠", "neq" to "≠",
    "approx" to "≈", "equiv" to "≡", "sim" to "∼", "simeq" to "≃", "cong" to "≅", "propto" to "∝",
    "ll" to "≪", "gg" to "≫", "prec" to "≺", "succ" to "≻", "preceq" to "⪯", "succeq" to "⪰",
    "subset" to "⊂", "supset" to "⊃", "subseteq" to "⊆", "supseteq" to "⊇",
    "in" to "∈", "notin" to "∉", "ni" to "∋", "perp" to "⊥", "parallel" to "∥", "mid" to "∣", "nmid" to "∤",
    "vdash" to "⊢", "models" to "⊨", "doteq" to "≐", "asymp" to "≍", "triangleq" to "≜",
    "to" to "→", "rightarrow" to "→", "leftarrow" to "←", "leftrightarrow" to "↔",
    "Rightarrow" to "⇒", "Leftarrow" to "⇐", "Leftrightarrow" to "⇔", "mapsto" to "↦",
    "implies" to "⟹", "iff" to "⟺", "longrightarrow" to "⟶", "longleftarrow" to "⟵",
    "uparrow" to "↑", "downarrow" to "↓", "updownarrow" to "↕", "Uparrow" to "⇑", "Downarrow" to "⇓",
    "nearrow" to "↗", "searrow" to "↘", "swarrow" to "↙", "nwarrow" to "↖",
    "hookrightarrow" to "↪", "hookleftarrow" to "↩", "rightharpoonup" to "⇀", "rightharpoondown" to "⇁",
    "langle" to "⟨", "rangle" to "⟩", "lfloor" to "⌊", "rfloor" to "⌋", "lceil" to "⌈", "rceil" to "⌉",
    "lbrace" to "{", "rbrace" to "}", "vert" to "|", "Vert" to "‖", "backslash" to "\\",
)

private val SPACED_OPS = setOf(
    "+", "−", "=", "<", ">", "±", "∓", "×", "÷", "·", "⊕", "⊖", "⊗", "⊘", "⊙",
    "∩", "∪", "∖", "∧", "∨", "≤", "≥", "≠", "≈", "≡", "∼", "≃", "≅", "∝",
    "≪", "≫", "≺", "≻", "⪯", "⪰", "⊂", "⊃", "⊆", "⊇", "∈", "∉", "∋",
    "⊥", "∥", "∣", "∤", "⊢", "⊨", "≐", "≍", "≜", "→", "←", "↔", "⇒", "⇐", "⇔",
    "↦", "⟹", "⟺", "⟶", "⟵",
)

private val BIG_OPS = mapOf(
    "sum" to "∑", "prod" to "∏", "coprod" to "∐", "int" to "∫", "iint" to "∬", "iiint" to "∭", "oint" to "∮",
    "bigcup" to "⋃", "bigcap" to "⋂", "bigvee" to "⋁", "bigwedge" to "⋀", "bigoplus" to "⨁", "bigotimes" to "⨂",
)
private val MOVABLE_LIMITS = setOf("sum", "prod", "coprod", "bigcup", "bigcap", "bigvee", "bigwedge", "bigoplus", "bigotimes")

private val FUNCS = setOf(
    "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan",
    "sinh", "cosh", "tanh", "log", "ln", "exp", "lg", "det", "dim", "gcd",
    "hom", "ker", "lim", "limsup", "liminf", "max", "min", "sup", "inf",
    "arg", "deg", "Pr", "mod", "bmod",
)
private val LIMIT_FUNCS = setOf("lim", "limsup", "liminf", "max", "min", "sup", "inf", "det", "gcd", "Pr")

private val ACCENTS = mapOf(
    "hat" to "^", "widehat" to "^", "bar" to "¯", "overline" to "¯", "vec" to "→", "overrightarrow" to "→",
    "tilde" to "~", "widetilde" to "~", "dot" to "˙", "ddot" to "¨", "check" to "ˇ", "breve" to "˘", "acute" to "´", "grave" to "`",
)
private val COMBINING = mapOf(
    "^" to "\u0302", "¯" to "\u0304", "→" to "\u20D7", "~" to "\u0303", "˙" to "\u0307", "¨" to "\u0308", "ˇ" to "\u030C", "˘" to "\u0306", "´" to "\u0301", "`" to "\u0300",
)

private val SPACES = mapOf("," to 0.17f, ":" to 0.22f, ";" to 0.28f, "!" to 0f, " " to 0.25f, "quad" to 1.0f, "qquad" to 2.0f)
private val TEXT_CMDS = setOf("text", "textrm", "mathrm", "operatorname")
private val TEXT_ESC = Regex("""\\([{}%$#&_])""")
private val MATRIX_DELIMS = mapOf(
    "pmatrix" to ("(" to ")"), "bmatrix" to ("[" to "]"), "Bmatrix" to ("{" to "}"),
    "vmatrix" to ("|" to "|"), "Vmatrix" to ("‖" to "‖"), "matrix" to ("" to ""), "smallmatrix" to ("" to ""),
)

private val BB = mapOf('C' to "ℂ", 'H' to "ℍ", 'N' to "ℕ", 'P' to "ℙ", 'Q' to "ℚ", 'R' to "ℝ", 'Z' to "ℤ")
private val CAL = mapOf('B' to "ℬ", 'E' to "ℰ", 'F' to "ℱ", 'H' to "ℋ", 'I' to "ℐ", 'L' to "ℒ", 'M' to "ℳ", 'R' to "ℛ")
private val FRAK = mapOf('C' to "ℭ", 'H' to "ℌ", 'I' to "ℑ", 'R' to "ℜ", 'Z' to "ℨ")

private fun styleChars(s: String, kind: String): String = buildString {
    for (ch in s) {
        val code = ch.code
        when {
            kind == "bb" && code in 'A'.code..'Z'.code -> append(BB[ch] ?: String(Character.toChars(0x1D538 + (code - 'A'.code))))
            kind == "cal" && code in 'A'.code..'Z'.code -> append(CAL[ch] ?: String(Character.toChars(0x1D49C + (code - 'A'.code))))
            kind == "frak" && code in 'A'.code..'Z'.code -> append(FRAK[ch] ?: String(Character.toChars(0x1D504 + (code - 'A'.code))))
            kind == "frak" && code in 'a'.code..'z'.code -> append(String(Character.toChars(0x1D51E + (code - 'a'.code))))
            else -> append(ch)
        }
    }
}

private enum class TokKind { CMD, TEXT, NUM, ID, OP, PRIME, OPEN, CLOSE, SUB, SUP, AMP, NL }
private data class Tok(val t: TokKind, val v: String)

private fun tokenize(src: String): List<Tok> {
    val toks = ArrayList<Tok>()
    var i = 0
    while (i < src.length) {
        val c = src[i]
        when {
            c.isWhitespace() -> i++
            c == '\\' -> {
                i++
                if (i >= src.length) break
                when {
                    src[i] == '\\' -> { toks.add(Tok(TokKind.NL, "\\\\")); i++ }
                    src[i].isLetter() -> {
                        var j = i
                        while (j < src.length && src[j].isLetter()) j++
                        val name = src.substring(i, j)
                        i = j
                        if (name in TEXT_CMDS) {
                            var k = i
                            while (k < src.length && src[k].isWhitespace()) k++
                            if (k < src.length && src[k] == '{') {
                                k++
                                val start = k
                                var depth = 1
                                while (k < src.length && depth > 0) {
                                    if (src[k] == '\\' && k + 1 < src.length) { k += 2; continue }
                                    if (src[k] == '{') depth++ else if (src[k] == '}') depth--
                                    k++
                                }
                                val raw = src.substring(start, if (depth == 0) k - 1 else k)
                                    .replace(TEXT_ESC, "$1")
                                toks.add(Tok(TokKind.TEXT, raw))
                                i = k
                                continue
                            }
                        }
                        toks.add(Tok(TokKind.CMD, name))
                    }
                    else -> { toks.add(Tok(TokKind.CMD, src[i].toString())); i++ }
                }
            }
            c == '{' -> { toks.add(Tok(TokKind.OPEN, "{")); i++ }
            c == '}' -> { toks.add(Tok(TokKind.CLOSE, "}")); i++ }
            c == '_' -> { toks.add(Tok(TokKind.SUB, "_")); i++ }
            c == '^' -> { toks.add(Tok(TokKind.SUP, "^")); i++ }
            c == '&' -> { toks.add(Tok(TokKind.AMP, "&")); i++ }
            c.isDigit() || (c == '.' && i + 1 < src.length && src[i + 1].isDigit()) -> {
                var j = i + 1
                while (j < src.length && (src[j].isDigit() || src[j] == '.')) j++
                toks.add(Tok(TokKind.NUM, src.substring(i, j)))
                i = j
            }
            c.isLetter() -> { toks.add(Tok(TokKind.ID, c.toString())); i++ }
            c == '\'' -> {
                var j = i
                while (j < src.length && src[j] == '\'') j++
                toks.add(Tok(TokKind.PRIME, "′".repeat(j - i)))
                i = j
            }
            else -> { toks.add(Tok(TokKind.OP, if (c == '-') "−" else c.toString())); i++ }
        }
    }
    return toks
}

private class TeXParser(private val toks: List<Tok>, private val display: Boolean) {
    private var i = 0
    private fun peek(): Tok? = toks.getOrNull(i)
    private fun next(): Tok? = toks.getOrNull(i++)

    private fun rawArg(): String {
        val t = peek() ?: return ""
        if (t.t != TokKind.OPEN) {
            next()
            return if (t.t == TokKind.CMD) "\\${t.v}" else t.v
        }
        next()
        var depth = 1
        return buildString {
            while (i < toks.size && depth > 0) {
                val k = next()!!
                when (k.t) {
                    TokKind.OPEN -> { depth++; append('{') }
                    TokKind.CLOSE -> { depth--; if (depth > 0) append('}') }
                    TokKind.CMD -> append(if (k.v.length == 1) k.v else GREEK[k.v] ?: SYM_OP[k.v] ?: SYM_ID[k.v] ?: "\\${k.v}")
                    else -> append(k.v)
                }
            }
        }
    }

    private fun delim(): String {
        val t = next() ?: return ""
        if (t.t == TokKind.OP && t.v == ".") return ""
        if (t.t == TokKind.CMD) {
            return when (t.v) {
                "{", "}" -> t.v
                "|" -> "‖"
                else -> SYM_OP[t.v] ?: t.v
            }
        }
        return t.v
    }

    fun seq(stop: ((Tok) -> Boolean)? = null): MathNode {
        val items = ArrayList<MathNode>()
        while (i < toks.size) {
            val t = peek()!!
            if (stop != null && stop(t)) break
            val n = scripted(items.lastOrNull())
            if (n != null) items.add(n)
        }
        return if (items.size == 1) items[0] else MathNode.Row(items)
    }

    private fun arg(): MathNode {
        val t = peek() ?: return MathNode.Row(emptyList())
        if (t.t == TokKind.OPEN) {
            next()
            val inner = seq { it.t == TokKind.CLOSE }
            if (peek()?.t == TokKind.CLOSE) next()
            return inner
        }
        return atom(null) ?: MathNode.Row(emptyList())
    }

    private fun optArg(): MathNode? {
        if (peek()?.t != TokKind.OP || peek()?.v != "[") return null
        next()
        val inner = seq { it.t == TokKind.OP && it.v == "]" }
        if (peek()?.t == TokKind.OP && peek()?.v == "]") next()
        return inner
    }

    private fun scripted(prev: MathNode?): MathNode? {
        val base = atom(prev) ?: return null
        var sub: MathNode? = null
        var sup: MathNode? = null
        var limits = (base is MathNode.Op && base.limits) || (base is MathNode.Ident && !base.italic && base.text in LIMIT_FUNCS) ||
            (base is MathNode.Accent && (base.mark == "⏞" || base.mark == "⏟"))
        while (i < toks.size) {
            val t = peek()!!
            when {
                t.t == TokKind.CMD && t.v == "limits" -> { next(); limits = true }
                t.t == TokKind.CMD && t.v == "nolimits" -> { next(); limits = false }
                t.t == TokKind.PRIME -> {
                    next()
                    val p = MathNode.Op(t.v)
                    sup = if (sup != null) MathNode.Row(listOf(sup, p)) else p
                }
                t.t == TokKind.SUB -> { next(); sub = arg() }
                t.t == TokKind.SUP -> { next(); sup = arg() }
                else -> break
            }
        }
        return if (sub != null || sup != null) MathNode.Script(base, sub, sup, limits && display) else base
    }

    private fun atom(prev: MathNode?): MathNode? {
        val t = next() ?: return null
        return when (t.t) {
            TokKind.OPEN -> {
                val inner = seq { it.t == TokKind.CLOSE }
                if (peek()?.t == TokKind.CLOSE) next()
                inner
            }
            TokKind.CLOSE, TokKind.AMP, TokKind.NL -> null
            TokKind.TEXT -> MathNode.Text(t.v)
            TokKind.NUM -> MathNode.Num(t.v)
            TokKind.ID -> MathNode.Ident(t.v, italic = true)
            TokKind.PRIME -> MathNode.Op(t.v)
            TokKind.SUB, TokKind.SUP -> MathNode.Op(t.v)
            TokKind.OP -> {
                val unary = prev == null || (prev is MathNode.Op && prev.text !in setOf(")", "]", "}", "!", "′"))
                val spaced = t.v in SPACED_OPS && !(unary && (t.v == "−" || t.v == "+"))
                MathNode.Op(t.v, spaced = spaced)
            }
            TokKind.CMD -> cmd(t.v)
        }
    }

    private fun cmd(name: String): MathNode? {
        SPACES[name]?.let { return MathNode.Space(it) }
        return when (name) {
            "hspace" -> { rawArg(); MathNode.Space(0.5f) }
            "displaystyle", "textstyle", "scriptstyle", "right" -> null
            "not" -> when {
                peek()?.t == TokKind.CMD && peek()?.v == "in" -> { next(); MathNode.Op("∉", spaced = true) }
                peek()?.t == TokKind.OP && peek()?.v == "=" -> { next(); MathNode.Op("≠", spaced = true) }
                else -> MathNode.Op("¬")
            }
            "frac", "dfrac", "tfrac", "cfrac" -> MathNode.Frac(arg(), arg(), bar = true)
            "binom", "dbinom", "tbinom" -> MathNode.Delim("(", MathNode.Frac(arg(), arg(), bar = false), ")")
            "sqrt" -> {
                val deg = optArg()
                MathNode.Sqrt(arg(), deg)
            }
            "left" -> {
                val l = delim()
                val inner = seq { it.t == TokKind.CMD && it.v == "right" }
                val r = if (peek()?.t == TokKind.CMD && peek()?.v == "right") { next(); delim() } else ""
                MathNode.Delim(l, inner, r)
            }
            "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr" -> delim().takeIf { it.isNotEmpty() }?.let { MathNode.Op(it) }
            "text", "textrm", "mathrm", "operatorname" -> MathNode.Text(rawArg())
            "mathbf", "boldsymbol", "bm" -> MathNode.Styled(arg(), bold = true)
            "mathit" -> MathNode.Styled(arg(), italic = true)
            "mathsf" -> MathNode.Styled(arg())
            "mathtt" -> MathNode.Styled(arg(), mono = true)
            "mathbb" -> MathNode.Ident(styleChars(rawArg(), "bb"), italic = false)
            "mathcal", "mathscr" -> MathNode.Ident(styleChars(rawArg(), "cal"), italic = false)
            "mathfrak" -> MathNode.Ident(styleChars(rawArg(), "frak"), italic = false)
            "pmod" -> MathNode.Row(listOf(MathNode.Space(0.5f), MathNode.Op("("), MathNode.Ident("mod", false), MathNode.Space(0.25f), arg(), MathNode.Op(")")))
            "underline" -> MathNode.Accent(arg(), "_", under = true)
            "overbrace" -> MathNode.Accent(arg(), "⏞", under = false)
            "underbrace" -> MathNode.Accent(arg(), "⏟", under = true)
            "overset" -> {
                val top = arg()
                MathNode.Script(arg(), sup = top, underOver = true)
            }
            "underset" -> {
                val bot = arg()
                MathNode.Script(arg(), sub = bot, underOver = true)
            }
            "begin" -> env(rawArg())
            "end" -> { rawArg(); null }
            "{", "}", "%", "$", "#", "&", "_" -> MathNode.Op(name)
            "|" -> MathNode.Op("‖")
            else -> when {
                name in ACCENTS -> MathNode.Accent(arg(), ACCENTS[name]!!, under = false)
                name in BIG_OPS -> MathNode.Op(BIG_OPS[name]!!, large = true, limits = name in MOVABLE_LIMITS)
                name in FUNCS -> MathNode.Ident(name, italic = false)
                name in GREEK -> MathNode.Ident(GREEK[name]!!, italic = name[0].isLowerCase())
                name in SYM_ID -> MathNode.Ident(SYM_ID[name]!!, italic = false)
                name in SYM_OP -> {
                    val s = SYM_OP[name]!!
                    MathNode.Op(s, spaced = s in SPACED_OPS)
                }
                else -> MathNode.Text("\\$name")
            }
        }
    }

    private fun env(kind: String): MathNode {
        if (kind == "array") rawArg()
        val rows = ArrayList<List<MathNode>>()
        var row = ArrayList<MathNode>()
        while (i < toks.size) {
            val t = peek()!!
            if (t.t == TokKind.CMD && t.v == "end") {
                next()
                rawArg()
                break
            }
            row.add(seq { it.t == TokKind.AMP || it.t == TokKind.NL || (it.t == TokKind.CMD && it.v == "end") })
            when (peek()?.t) {
                TokKind.AMP -> next()
                TokKind.NL -> { next(); rows.add(row); row = ArrayList() }
                else -> {}
            }
        }
        val emptyRow = row.size == 1 && (row[0] as? MathNode.Row)?.items?.isEmpty() == true
        if (row.isNotEmpty() && !emptyRow) rows.add(row)
        val (l, r) = if (kind == "cases") "{" to "" else MATRIX_DELIMS[kind] ?: ("" to "")
        return MathNode.Matrix(rows, l, r)
    }
}

fun parseMath(tex: String, display: Boolean = false): MathNode = TeXParser(tokenize(tex.trim()), display).seq()

private val SCRIPT_EM = TextUnit(0.72f, TextUnitType.Em)
private val BIG_EM = TextUnit(1.18f, TextUnitType.Em)

/** Renders parsed TeX math into an AnnotatedString for inline prose (and compact watch display). */
fun renderInlineMath(tex: String): AnnotatedString = buildAnnotatedString {
    appendMath(parseMath(tex, display = false))
}

fun AnnotatedString.Builder.appendMath(node: MathNode) {
    when (node) {
        is MathNode.Row -> node.items.forEach { appendMath(it) }
        is MathNode.Ident -> if (node.italic) withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(node.text) } else append(node.text)
        is MathNode.Num -> append(node.text)
        is MathNode.Text -> append(node.text)
        is MathNode.Space -> if (node.em > 0.6f) append("  ") else if (node.em > 0.05f) append("\u2009")
        is MathNode.Op -> {
            if (node.spaced) append(" ")
            if (node.large) withStyle(SpanStyle(fontSize = BIG_EM)) { append(node.text) } else append(node.text)
            if (node.spaced) append(" ")
        }
        is MathNode.Frac -> {
            val simpleNum = node.num is MathNode.Ident || node.num is MathNode.Num
            val simpleDen = node.den is MathNode.Ident || node.den is MathNode.Num
            if (!simpleNum) append("(")
            appendMath(node.num)
            if (!simpleNum) append(")")
            append(if (node.bar) "/" else " choose ")
            if (!simpleDen) append("(")
            appendMath(node.den)
            if (!simpleDen) append(")")
        }
        is MathNode.Sqrt -> {
            if (node.degree != null) {
                withStyle(SpanStyle(fontSize = SCRIPT_EM, baselineShift = BaselineShift.Superscript)) { appendMath(node.degree) }
            }
            append("√")
            val atomic = node.body is MathNode.Ident || node.body is MathNode.Num
            if (!atomic) append("(")
            appendMath(node.body)
            if (!atomic) append(")")
        }
        is MathNode.Script -> {
            appendMath(node.base)
            if (node.sub != null) {
                withStyle(SpanStyle(fontSize = SCRIPT_EM, baselineShift = BaselineShift.Subscript)) { appendMath(node.sub) }
            }
            if (node.sup != null) {
                withStyle(SpanStyle(fontSize = SCRIPT_EM, baselineShift = BaselineShift.Superscript)) { appendMath(node.sup) }
            }
        }
        is MathNode.Delim -> {
            append(node.left)
            appendMath(node.body)
            append(node.right)
        }
        is MathNode.Accent -> {
            val comb = if (!node.under) COMBINING[node.mark] else null
            if (comb != null && node.body is MathNode.Ident && node.body.text.length == 1) {
                if (node.body.italic) withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(node.body.text + comb) }
                else append(node.body.text + comb)
            } else {
                appendMath(node.body)
                if (node.mark == "¯") append("\u0304")
            }
        }
        is MathNode.Styled -> {
            val style = SpanStyle(
                fontWeight = if (node.bold) FontWeight.Bold else null,
                fontStyle = if (node.italic) FontStyle.Italic else null,
                fontFamily = if (node.mono) FontFamily.Monospace else null,
            )
            withStyle(style) { appendMath(node.body) }
        }
        is MathNode.Matrix -> {
            append(node.left)
            node.rows.forEachIndexed { r, row ->
                if (r > 0) append("; ")
                row.forEachIndexed { c, cell ->
                    if (c > 0) append(", ")
                    appendMath(cell)
                }
            }
            append(node.right)
        }
    }
}
