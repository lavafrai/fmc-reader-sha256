package ru.lavafrai.reader.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.size
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Fill
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

// Paths use the view boxes from docs/design/companion/{icons,art}.js.
internal enum class Glyph(data: String) {
    Bluetooth("M6 6l11.5 11.5L12 22V2l5.5 4.5L6 18"),
    Upload("M12 16V3M7 8l5-5 5 5M4 16v3q0 2 2 2h12q2 0 2-2v-3"),
    Download("M12 3v12m-5-5 5 5 5-5M4 16v3q0 2 2 2h12q2 0 2-2v-3"),
    Plus("M12 5v14M5 12h14"),
    Back("M20 12H4m7-7-7 7 7 7"),
    Search("M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0ZM16 16l5 5"),
    Close("M6 6l12 12M6 18 18 6"),
    More("M12 5v.1M12 12v.1M12 19v.1"),
    Down("m6 9 6 6 6-6"),
    Up("m6 15 6-6 6 6"),
    Eye("M2 12s3.7-7 10-7 10 7 10 7-3.7 7-10 7-10-7-10-7Zm13 0a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z"),
    Edit("m4 15 12-12q1-1 2 0l3 3q1 1 0 2L9 20l-6 1Zm10-10 5 5"),
    Undo("M9 5 3 11l6 6m-6-6h10q7 0 7 7v1"),
    Redo("M15 5l6 6-6 6m6-6H11q-7 0-7 7v1"),
    List("M8 6h13M8 12h13M8 18h13M3 6h.5M3 12h.5M3 18h.5"),
    Task("M4 4h16v16H4Zm4 8 3 3 5-6"),
    Save("M6 3H4Q3 3 3 5v14q0 2 2 2h14q2 0 2-2V8l-5-5H6Zm1 0v6h9V3m-9 18v-8h10v8"),
    Copy("M8 8h13v13H8ZM4 16H3V3h13v1"),
    Trash("M3 6h18M9 6V3h6v3m-10 0 1 13q0 2 2 2h8q2 0 2-2l1-13m-9 4v7m4-7v7"),
    Write("M6 2h8l5 5v13q0 2-2 2H6q-2 0-2-2V4q0-2 2-2ZM14 2v6h5M8 12h7m-7 4h5"),
    Format("M2 18V6h20v12ZM5 15V9l3 3 3-3v6m6-6v6m-2-2 2 2 2-2");

    val path = PathParser().parsePathString(data).toPath()
}

private fun stroke(width: Float) = Stroke(width, cap = StrokeCap.Round, join = StrokeJoin.Round)

@Composable
internal fun Symbol(glyph: Glyph, size: Dp = 22.dp, color: Color = LocalContentColor.current) {
    Canvas(Modifier.size(size)) {
        scale(this.size.width / 24f, pivot = Offset.Zero) {
            drawPath(glyph.path, color, style = stroke(if (glyph == Glyph.More) 3.6f else 1.85f))
        }
    }
}

@Composable
internal fun Tool(glyph: Glyph, label: String, enabled: Boolean = true, action: () -> Unit) {
    IconButton(
        onClick = action,
        enabled = enabled,
        modifier = Modifier.semantics { contentDescription = label },
    ) {
        Symbol(glyph, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = if (enabled) 1f else .4f))
    }
}

private fun DrawScope.shape(data: String, color: Color, width: Float = 0f) {
    drawPath(PathParser().parsePathString(data).toPath(), color, style = if (width > 0) stroke(width) else Fill)
}

@Composable
internal fun FileIcon(markdown: Boolean) {
    val color = if (markdown) MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.secondary
    Canvas(Modifier.size(22.dp, 26.dp)) {
        scale(size.width / 26f, pivot = Offset.Zero) {
            shape("M2 4q0-3 3-3h10l9 9v16q0 3-3 3H5q-3 0-3-3z", color)
            shape("M15 1v6q0 3 3 3h6", Color.White.copy(alpha = .58f))
            shape(
                if (markdown) "M6 22v-7l3 4 3-4v7M18 15v7m-2-2 2 2 2-2" else "M7 15h12M7 19h12M7 23h7",
                Color.White, 1.7f,
            )
        }
    }
}

private val ink = Color(0xff232527)
private val lime = Color(0xffd8fa70)
private val violet = Color(0xffb7adff)

@Composable
internal fun ReaderWatch(modifier: Modifier) {
    Canvas(modifier.aspectRatio(360f / 250f)) {
        scale(size.width / 360f, pivot = Offset.Zero) {
            shape(
                "M76 84C64 37 121 18 151 49C162 6 227 9 234 54C274 21 319 64 291 104" +
                    "C347 109 335 175 284 169C296 217 238 234 207 202C185 244 133 232 130 198" +
                    "C80 231 43 182 74 152C19 145 29 82 76 84Z",
                Color(0xffded9ff),
            )
            translate(178f, 125f) {
                rotate(-16f, Offset.Zero) {
                    drawRoundRect(ink, Offset(-38f, -116f), Size(76f, 231f), CornerRadius(14f))
                    drawRoundRect(Color(0xff45484b), Offset(-36f, -114f), Size(69f, 225f), CornerRadius(13f))
                    shape("M-33-83V-102Q-33-111-24-111H13M-33 82V99Q-33 107-24 107", Color(0xff65676a), 2f)
                    shape("M27-107V101", Color(0xff303236), 3f)
                    shape("M-7 92H3M-7 104H3", ink, 8f)
                    val lugs = "M-53-48L-45-78Q-44-83-37-83H37Q44-83 45-78L53-48V48L45 78Q44 83 37 83H-37Q-44 83-45 78L-53 48Z"
                    shape(lugs, Color(0xff303236))
                    shape(lugs, ink, 2.5f)
                    shape("M-45-66L-42-76Q-41-80-37-80H36M-45 66L-42 76Q-41 80-37 80H-16", Color(0xff7c8085), 2f)
                    drawRoundRect(ink, Offset(72f, -13f), Size(16f, 26f), CornerRadius(5f))
                    shape("M80-8H85M80-4H85M80 0H85M80 4H85M80 8H85", Color(0xff5b6065), 1.8f)
                    shape("M79-10V10", lime, 2f)
                    drawCircle(Color(0xff18191b), 77f, Offset(2f, 4f))
                    drawCircle(ink, 79f, Offset.Zero)
                    drawCircle(Color(0xff565b60), 76f, Offset.Zero)
                    shape("M-74 0A74 74 0 0 1 43-60M74 0A74 74 0 0 1 48 56", Color(0xffadafb6), 2.5f)
                    drawCircle(Color(0xff151619), 70f, Offset.Zero)
                    shape("M-65-5A65 65 0 0 1 21-62", Color(0xff424448), 1.5f)
                    shape(
                        "M-2-34Q-15-44-36-40Q-40-39-40-35V9Q-40 13-36 12Q-15 9-2 18Z" +
                            "M2-34Q15-44 36-40Q40-39 40-35V9Q40 13 36 12Q15 9 2 18Z",
                        lime,
                    )
                    shape("M20-41L20-19L26-24L32-20V-41Z", ink)
                    shape("M-31-27Q-20-28-11-24M-31-18Q-20-19-11-15M-31-9Q-24-10-19-8", Color(0xff779040), 2.5f)
                    shape("M-28 31H28", Color.White, 5.5f)
                    shape("M-17 42H17", violet, 5.5f)
                }
            }
        }
    }
}

@Composable
internal fun WatchDial(modifier: Modifier) {
    Canvas(modifier) {
        translate(top = size.height / 2f - size.width * 62 / 168) {
            scale(size.width / 168f, pivot = Offset.Zero) {
                shape(
                    "M60 7q24-18 37 2 33-14 40 14 34 3 20 35 25 22-4 40 7 26-21 25l-91 4" +
                        "q-26-5-16-30-28-12-9-35-20-26 8-36-2-16 16-19",
                    Color(0xffc6bcff),
                )
                val pivot = Offset(100f, 62f)
                rotate(18f, pivot) {
                    drawRect(Color(0xff42404c), Offset(76f, -25f), Size(48f, 180f))
                    for (y in -24..156 step 4) {
                        drawLine(Color(0xff302e38), Offset(81f, y.toFloat()), Offset(119f, y.toFloat()), 2f)
                    }
                    drawRoundRect(ink, Offset(137f, 46f), Size(8f, 18f), CornerRadius(3f))
                    drawCircle(Color(0xff5c5b62), 42f, pivot)
                    drawCircle(Color(0xff17181a), 39f, pivot)
                    repeat(12) {
                        rotate(30f * it, pivot) {
                            drawLine(Color(0xff48494e), Offset(100f, 28f), Offset(100f, 32f), 1.5f)
                        }
                    }
                    drawArc(lime, -90f, 92f, false, Offset(67f, 29f), Size(66f, 66f), style = stroke(4f))
                    shape("m85 57 15 5 13-17", Color.White, 5f)
                    shape("m100 62 8 23", violet, 2.5f)
                    drawCircle(violet, 3f, pivot)
                }
            }
        }
    }
}
