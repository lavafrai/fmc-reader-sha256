package ru.lavafrai.reader.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

@Composable
internal fun SourceEditor(
    field: TextFieldState,
    markdown: Boolean,
    scroll: ScrollState,
    find: Boolean,
    short: Boolean,
    singleBar: Boolean,
    closeSearch: () -> Unit,
) {
    val editor = remember { FocusRequester() }
    var layout by remember { mutableStateOf<(() -> TextLayoutResult?)?>(null) }
    val match = if (find) {
        val bar = if (singleBar) Modifier.heightIn(max = 40.dp) else Modifier
        FindBar(field.text.toString(), bar, closeSearch)
    } else {
        if (!singleBar) EditTools(field, markdown)
        LaunchedEffect(editor) { editor.requestFocus() }
        null
    }
    HorizontalDivider()
    val inset = when {
        singleBar -> 0.dp
        short -> 4.dp
        else -> 16.dp
    }
    val style = TextStyle(fontSize = 17.sp, lineHeight = if (short) 23.sp else 28.sp, color = colors.onSurface)
    val highlight = SpanStyle(color = colors.onPrimaryContainer, background = colors.primaryContainer)
    // Search is only a visual annotation. Never give the editor a selection that typing can replace.
    val transform = remember(match, highlight) {
        match?.let { range ->
            OutputTransformation {
                if (range.end <= length) addStyle(highlight, range.start, range.end)
            }
        }
    }
    if (match != null) LaunchedEffect(match, layout, scroll.viewportSize) {
        val result = layout?.invoke() ?: return@LaunchedEffect
        if (match.start < result.layoutInput.text.length) {
            val line = result.getLineForOffset(match.start)
            scroll.scrollTo((result.getLineTop(line).toInt() - scroll.viewportSize / 3).coerceAtLeast(0))
        }
    }
    BasicTextField(
        state = field, scrollState = scroll, outputTransformation = transform, readOnly = find,
        modifier = Modifier.fillMaxSize().padding(horizontal = 20.dp, vertical = inset)
            .focusRequester(editor).semantics { contentDescription = "Текст документа" },
        cursorBrush = SolidColor(colors.primary),
        textStyle = style, onTextLayout = { layout = it },
        decorator = { inner ->
            Box(Modifier.fillMaxSize()) {
                if (field.text.isEmpty()) Text("Начните писать…", style = style, color = colors.onSurfaceVariant)
                inner()
            }
        },
    )
}

internal data class SearchRequest(val query: String, val start: Int = 0, val forward: Boolean = true) {
    fun findIn(text: String): Int {
        if (query.isEmpty()) return -1
        val found = if (forward) {
            text.indexOf(query, start, ignoreCase = true)
        } else {
            text.lastIndexOf(query, start, ignoreCase = true)
        }
        return when {
            found >= 0 -> found
            forward && start > 0 -> text.indexOf(query, ignoreCase = true)
            !forward && start < text.lastIndex -> text.lastIndexOf(query, ignoreCase = true)
            else -> -1
        }
    }
}

@Composable
private fun FindBar(text: String, modifier: Modifier, close: () -> Unit): TextRange? {
    val focus = remember { FocusRequester() }
    var request by retain { mutableStateOf(SearchRequest("")) }
    val current = request
    val query = current.query
    LaunchedEffect(focus) { focus.requestFocus() }
    val result = if (text.length > 64 * 1024 && query.isNotEmpty()) {
        var found by remember(text, current) { mutableStateOf<Int?>(null) }
        LaunchedEffect(text, current) {
            if (current.start == 0 && current.forward) delay(100)
            found = withContext(Dispatchers.Default) { current.findIn(text) }
        }
        found
    } else {
        remember(text, current) { current.findIn(text) }
    }
    val match = result ?: -1
    Row(
        modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicTextField(
            value = query, onValueChange = { request = SearchRequest(it) }, singleLine = true,
            modifier = Modifier.weight(1f).focusRequester(focus).semantics { contentDescription = "Найти в тексте" },
            cursorBrush = SolidColor(colors.primary),
            textStyle = TextStyle(fontSize = 16.sp, color = colors.onSurface),
        ) { inner ->
            Box {
                if (query.isEmpty()) Text(
                    "Найти в тексте", color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                inner()
            }
        }
        if (query.isNotEmpty() && match < 0) {
            if (result == null) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            else Text("Нет", color = colors.onSurfaceVariant)
        }
        Tool(Glyph.Up, "Предыдущее совпадение", match >= 0) {
            request = SearchRequest(query, match - 1, forward = false)
        }
        Tool(Glyph.Down, "Следующее совпадение", match >= 0) {
            request = SearchRequest(query, match + query.length)
        }
        Tool(Glyph.Close, "Закрыть поиск", action = close)
    }
    return if (match < 0) null else TextRange(match, match + query.length)
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun EditTools(field: TextFieldState, markdown: Boolean, modifier: Modifier = Modifier) {
    fun mark(left: String, right: String = "") {
        val start = field.selection.min
        val end = field.selection.max
        val prefix = if (right.isEmpty() && start > 0 && field.text[start - 1] !in "\r\n") "\n$left" else left
        val phrase = field.text.subSequence(start, end)
        field.edit {
            replace(start, end, prefix + phrase + right)
            selection = TextRange(start + prefix.length, end + prefix.length)
        }
    }
    val history = field.undoState
    Row(modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 6.dp)) {
        Tool(Glyph.Undo, "Отменить правку", history.canUndo, history::undo)
        Tool(Glyph.Redo, "Повторить правку", history.canRedo, history::redo)
        if (markdown) {
            MarkTool("H", "Заголовок") { mark("# ") }
            MarkTool("B", "Жирный") { mark("**", "**") }
            MarkTool("I", "Курсив") { mark("*", "*") }
            Tool(Glyph.Task, "Задача") { mark("- [ ] ") }
            Tool(Glyph.List, "Список") { mark("- ") }
            MarkTool("А", "Маркер") { mark("==", "==") }
            MarkTool("”", "Цитата") { mark("> ") }
            MarkTool("‹›", "Код") { mark("`", "`") }
            MarkTool("↗", "Ссылка") { mark("[", "](https://)") }
        }
    }
}

@Composable
private fun MarkTool(letter: String, label: String, action: () -> Unit) {
    IconButton(onClick = action, modifier = Modifier.semantics { contentDescription = label }) {
        Text(
            letter, color = colors.onSurfaceVariant, fontSize = 18.sp,
            fontWeight = if (letter == "B") FontWeight.Bold else FontWeight.Medium,
            fontStyle = if (letter == "I") FontStyle.Italic else FontStyle.Normal,
        )
    }
}
