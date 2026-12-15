package ru.lavafrai.reader.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

@Composable
internal fun Preview(
    text: String,
    markdown: Boolean,
    scroll: LazyListState,
    toggle: (Int, Boolean) -> String,
) {
    var index by remember(markdown) { mutableStateOf<PreviewLines?>(null) }
    val rows = index
    if (rows == null || rows.source != text) {
        LaunchedEffect(text, markdown) {
            index = withContext(Dispatchers.Default) {
                PreviewLines(text, markdown) { ensureActive() }
            }
        }
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            CircularProgressIndicator()
        }
        return
    }

    val updateTask: (Int, Boolean) -> Unit = { offset, checked ->
        rows.checkboxChanged(offset, toggle(offset, checked))
    }
    var address by remember { mutableStateOf<String?>(null) }
    SelectionContainer {
        LazyColumn(
            Modifier.fillMaxSize(), state = scroll,
            contentPadding = PaddingValues(start = 20.dp, end = 20.dp, top = 22.dp, bottom = 54.dp),
        ) {
            if (text.isEmpty()) item { Text("Здесь пока нет текста", color = colors.onSurfaceVariant) }
            items(rows.size) { index ->
                val row = rows[index]
                val source = text.substring(row.start, row.end)
                when {
                    !markdown -> Text(source, fontSize = 17.sp, lineHeight = 28.sp)
                    row.code -> Text(
                        source, Modifier.fillMaxWidth().background(colors.surfaceVariant).padding(horizontal = 10.dp),
                        fontFamily = FontFamily.Monospace, fontSize = 15.sp, lineHeight = 23.sp,
                    )
                    else -> MarkdownLine(source, row.start, updateTask) { address = it }
                }
            }
        }
    }
    address?.let { link ->
        ReaderDialog("Адрес ссылки", { address = null }) {
            SelectionContainer { Text(link) }
            TextButton(onClick = { address = null }, modifier = Modifier.align(Alignment.End)) { Text("Закрыть") }
        }
    }
}

@Composable
private fun MarkdownLine(
    source: String,
    offset: Int,
    toggle: (Int, Boolean) -> Unit,
    link: (String) -> Unit,
) {
    val trimmed = source.trimStart()
    if (trimmed.isEmpty()) {
        Spacer(Modifier.height(14.dp))
        return
    }
    val first = trimmed.first()
    if (first in "-*_" && trimmed.all { it == first || it in " \t" } && trimmed.count { it == first } >= 3) {
        HorizontalDivider(Modifier.padding(vertical = 14.dp))
        return
    }
    val prefix = MarkdownPrefix(source)
    val content = prefix.content
    val marker = prefix.marker
    val checked = prefix.checked
    val scheme = colors
    val richText = remember(content, scheme) { buildAnnotatedString { inlineText(content, scheme, 0, link) } }
    val indent = if (marker != null && (source.startsWith("  ") || source.startsWith("\t"))) 18.dp else 0.dp
    val touch = if (prefix.checkbox != null) {
        val at = offset + prefix.checkbox
        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(checked, role = Role.Checkbox) { toggle(at, it) }
    } else Modifier
    Row(
        Modifier.fillMaxWidth().padding(start = indent).then(touch).height(IntrinsicSize.Min),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (prefix.quote) {
            Box(Modifier.width(3.dp).fillMaxHeight().background(colors.tertiary))
            Spacer(Modifier.width(14.dp))
        }
        if (prefix.checkbox != null) {
            Checkbox(
                checked, onCheckedChange = null,
                colors = CheckboxDefaults.colors(checkedColor = colors.secondary, checkmarkColor = colors.surface),
            )
            Spacer(Modifier.width(16.dp))
        } else if (marker != null) {
            Text(if (marker.length == 1) "•" else marker, Modifier.align(Alignment.Top).padding(end = 10.dp))
        }
        if (prefix.level != null) {
            val size = when (prefix.level) { 1 -> 32; 2 -> 23; else -> 20 }
            Text(
                richText, Modifier.padding(top = if (offset > 0) 12.dp else 0.dp, bottom = 10.dp),
                fontSize = size.sp, lineHeight = (size + 5).sp, letterSpacing = (-.6).sp, fontWeight = FontWeight.Bold,
            )
        } else Text(
            richText, fontSize = if (prefix.quote) 16.sp else 17.sp, lineHeight = if (prefix.quote) 25.sp else 28.sp,
            color = if (prefix.quote || checked) colors.onSurfaceVariant else colors.onSurface,
            textDecoration = if (checked) TextDecoration.LineThrough else null,
        )
    }
}

private val inlineMarkup = Regex(
    """\\[\p{P}\p{S}]|(`{1,2})(.{1,382}?)\1|(!?)\[([^\[\]]{1,382})]\(([^\s]{1,1024}?)\)""" +
        """|<((?:https?://|mailto:)[^\s<>]{1,1024})>|<(ins|sub|sup)>(.{1,382}?)</\7>""" +
        """|(\*{1,3}|_{1,3}|==|~~)(\S(?:.{0,380}?\S)?)\9""",
)

internal fun AnnotatedString.Builder.inlineText(
    text: String,
    scheme: ColorScheme,
    depth: Int,
    link: (String) -> Unit,
) {
    if (depth == 4) {
        append(text)
        return
    }
    var cursor = 0
    inlineMarkup.findAll(text).forEach { match ->
        append(text, cursor, match.range.first)
        cursor = match.range.last + 1
        val group = match.groupValues
        when {
            match.value.startsWith('\\') -> append(match.value.drop(1))
            group[3] == "!" -> append(group[4])
            group[5].isNotEmpty() || group[6].isNotEmpty() -> {
                val url = group[5].ifEmpty { group[6] }
                val style = SpanStyle(color = scheme.primary, textDecoration = TextDecoration.Underline)
                // Never let an imported file open an external URL or fetch a remote image.
                withLink(LinkAnnotation.Clickable(url, TextLinkStyles(style)) { link(url) }) {
                    append(group[4].ifEmpty { url })
                }
            }
            match.value.encodeToByteArray().size > 384 -> append(match.value)
            group[1].isNotEmpty() -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = scheme.surfaceVariant)) {
                append(group[2])
            }
            else -> {
                val style = when (group[7].ifEmpty { group[9] }) {
                    "ins" -> SpanStyle(textDecoration = TextDecoration.Underline)
                    "sub" -> SpanStyle(baselineShift = BaselineShift.Subscript, fontSize = 12.sp)
                    "sup" -> SpanStyle(baselineShift = BaselineShift.Superscript, fontSize = 12.sp)
                    "*", "_" -> SpanStyle(fontStyle = FontStyle.Italic)
                    "**", "__" -> SpanStyle(fontWeight = FontWeight.Bold)
                    "~~" -> SpanStyle(textDecoration = TextDecoration.LineThrough)
                    "==" -> SpanStyle(background = scheme.secondaryContainer, color = scheme.onSecondaryContainer)
                    else -> SpanStyle(fontWeight = FontWeight.Bold, fontStyle = FontStyle.Italic)
                }
                withStyle(style) { inlineText(group[8].ifEmpty { group[10] }, scheme, depth + 1, link) }
            }
        }
    }
    append(text, cursor, text.length)
}
