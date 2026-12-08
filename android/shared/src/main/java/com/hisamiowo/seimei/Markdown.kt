package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle

/** The small Markdown dialect of seimei's replies, as the web page's md.js reads it. Text is never run as markup. */
sealed interface Block {
    data class Para(val text: AnnotatedString) : Block
    data class Heading(val level: Int, val text: AnnotatedString) : Block
    data class Code(val text: String) : Block
    data class Math(val tex: String, val node: MathNode) : Block
    data class LocalImage(val path: String, val alt: String) : Block
    data class Quote(val blocks: List<Block>) : Block
    data class Bullets(val ordered: Boolean, val start: Int, val items: List<List<Block>>) : Block
    data object Rule : Block
    data class Table(val head: List<AnnotatedString>, val rows: List<List<AnnotatedString>>) : Block
}

data class MdColors(val link: Color, val codeBg: Color)

private val INLINE = Regex(
    "`([^`\\n]+)`" +
        "|(?<!\\\\)\\$\\$((?:\\\\\\$|[^\\n$`])+?)(?<!\\\\)\\$\\$" +
        "|\\\\\\(((?:[^\\\\\\n`]|\\\\[^)\\n])+?)\\\\\\)" +
        "|(?<![\\\\$])\\$(?!\\s)((?:\\\\\\$|[^\\n$`])+?)(?<![\\s\\\\])\\$(?![0-9$])" +
        "|!?\\[([^\\]\\n]*)\\]\\((file:///[^\\s)]+)\\)" +
        "|\\[([^\\]\\n]+)\\]\\((https?://[^\\s)]+)\\)" +
        "|(https?://[^\\s<>()]*[^\\s<>().,;:!?'\"])" +
        "|\\*\\*([^*\\n]+)\\*\\*" +
        "|~~([^~\\n]+)~~" +
        "|(?<![\\w*])\\*([^*\\s](?:[^*\\n]*[^*\\s])?)\\*(?![\\w*])" +
        "|(?<!\\w)_([^_\\n]+)_(?!\\w)"
)
private val LOCAL_IMG_LINE = Regex("^\\s*!\\[([^\\]\\n]*)\\]\\((file:///[^\\s)]+)\\)\\s*$")
private val LOCAL_IMG_EXT = Regex("\\.(png|jpe?g|webp|gif)$", RegexOption.IGNORE_CASE)
private val FILE_FRAG = Regex("^L(\\d+)(?:-L?(\\d+))?$", RegexOption.IGNORE_CASE)
private val HAS_LINE_REF = Regex("[:#]L?\\d")

data class FileTarget(val path: String, val start: Int = 0, val end: Int = 0)

fun parseFileUri(raw: String): FileTarget {
    val parts = raw.split('#', limit = 2)
    val body = parts[0].removePrefix("file://")
    val path = try { java.net.URLDecoder.decode(body, "UTF-8") } catch (_: Exception) { body }
    val frag = parts.getOrNull(1) ?: ""
    val m = FILE_FRAG.matchEntire(frag)
    val start = m?.groupValues?.get(1)?.toIntOrNull() ?: 0
    val end = m?.groupValues?.get(2)?.toIntOrNull()?.takeIf { it > 0 } ?: start
    return FileTarget(path, start, end)
}
private val FENCE = Regex("^\\s*(```|~~~)")
private val ITEM = Regex("^(\\s*)([-*+]|\\d+[.)])\\s+(.*)$")
private val RULE = Regex("^\\s*([-*_])(\\s*\\1){2,}\\s*$")
private val TABLE_SEP = Regex("^\\s*\\|?\\s*:?-+:?\\s*(\\|\\s*:?-+:?\\s*)*\\|?\\s*$")
private val TABLE_SPLIT = Regex("(?<!\\\\)\\|")
private val QUOTE_PREFIX = Regex("^>\\s?")
private val HEADING = Regex("^(#{1,6})\\s+(.*)$")

class Markdown(private val c: MdColors) {
    private fun AnnotatedString.Builder.inline(src: String) {
        var at = 0
        for (m in INLINE.findAll(src)) {
            append(src.substring(at, m.range.first))
            at = m.range.last + 1
            val g = m.groupValues
            when {
                g[1].isNotEmpty() -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = c.codeBg, fontSize = CODE_EM)) { append(g[1]) }
                g[2].isNotEmpty() -> appendMath(parseMath(g[2], display = false))
                g[3].isNotEmpty() -> appendMath(parseMath(g[3], display = false))
                g[4].isNotEmpty() -> appendMath(parseMath(g[4], display = false))
                g[6].isNotEmpty() -> fileLink(g[5], g[6])
                g[7].isNotEmpty() -> link(g[8]) { inline(g[7]) }
                g[9].isNotEmpty() -> link(g[9]) { append(g[9]) }
                g[10].isNotEmpty() -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { inline(g[10]) }
                g[11].isNotEmpty() -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) { inline(g[11]) }
                g[12].isNotEmpty() -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { inline(g[12]) }
                g[13].isNotEmpty() -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { inline(g[13]) }
            }
        }
        append(src.substring(at))
    }

    private fun AnnotatedString.Builder.fileLink(label: String, uri: String) {
        val t = parseFileUri(uri)
        val base = label.ifBlank { t.path.substringAfterLast('/').ifEmpty { "file" } }
        val shown = if (t.start > 0 && !HAS_LINE_REF.containsMatchIn(base)) {
            if (t.end > t.start) "$base:${t.start}-${t.end}" else "$base:${t.start}"
        } else base
        val style = TextLinkStyles(SpanStyle(color = c.link, fontFamily = FontFamily.Monospace, background = c.codeBg, fontSize = CODE_EM))
        withLink(LinkAnnotation.Url(uri, style)) { append(shown) }
    }

    private fun AnnotatedString.Builder.link(url: String, body: AnnotatedString.Builder.() -> Unit) {
        val style = TextLinkStyles(SpanStyle(color = c.link, textDecoration = TextDecoration.Underline))
        withLink(LinkAnnotation.Url(url, style)) { body() }
    }

    fun inline(src: String): AnnotatedString = buildAnnotatedString { inline(src) }

    private fun lines(lines: List<String>, joined: String = "\n"): AnnotatedString = buildAnnotatedString {
        lines.forEachIndexed { i, l ->
            if (i > 0) append(joined)
            inline(l)
        }
    }

    private fun isMathBlock(line: String): Boolean {
        val t = line.trim()
        if (t.startsWith("$$")) {
            val rest = t.substring(2)
            return "$$" !in rest || (rest.endsWith("$$") && rest.indexOf("$$") == rest.length - 2 && rest.length > 2)
        }
        if (t.startsWith("\\[")) {
            val rest = t.substring(2)
            return "\\]" !in rest || (rest.endsWith("\\]") && rest.indexOf("\\]") == rest.length - 2 && rest.length > 2)
        }
        return false
    }

    private fun localImageLine(line: String): Block.LocalImage? {
        val m = LOCAL_IMG_LINE.matchEntire(line) ?: return null
        val t = parseFileUri(m.groupValues[2])
        if (!LOCAL_IMG_EXT.containsMatchIn(t.path)) return null
        return Block.LocalImage(t.path, m.groupValues[1])
    }

    private fun indent(l: String) = l.length - l.trimStart().length
    private fun isTable(ls: List<String>, i: Int) = '|' in ls[i] && i + 1 < ls.size && TABLE_SEP.matches(ls[i + 1])
    private fun startsBlock(ls: List<String>, i: Int) = FENCE.containsMatchIn(ls[i]) || isMathBlock(ls[i]) ||
        localImageLine(ls[i]) != null || HEADING.matches(ls[i]) || ls[i].startsWith(">") ||
        ITEM.matches(ls[i]) || RULE.matches(ls[i]) || isTable(ls, i)

    private fun cells(row: String) =
        row.trim().removePrefix("|").removeSuffix("|").split(TABLE_SPLIT).map { inline(it.trim()) }

    private fun list(ls: List<String>, start: Int): Pair<Block, Int> {
        var i = start
        val base = indent(ls[i])
        fun ordered(l: String) = l.trimStart().firstOrNull()?.isDigit() == true
        val isOrdered = ordered(ls[i])
        fun same(l: String) = ITEM.matches(l) && indent(l) == base && ordered(l) == isOrdered
        val items = ArrayList<MutableList<String>>()
        while (i < ls.size) {
            val l = ls[i]
            val m = ITEM.find(l)
            if (m != null && m.groupValues[1].length == base) {
                if (!same(l)) break
                items.add(mutableListOf(m.groupValues[3]))
            } else if (l.isBlank()) {
                val next = ls.getOrNull(i + 1)
                if (next == null || !(indent(next) > base || same(next))) break
            } else if (indent(l) > base && items.isNotEmpty()) {
                var drop = 0
                val limit = minOf(l.length, base + 4)
                while (drop < limit && l[drop].isWhitespace()) drop++
                items.last().add(l.substring(drop))
            } else break
            i++
        }
        val first = ITEM.find(ls[start])!!.groupValues[2].takeWhile { it.isDigit() }.toIntOrNull() ?: 1
        val blocks = items.map { item ->
            val rest = item.drop(1)
            listOf<Block>(Block.Para(inline(item[0]))) + if (rest.isEmpty()) emptyList() else parse(rest.joinToString("\n"))
        }
        return Block.Bullets(isOrdered, first, blocks) to i
    }

    fun parse(src: String): List<Block> = blocks(norm(src).split('\n'), null)

    /** The blocks of [ls]; [starts] gets the line each block starts on. */
    internal fun blocks(ls: List<String>, starts: MutableList<Int>?): List<Block> {
        val out = ArrayList<Block>()
        var i = 0
        while (i < ls.size) {
            val line = ls[i]
            if (line.isBlank()) {
                i++
                continue
            }
            starts?.add(i)
            val fence = FENCE.find(line)
            val img = localImageLine(line)
            val heading = HEADING.matchEntire(line)
            when {
                fence != null -> {
                    val mark = fence.groupValues[1]
                    val body = ArrayList<String>()
                    i++
                    while (i < ls.size && !ls[i].trim().startsWith(mark)) body.add(ls[i++])
                    i++
                    out.add(Block.Code(body.joinToString("\n")))
                }
                isMathBlock(line) -> {
                    val t = line.trim()
                    val close = if (t.startsWith("$$")) "$$" else "\\]"
                    val rest = t.substring(2).trim()
                    val tex = if (rest.endsWith(close) && rest.length > close.length) {
                        i++
                        rest.dropLast(close.length).trim()
                    } else {
                        val body = ArrayList<String>()
                        if (rest.isNotEmpty()) body.add(rest)
                        i++
                        while (i < ls.size) {
                            val cur = ls[i].trim()
                            if (cur.endsWith(close)) {
                                val head = cur.dropLast(close.length).trim()
                                if (head.isNotEmpty()) body.add(head)
                                i++
                                break
                            }
                            body.add(ls[i++])
                        }
                        body.joinToString("\n")
                    }
                    out.add(Block.Math(tex, parseMath(tex, display = true)))
                }
                img != null -> {
                    out.add(img)
                    i++
                }
                heading != null -> {
                    out.add(Block.Heading(heading.groupValues[1].length, inline(heading.groupValues[2])))
                    i++
                }
                RULE.matches(line) -> {
                    out.add(Block.Rule)
                    i++
                }
                line.startsWith(">") -> {
                    val body = ArrayList<String>()
                    while (i < ls.size && ls[i].startsWith(">")) body.add(ls[i++].replace(QUOTE_PREFIX, ""))
                    out.add(Block.Quote(parse(body.joinToString("\n"))))
                }
                isTable(ls, i) -> {
                    val head = cells(ls[i])
                    val rows = ArrayList<List<AnnotatedString>>()
                    i += 2
                    while (i < ls.size && '|' in ls[i] && ls[i].isNotBlank()) rows.add(cells(ls[i++]))
                    out.add(Block.Table(head, rows))
                }
                ITEM.matches(line) -> {
                    val (b, next) = list(ls, i)
                    out.add(b)
                    i = next
                }
                else -> {
                    val para = arrayListOf(line)
                    i++
                    while (i < ls.size && ls[i].isNotBlank() && !startsBlock(ls, i)) para.add(ls[i++])
                    out.add(Block.Para(lines(para)))
                }
            }
        }
        return out
    }

    companion object {
        val CODE_EM = androidx.compose.ui.unit.TextUnit(0.9f, androidx.compose.ui.unit.TextUnitType.Em)

        internal fun norm(src: String) = src.replace("\r\n", "\n").replace('\r', '\n')
    }
}

/**
 * Parses a text that grows at its end, like a reply as it streams in, with the same result as [Markdown.parse].
 * Each call reparses only from the first block that the new text can still change.
 */
class MdStream(private val md: Markdown) {
    private var src = ""
    private var blocks = emptyList<Block>()
    // The char offset of each block's first line, and of the second-to-last newline, in the normalized text.
    private var starts = IntArray(0)
    private var firm = -1

    fun parse(src: String): List<Block> {
        // Where a block ends depends on its own lines and at most the first two lines of the next block.
        // So the blocks before a block are final once that block's first two lines are complete: it starts at or before firm.
        var keep = 0
        if (src.startsWith(this.src)) while (keep + 1 < starts.size && starts[keep + 1] <= firm) keep++
        val from = if (keep > 0) starts[keep] else 0
        val text = Markdown.norm(src)
        val ls = text.substring(from).split('\n')
        val at = ArrayList<Int>()
        val tail = md.blocks(ls, at)
        val offs = IntArray(ls.size)
        var o = from
        for (k in ls.indices) {
            offs[k] = o
            o += ls[k].length + 1
        }
        val old = starts
        starts = IntArray(keep + at.size) { if (it < keep) old[it] else offs[at[it - keep]] }
        blocks = blocks.subList(0, keep) + tail
        val last = text.lastIndexOf('\n')
        firm = if (last > 0) text.lastIndexOf('\n', last - 1) else -1
        this.src = src
        return blocks
    }
}
