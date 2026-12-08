package com.hisamiowo.seimei

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Native 2D Compose layout for display math blocks (`$$...$$` / `\[...\]`). */
@Composable
fun MathBlock(node: MathNode, size: Int, color: Color) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val minW = (maxWidth - 28.dp).coerceAtLeast(0.dp)
        val scroll = rememberScrollState()
        Box(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(12.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerLowest)
                .sideScroll(scroll)
                .padding(horizontal = 14.dp, vertical = 12.dp),
        ) {
            Box(Modifier.widthIn(min = minW), contentAlignment = Alignment.Center) {
                MathExpr(node, size = size * 1.06f, color = color)
            }
        }
    }
}

@Composable
private fun MathExpr(
    node: MathNode,
    size: Float,
    color: Color,
    bold: Boolean = false,
    forceItalic: Boolean = false,
    mono: Boolean = false,
) {
    val s = size.coerceAtLeast(10f)
    val family = if (mono) FontFamily.Monospace else FontFamily.Serif
    val weight = if (bold) FontWeight.Bold else FontWeight.Normal

    when (node) {
        is MathNode.Row -> Row(verticalAlignment = Alignment.CenterVertically) {
            for (item in node.items) MathExpr(item, s, color, bold, forceItalic, mono)
        }
        is MathNode.Ident -> Text(
            node.text,
            color = color,
            fontSize = s.sp,
            lineHeight = (s * 1.25f).sp,
            fontFamily = family,
            fontWeight = weight,
            fontStyle = if (node.italic || forceItalic) FontStyle.Italic else FontStyle.Normal,
            softWrap = false,
        )
        is MathNode.Num -> Text(
            node.text,
            color = color,
            fontSize = s.sp,
            lineHeight = (s * 1.25f).sp,
            fontFamily = family,
            fontWeight = weight,
            softWrap = false,
        )
        is MathNode.Text -> Text(
            node.text,
            color = color,
            fontSize = (s * 0.94f).sp,
            lineHeight = (s * 1.25f).sp,
            fontFamily = if (mono) FontFamily.Monospace else FontFamily.SansSerif,
            fontWeight = weight,
            softWrap = false,
        )
        is MathNode.Space -> Spacer(Modifier.width((s * node.em).dp))
        is MathNode.Op -> {
            val opSize = if (node.large) s * 1.45f else s
            val pad = if (node.spaced) (s * 0.22f).dp else if (node.large) (s * 0.12f).dp else 0.dp
            Text(
                node.text,
                color = color,
                fontSize = opSize.sp,
                lineHeight = (opSize * 1.12f).sp,
                fontFamily = family,
                fontWeight = weight,
                softWrap = false,
                modifier = if (pad > 0.dp) Modifier.padding(horizontal = pad) else Modifier,
            )
        }
        is MathNode.Frac -> Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            modifier = Modifier.width(IntrinsicSize.Max).padding(horizontal = 3.dp),
        ) {
            val sub = (s * 0.86f).coerceAtLeast(10f)
            Box(Modifier.padding(horizontal = 3.dp, vertical = 1.dp)) {
                MathExpr(node.num, sub, color, bold, forceItalic, mono)
            }
            if (node.bar) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .padding(vertical = 2.dp)
                        .height(1.dp)
                        .background(color.copy(alpha = 0.85f)),
                )
            } else {
                Spacer(Modifier.height(3.dp))
            }
            Box(Modifier.padding(horizontal = 3.dp, vertical = 1.dp)) {
                MathExpr(node.den, sub, color, bold, forceItalic, mono)
            }
        }
        is MathNode.Sqrt -> Row(verticalAlignment = Alignment.CenterVertically) {
            val deg = node.degree
            if (deg != null) {
                Box(Modifier.padding(bottom = (s * 0.55f).dp)) {
                    MathExpr(deg, (s * 0.62f).coerceAtLeast(9f), color, bold, forceItalic, mono)
                }
            }
            val strokeColor = color.copy(alpha = 0.9f)
            Box(
                Modifier
                    .padding(horizontal = 2.dp)
                    .drawBehind {
                        val w = this.size.width
                        val h = this.size.height
                        val hookW = (s * 0.62f).dp.toPx().coerceAtMost(w * 0.45f)
                        val stroke = Stroke(width = 1.25.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round)
                        val topY = 1.5.dp.toPx()
                        val path = Path().apply {
                            moveTo(0f, h * 0.58f)
                            lineTo(hookW * 0.30f, h * 0.50f)
                            lineTo(hookW * 0.58f, h - 1.dp.toPx())
                            lineTo(hookW, topY)
                            lineTo(w, topY)
                        }
                        drawPath(path, strokeColor, style = stroke)
                    }
                    .padding(start = (s * 0.72f).dp, top = 4.dp, end = 3.dp, bottom = 1.dp),
            ) {
                MathExpr(node.body, s, color, bold, forceItalic, mono)
            }
        }
        is MathNode.Script -> {
            val scriptSize = (s * 0.70f).coerceAtLeast(9.5f)
            val sup = node.sup
            val sub = node.sub
            if (node.underOver) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier.padding(horizontal = 2.dp),
                ) {
                    if (sup != null) MathExpr(sup, scriptSize, color, bold, forceItalic, mono)
                    MathExpr(node.base, s, color, bold, forceItalic, mono)
                    if (sub != null) MathExpr(sub, scriptSize, color, bold, forceItalic, mono)
                }
            } else {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    MathExpr(node.base, s, color, bold, forceItalic, mono)
                    when {
                        sup != null && sub != null -> Column(
                            verticalArrangement = Arrangement.spacedBy(1.dp),
                            modifier = Modifier.padding(start = 1.dp),
                        ) {
                            MathExpr(sup, scriptSize, color, bold, forceItalic, mono)
                            MathExpr(sub, scriptSize, color, bold, forceItalic, mono)
                        }
                        sup != null -> Box(Modifier.padding(start = 1.dp, bottom = (s * 0.42f).dp)) {
                            MathExpr(sup, scriptSize, color, bold, forceItalic, mono)
                        }
                        sub != null -> Box(Modifier.padding(start = 1.dp, top = (s * 0.42f).dp)) {
                            MathExpr(sub, scriptSize, color, bold, forceItalic, mono)
                        }
                    }
                }
            }
        }
        is MathNode.Delim -> Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.height(IntrinsicSize.Min),
        ) {
            if (node.left.isNotEmpty()) StretchyDelim(node.left, s, color)
            Box(Modifier.padding(horizontal = 1.dp)) {
                MathExpr(node.body, s, color, bold, forceItalic, mono)
            }
            if (node.right.isNotEmpty()) StretchyDelim(node.right, s, color)
        }
        is MathNode.Accent -> Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            modifier = Modifier.width(IntrinsicSize.Max).padding(horizontal = 1.dp),
        ) {
            if (!node.under) {
                if (node.mark == "¯") {
                    Box(Modifier.fillMaxWidth().padding(bottom = 1.dp).height(1.dp).background(color.copy(alpha = 0.85f)))
                } else {
                    Text(node.mark, color = color, fontSize = (s * 0.72f).sp, lineHeight = (s * 0.72f).sp, fontFamily = family, softWrap = false)
                }
            }
            MathExpr(node.body, s, color, bold, forceItalic, mono)
            if (node.under) {
                if (node.mark == "_") {
                    Box(Modifier.fillMaxWidth().padding(top = 1.dp).height(1.dp).background(color.copy(alpha = 0.85f)))
                } else {
                    Text(node.mark, color = color, fontSize = (s * 0.72f).sp, lineHeight = (s * 0.72f).sp, fontFamily = family, softWrap = false)
                }
            }
        }
        is MathNode.Styled -> MathExpr(
            node.body,
            s,
            color,
            bold = bold || node.bold,
            forceItalic = forceItalic || node.italic,
            mono = mono || node.mono,
        )
        is MathNode.Matrix -> Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.height(IntrinsicSize.Min).padding(horizontal = 2.dp),
        ) {
            if (node.left.isNotEmpty()) StretchyDelim(node.left, s, color)
            Column(
                verticalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
            ) {
                for (row in node.rows) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        for (cell in row) MathExpr(cell, (s * 0.92f).coerceAtLeast(10f), color, bold, forceItalic, mono)
                    }
                }
            }
            if (node.right.isNotEmpty()) StretchyDelim(node.right, s, color)
        }
    }
}

private val STRETCHY_DELIMS = setOf("(", ")", "[", "]", "{", "}", "|", "‖", "⟨", "⟩", "⌊", "⌋", "⌈", "⌉")

/** Stretchy vector delimiter matching the intrinsic height of fractions, matrices, and cases. */
@Composable
private fun StretchyDelim(sym: String, size: Float, color: Color) {
    val w = when (sym) {
        "|", "‖" -> 6.dp
        else -> (size * 0.45f).dp.coerceIn(7.dp, 12.dp)
    }
    val strokeColor = color.copy(alpha = 0.9f)
    if (sym !in STRETCHY_DELIMS) {
        Text(sym, color = color, fontSize = size.sp, fontFamily = FontFamily.Serif, softWrap = false)
        return
    }
    Canvas(Modifier.width(w).fillMaxHeight().padding(vertical = 1.dp)) {
        val cw = this.size.width
        val ch = this.size.height
        val sw = 1.3.dp.toPx()
        val st = Stroke(width = sw, cap = StrokeCap.Round, join = StrokeJoin.Round)
        val pad = sw
        when (sym) {
            "(" -> drawPath(Path().apply {
                moveTo(cw - pad, pad)
                quadraticTo(pad, ch * 0.5f, cw - pad, ch - pad)
            }, strokeColor, style = st)
            ")" -> drawPath(Path().apply {
                moveTo(pad, pad)
                quadraticTo(cw - pad, ch * 0.5f, pad, ch - pad)
            }, strokeColor, style = st)
            "[" -> drawPath(Path().apply {
                moveTo(cw - pad, pad)
                lineTo(pad + 1f, pad)
                lineTo(pad + 1f, ch - pad)
                lineTo(cw - pad, ch - pad)
            }, strokeColor, style = st)
            "]" -> drawPath(Path().apply {
                moveTo(pad, pad)
                lineTo(cw - pad - 1f, pad)
                lineTo(cw - pad - 1f, ch - pad)
                lineTo(pad, ch - pad)
            }, strokeColor, style = st)
            "{" -> drawPath(Path().apply {
                val mid = cw * 0.55f
                moveTo(cw - pad, pad)
                cubicTo(mid, pad, mid, ch * 0.45f, pad, ch * 0.5f)
                cubicTo(mid, ch * 0.55f, mid, ch - pad, cw - pad, ch - pad)
            }, strokeColor, style = st)
            "}" -> drawPath(Path().apply {
                val mid = cw * 0.45f
                moveTo(pad, pad)
                cubicTo(mid, pad, mid, ch * 0.45f, cw - pad, ch * 0.5f)
                cubicTo(mid, ch * 0.55f, mid, ch - pad, pad, ch - pad)
            }, strokeColor, style = st)
            "|" -> drawLine(strokeColor, Offset(cw * 0.5f, pad), Offset(cw * 0.5f, ch - pad), strokeWidth = sw)
            "‖" -> {
                drawLine(strokeColor, Offset(cw * 0.30f, pad), Offset(cw * 0.30f, ch - pad), strokeWidth = sw)
                drawLine(strokeColor, Offset(cw * 0.70f, pad), Offset(cw * 0.70f, ch - pad), strokeWidth = sw)
            }
            "⟨" -> drawPath(Path().apply {
                moveTo(cw - pad, pad); lineTo(pad, ch * 0.5f); lineTo(cw - pad, ch - pad)
            }, strokeColor, style = st)
            "⟩" -> drawPath(Path().apply {
                moveTo(pad, pad); lineTo(cw - pad, ch * 0.5f); lineTo(pad, ch - pad)
            }, strokeColor, style = st)
            "⌊" -> drawPath(Path().apply {
                moveTo(pad + 1f, pad); lineTo(pad + 1f, ch - pad); lineTo(cw - pad, ch - pad)
            }, strokeColor, style = st)
            "⌋" -> drawPath(Path().apply {
                moveTo(cw - pad - 1f, pad); lineTo(cw - pad - 1f, ch - pad); lineTo(pad, ch - pad)
            }, strokeColor, style = st)
            "⌈" -> drawPath(Path().apply {
                moveTo(cw - pad, pad); lineTo(pad + 1f, pad); lineTo(pad + 1f, ch - pad)
            }, strokeColor, style = st)
            "⌉" -> drawPath(Path().apply {
                moveTo(pad, pad); lineTo(cw - pad - 1f, pad); lineTo(cw - pad - 1f, ch - pad)
            }, strokeColor, style = st)
        }
    }
}
