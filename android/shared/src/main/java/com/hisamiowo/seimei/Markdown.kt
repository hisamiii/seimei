package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.TextUnitType

sealed interface Block {
    data class Para(val text: AnnotatedString) : Block

    data class Heading(val level: Int, val text: AnnotatedString) : Block

    data class Code(val text: String) : Block

    data class Math(val tex: String) : Block

    data class LocalImage(val path: String, val alt: String) : Block

    data class Quote(val blocks: List<Block>) : Block

    data class Bullets(val ordered: Boolean, val start: Int, val items: List<List<Block>>) : Block

    data object Rule : Block

    data class Table(val head: List<AnnotatedString>, val rows: List<List<AnnotatedString>>) : Block
}

data class MdColors(val link: Color, val codeBg: Color)

private val INLINE =
    Regex(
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
    val path = runCatching { java.net.URLDecoder.decode(body, "UTF-8") }.getOrDefault(body)
    val m = FILE_FRAG.matchEntire(parts.getOrNull(1) ?: "")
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
    private val codeStyle =
        SpanStyle(fontFamily = FontFamily.Monospace, background = c.codeBg, fontSize = CODE_EM)
    private val linkStyle = SpanStyle(color = c.link, textDecoration = TextDecoration.Underline)
    private val fileStyle =
        SpanStyle(
            color = c.link,
            fontFamily = FontFamily.Monospace,
            background = c.codeBg,
            fontSize = CODE_EM,
        )

    private fun AnnotatedString.Builder.styled(style: SpanStyle, text: String) =
        withStyle(style) { inline(text) }

    private fun AnnotatedString.Builder.inline(src: String) {
        var at = 0
        for (m in INLINE.findAll(src)) {
            append(src.substring(at, m.range.first))
            at = m.range.last + 1
            val g = m.groupValues
            when {
                g[1].isNotEmpty() -> withStyle(codeStyle) { append(g[1]) }
                g[2].isNotEmpty() || g[3].isNotEmpty() || g[4].isNotEmpty() ->
                    appendMath(g[2].ifEmpty { g[3].ifEmpty { g[4] } })
                g[6].isNotEmpty() -> fileLink(g[5], g[6])
                g[7].isNotEmpty() -> link(g[8]) { inline(g[7]) }
                g[9].isNotEmpty() -> link(g[9]) { append(g[9]) }
                g[10].isNotEmpty() -> styled(SpanStyle(fontWeight = FontWeight.SemiBold), g[10])
                g[11].isNotEmpty() ->
                    styled(SpanStyle(textDecoration = TextDecoration.LineThrough), g[11])
                g[12].isNotEmpty() || g[13].isNotEmpty() ->
                    styled(SpanStyle(fontStyle = FontStyle.Italic), g[12].ifEmpty { g[13] })
            }
        }
        append(src.substring(at))
    }

    private fun AnnotatedString.Builder.fileLink(label: String, uri: String) {
        val t = parseFileUri(uri)
        val base = label.ifBlank { t.path.substringAfterLast('/').ifEmpty { "file" } }
        val shown =
            if (t.start > 0 && !HAS_LINE_REF.containsMatchIn(base))
                "$base:${t.start}" + if (t.end > t.start) "-${t.end}" else ""
            else base
        withLink(LinkAnnotation.Url(uri, TextLinkStyles(fileStyle))) { append(shown) }
    }

    private fun AnnotatedString.Builder.link(
        url: String,
        body: AnnotatedString.Builder.() -> Unit,
    ) = withLink(LinkAnnotation.Url(url, TextLinkStyles(linkStyle))) { body() }

    fun inline(src: String): AnnotatedString = buildAnnotatedString { inline(src) }

    private fun lines(lines: List<String>, joined: String = "\n"): AnnotatedString =
        buildAnnotatedString {
            lines.forEachIndexed { i, l ->
                if (i > 0) append(joined)
                inline(l)
            }
        }

    private fun isMathBlock(line: String): Boolean {
        val t = line.trim()
        val close =
            when {
                t.startsWith("$$") -> "$$"
                t.startsWith("\\[") -> "\\]"
                else -> return false
            }
        val rest = t.substring(2)
        return close !in rest ||
            (rest.endsWith(close) &&
                rest.indexOf(close) == rest.length - close.length &&
                rest.length > close.length)
    }

    private fun localImageLine(line: String): Block.LocalImage? {
        val m = LOCAL_IMG_LINE.matchEntire(line) ?: return null
        val t = parseFileUri(m.groupValues[2])
        return if (LOCAL_IMG_EXT.containsMatchIn(t.path)) Block.LocalImage(t.path, m.groupValues[1])
        else null
    }

    private fun indent(l: String) = l.length - l.trimStart().length

    private fun isTable(ls: List<String>, i: Int) =
        '|' in ls[i] && i + 1 < ls.size && TABLE_SEP.matches(ls[i + 1])

    private fun startsBlock(ls: List<String>, i: Int) =
        FENCE.containsMatchIn(ls[i]) ||
            isMathBlock(ls[i]) ||
            localImageLine(ls[i]) != null ||
            HEADING.matches(ls[i]) ||
            ls[i].startsWith(">") ||
            ITEM.matches(ls[i]) ||
            RULE.matches(ls[i]) ||
            isTable(ls, i)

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
            val m = ITEM.matchEntire(l)
            if (m != null && m.groupValues[1].length == base) {
                if (ordered(l) != isOrdered) break
                items += mutableListOf(m.groupValues[3])
            } else if (l.isBlank()) {
                val next = ls.getOrNull(i + 1) ?: break
                if (indent(next) <= base && !same(next)) break
            } else if (indent(l) > base && items.isNotEmpty()) {
                val drop = l.take(minOf(l.length, base + 4)).takeWhile { it.isWhitespace() }.length
                items.last().add(l.substring(drop))
            } else break
            i++
        }
        val first =
            ITEM.find(ls[start])!!.groupValues[2].takeWhile { it.isDigit() }.toIntOrNull() ?: 1
        val blocks = items.map { item ->
            buildList {
                add(Block.Para(inline(item[0])))
                if (item.size > 1) addAll(parse(item.drop(1).joinToString("\n")))
            }
        }
        return Block.Bullets(isOrdered, first, blocks) to i
    }

    private fun fenceBlock(ls: List<String>, start: Int, mark: String): Pair<Block, Int> {
        val body = ArrayList<String>()
        var j = start + 1
        while (j < ls.size && !ls[j].trim().startsWith(mark)) body += ls[j++]
        return Block.Code(body.joinToString("\n")) to j + 1
    }

    private fun mathBlock(ls: List<String>, start: Int): Pair<Block, Int> {
        val t = ls[start].trim()
        val close = if (t.startsWith("$$")) "$$" else "\\]"
        val rest = t.substring(2).trim()
        if (rest.endsWith(close) && rest.length > close.length)
            return Block.Math(rest.dropLast(close.length).trim()) to start + 1
        val body = ArrayList<String>()
        if (rest.isNotEmpty()) body += rest
        var i = start + 1
        while (i < ls.size) {
            val cur = ls[i].trim()
            if (cur.endsWith(close)) {
                val head = cur.dropLast(close.length).trim()
                if (head.isNotEmpty()) body += head
                i++
                break
            }
            body += ls[i++]
        }
        return Block.Math(body.joinToString("\n")) to i
    }

    private fun quoteBlock(ls: List<String>, start: Int): Pair<Block, Int> {
        val body = ArrayList<String>()
        var i = start
        while (i < ls.size && ls[i].startsWith(">")) body += ls[i++].replace(QUOTE_PREFIX, "")
        return Block.Quote(parse(body.joinToString("\n"))) to i
    }

    private fun tableBlock(ls: List<String>, start: Int): Pair<Block, Int> {
        val head = cells(ls[start])
        val rows = ArrayList<List<AnnotatedString>>()
        var i = start + 2
        while (i < ls.size && '|' in ls[i] && ls[i].isNotBlank()) rows += cells(ls[i++])
        return Block.Table(head, rows) to i
    }

    private fun paraBlock(ls: List<String>, start: Int): Pair<Block, Int> {
        val para = arrayListOf(ls[start])
        var i = start + 1
        while (i < ls.size && ls[i].isNotBlank() && !startsBlock(ls, i)) para += ls[i++]
        return Block.Para(lines(para)) to i
    }

    fun parse(src: String): List<Block> = blocks(norm(src).split('\n'), null)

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
            val (block, next) =
                when {
                    fence != null -> fenceBlock(ls, i, fence.groupValues[1])
                    isMathBlock(line) -> mathBlock(ls, i)
                    img != null -> img to i + 1
                    heading != null ->
                        Block.Heading(
                            heading.groupValues[1].length,
                            inline(heading.groupValues[2]),
                        ) to i + 1
                    RULE.matches(line) -> Block.Rule to i + 1
                    line.startsWith(">") -> quoteBlock(ls, i)
                    isTable(ls, i) -> tableBlock(ls, i)
                    ITEM.matches(line) -> list(ls, i)
                    else -> paraBlock(ls, i)
                }
            out += block
            i = next
        }
        return out
    }

    companion object {
        val CODE_EM = TextUnit(0.9f, TextUnitType.Em)

        internal fun norm(src: String) = src.replace("\r\n", "\n").replace('\r', '\n')
    }
}

class MdStream(private val md: Markdown) {
    private var src = ""
    private var blocks = emptyList<Block>()
    private var starts = IntArray(0)
    private var firm = -1

    fun parse(src: String): List<Block> {
        var keep = 0
        if (src.startsWith(this.src))
            while (keep + 1 < starts.size && starts[keep + 1] <= firm) keep++
        val from = if (keep > 0) starts[keep] else 0
        val text = Markdown.norm(src)
        val ls = text.substring(from).split('\n')
        val at = ArrayList<Int>()
        val tail = md.blocks(ls, at)
        var o = from
        val offs = IntArray(ls.size) { k -> o.also { o += ls[k].length + 1 } }
        val old = starts
        starts = IntArray(keep + at.size) { if (it < keep) old[it] else offs[at[it - keep]] }
        blocks = blocks.subList(0, keep) + tail
        val last = text.lastIndexOf('\n')
        firm = if (last > 0) text.lastIndexOf('\n', last - 1) else -1
        this.src = src
        return blocks
    }
}
