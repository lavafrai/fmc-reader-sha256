package ru.lavafrai.reader.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.backhandler.BackHandler
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import ru.lavafrai.reader.Draft
import ru.lavafrai.reader.ReaderController
import ru.lavafrai.reader.ReaderState

private enum class EditorAction { Menu, Format, Save, Copy, Full, Overwrite, Reload }

@OptIn(ExperimentalComposeUiApi::class)
@Suppress("DEPRECATION")
@Composable
internal fun Editor(
    controller: ReaderController,
    state: ReaderState,
    draft: Draft,
    saveFile: ((String, String, () -> Unit) -> Unit)?,
    availableHeight: Dp,
    back: () -> Unit,
    onSession: () -> Unit,
    onExit: (() -> Unit)?,
    stay: () -> Unit,
) {
    // Keep the cursor and undo history across rotation without putting document contents in a Bundle.
    val field = retain { TextFieldState(draft.text, TextRange.Zero) }
    val text = field.text.toString()
    val previewScroll = rememberLazyListState()
    val editorScroll = rememberScrollState()
    var preview by retain { mutableStateOf(draft.original != null || draft.text.isNotEmpty()) }
    var find by retain { mutableStateOf(false) }
    var action by retain { mutableStateOf<EditorAction?>(null) }
    var warned by retain(draft.original?.id) { mutableStateOf(false) }
    var saving by retain { mutableStateOf<Draft?>(null) }
    var saved by remember { mutableStateOf(false) }
    val pendingEdit = text != draft.text
    val dirty = pendingEdit || draft.dirty
    val needsDiscard = pendingEdit || draft.needsDiscard
    val original = draft.original
    val editsIssue = state.documents.firstOrNull(state::isOpen)?.editsIssue
    val needsSave = dirty || original == null
    val full = state.documents.size >= state.capacity && !state.hasPendingUpload
    val busy = state.busy
    val title = draft.title.ifBlank { "Новый документ" }
    val largeText = LocalDensity.current.fontScale > 1.3f
    val short = availableHeight < (if (largeText) 440.dp else 320.dp)
    val singleBar = availableHeight < (if (largeText) 230.dp else 168.dp)

    if (pendingEdit) SideEffect {
        if (controller.state.value.draft === draft) controller.edit(text)
    }
    fun dismiss() {
        action = null
        stay()
    }
    fun export() {
        dismiss()
        val snapshot = field.text.toString()
        saveFile?.invoke(fileName(title, draft.markdown), snapshot, controller.onFileWritten(snapshot))
    }
    fun save(name: String, markdown: Boolean, copy: Boolean) {
        action = null
        saved = false
        saving = draft
        // The name and format of a copy only become active when the watch commits it.
        if (copy) {
            controller.edit(field.text.toString())
        } else {
            controller.edit(field.text.toString(), name, markdown)
        }
        controller.save(name, markdown, copy)
    }
    fun requestSave(copy: Boolean = false) {
        if (state.busy != null) return
        when {
            !state.connected -> {
                dismiss()
                controller.connect()
            }
            full && (copy || original == null || editsIssue != null) -> action = EditorAction.Full
            copy || editsIssue != null -> action = EditorAction.Copy
            original == null -> action = EditorAction.Save
            !warned && (pendingEdit || !draft.formatOnly) -> action = EditorAction.Overwrite
            else -> save(draft.title, draft.markdown, false)
        }
    }
    LaunchedEffect(saving, busy) {
        val submitted = saving
        if (submitted != null && busy == null && controller.state.value.busy == null) {
            saving = null
            saved = !dirty && state.error == null && original != null && original !== submitted.original
            // Typing during the transfer leaves a new draft even if the submitted version arrived.
            if (saved) onExit?.invoke() else stay()
        }
    }
    LaunchedEffect(onExit) {
        if (onExit != null && !needsDiscard && saving == null && busy == null) onExit()
    }
    BackHandler(enabled = find && busy == null) { find = false }

    Column(
        Modifier.fillMaxSize().background(colors.surface).onPreviewKeyEvent {
            if (it.type == KeyEventType.KeyDown && (it.isCtrlPressed || it.isMetaPressed)) {
                when (it.key) {
                    Key.S -> {
                        if (!state.connected && saveFile != null) export() else if (needsSave) requestSave()
                        true
                    }
                    Key.F -> { preview = false; find = true; true }
                    else -> false
                }
            } else false
        },
    ) {
        // Landscape keyboards can leave just 100 dp. Always reserve room for the text itself.
        val showTransfer = busy != null && state.connected
        val replaceHeader = singleBar && find || short && showTransfer
        if (!replaceHeader) {
            val barLimit = if (availableHeight < 100.dp) 40.dp else Dp.Infinity
            BoxWithConstraints(Modifier.fillMaxWidth().heightIn(max = barLimit)) {
                val compact = short || largeText || maxWidth < 390.dp
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = if (short) 0.dp else 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Tool(Glyph.Back, if (find) "Закрыть поиск" else "Закрыть документ", enabled = busy == null) {
                        if (find) find = false else back()
                    }
                    if (singleBar && !preview) {
                        EditTools(field, draft.markdown, Modifier.weight(1f))
                    } else {
                        val details = when {
                            short -> null
                            editsIssue != null -> editsIssue.label
                            state.stale -> "На часах другая версия"
                            needsDiscard -> "Есть изменения"
                            draft.exported -> "Файл сохранён"
                            saved -> "Сохранено на часах"
                            original == null -> "Не на часах"
                            else -> "${format(draft.markdown)} · ${sizeLabel(original.size)}"
                        }
                        EditorTitle(title, details)
                    }
                    if (state.connected && needsSave && busy == null) {
                        val saveLabel = if (editsIssue == null) "Сохранить" else "Сохранить копию"
                        Button(
                            onClick = { requestSave() },
                            modifier = Modifier.heightIn(min = 48.dp)
                                .semantics { contentDescription = "$saveLabel на часах" },
                            colors = ButtonDefaults.buttonColors(colors.primaryContainer, colors.onPrimaryContainer),
                            contentPadding = PaddingValues(horizontal = 12.dp),
                        ) {
                            if (compact) Symbol(Glyph.Save) else Text(saveLabel)
                        }
                    }
                    if (short) {
                        Tool(if (preview) Glyph.Edit else Glyph.Eye, if (preview) "Редактор" else "Просмотр") {
                            preview = !preview
                            find = false
                        }
                    }
                    Tool(Glyph.Search, "Поиск в тексте") {
                        preview = false
                        find = !find
                    }
                    Tool(Glyph.More, "Меню документа") { action = EditorAction.Menu }
                }
            }
        }
        if (!short) {
            Row(Modifier.fillMaxWidth()) {
                ModeTab("Просмотр", Glyph.Eye, preview) { preview = true; find = false }
                ModeTab("Редактор", Glyph.Edit, !preview) { preview = false; find = false }
            }
            HorizontalDivider()
        }
        if (showTransfer) {
            TransferBanner(busy, state.progress, state.canCancel, controller::cancel)
        } else if (!short && !state.connected && busy == null) {
            ConnectBanner(controller::connect)
        }
        if (preview) {
            Preview(text, draft.markdown, previewScroll) { offset, checked ->
                field.edit { replace(offset, offset + 1, if (checked) "x" else " ") }
                field.text.toString()
            }
        } else {
            SourceEditor(field, draft.markdown, editorScroll, find, short, singleBar) { find = false }
        }
    }

    when (action) {
        EditorAction.Menu -> ReaderDialog(title, ::dismiss) {
            val size = remember(text) {
                sizeLabel(if (!dirty && original != null) original.size else text.encodeToByteArray().size)
            }
            Text("${format(draft.markdown)} · $size", color = colors.onSurfaceVariant)
            Column {
                HorizontalDivider()
                ActionRow("Формат", Glyph.Format) { action = EditorAction.Format }
                if (saveFile != null) ActionRow(
                    if (dirty) "Экспортировать черновик" else "Сохранить в файл", Glyph.Download, action = ::export,
                )
                if (state.connected && busy == null) {
                    if (editsIssue != null) Text(editsIssue.guidance)
                    else if (state.stale && state.documents.any(state::isOpen)) ActionRow("Открыть с часов", Glyph.Redo) {
                        if (dirty) action = EditorAction.Reload
                        else {
                            dismiss()
                            controller.reloadDraft()
                        }
                    }
                    if (original != null) ActionRow("Сохранить копию", Glyph.Copy) { requestSave(true) }
                    ActionRow("Подключение", Glyph.Bluetooth) { dismiss(); onSession() }
                } else if (busy == null) {
                    ActionRow("Подключить часы", Glyph.Bluetooth) { dismiss(); controller.connect() }
                }
            }
        }
        EditorAction.Format -> ReaderDialog("Формат документа", ::dismiss) {
            var md by remember { mutableStateOf(draft.markdown) }
            FormatPicker(md) { md = it }
            Confirm("Применить", ::dismiss, enabled = md != draft.markdown) {
                controller.edit(field.text.toString(), markdown = md)
                dismiss()
            }
        }
        EditorAction.Save, EditorAction.Copy -> {
            val copy = action == EditorAction.Copy
            val suggested = draft.title.ifBlank {
                text.take(55).trimEnd { it.isHighSurrogate() }.lineSequence().first().trimStart('#', ' ')
                    .filterNot { it.isISOControl() }.ifBlank { "Новый документ" }
            }
            NameDialog(
                "Сохранить на часах", if (copy) "$suggested · копия" else suggested,
                ::dismiss, draft.markdown, state.documents.map { it.title },
            ) { name, markdown -> save(name, markdown, copy) }
        }
        EditorAction.Full -> FullLibrary(::dismiss)
        EditorAction.Reload -> ReaderDialog("Открыть с часов?", ::dismiss) {
            Text("Версия с часов заменит текущий черновик. Несохранённые изменения пропадут.")
            Confirm("Открыть с часов", ::dismiss, destructive = true) {
                dismiss()
                controller.reloadDraft()
            }
        }
        EditorAction.Overwrite -> ReaderDialog("Сохранить на часах?", ::dismiss) {
            Text("Если текст рядом с закладкой изменился, часы могут потерять её или место чтения.")
            if (!full) ActionRow("Создать копию", Glyph.Copy) { requestSave(true) }
            Confirm("Сохранить", ::dismiss) {
                warned = true
                save(draft.title, draft.markdown, false)
            }
        }
        null -> if (onExit != null && needsDiscard && saving == null && busy == null && state.error == null) {
            ReaderDialog("Сохранить изменения?", stay) {
                Text("При выходе без сохранения вы потеряете правки.")
                Column {
                    Button(onClick = { requestSave() }, modifier = Modifier.fillMaxWidth()) {
                        Text(if (state.connected) "Сохранить" else "Подключить часы")
                    }
                    if (saveFile != null) TextButton(onClick = ::export, modifier = Modifier.fillMaxWidth()) {
                        Text("Экспортировать черновик")
                    }
                    TextButton(onClick = onExit, modifier = Modifier.fillMaxWidth()) {
                        Text("Не сохранять", color = colors.error)
                    }
                    TextButton(onClick = stay, modifier = Modifier.fillMaxWidth()) {
                        Text("Продолжить редактирование")
                    }
                }
            }
        }
    }
}

@Composable
private fun ConnectBanner(connect: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(colors.tertiaryContainer).padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Часы не подключены", Modifier.weight(1f), fontSize = 13.sp, lineHeight = 17.sp)
        TextButton(onClick = connect) { Text("Подключить") }
    }
}

@Composable
private fun TransferBanner(label: String, progress: Int?, cancellable: Boolean, cancel: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(colors.tertiaryContainer).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
            Text(label, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            TransferProgress(progress)
        }
        if (cancellable) TextButton(onClick = cancel) { Text("Отмена") }
    }
}

@Composable
private fun RowScope.EditorTitle(title: String, details: String?) {
    Column(Modifier.weight(1f).padding(horizontal = 4.dp)) {
        Text(
            title, maxLines = 1, overflow = TextOverflow.Ellipsis, lineHeight = 22.sp,
            fontSize = 17.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-.2).sp,
        )
        if (details != null) Text(
            details, maxLines = 1, overflow = TextOverflow.Ellipsis, lineHeight = 17.sp,
            fontSize = 12.sp, color = colors.onSurfaceVariant,
        )
    }
}

@Composable
private fun RowScope.ModeTab(title: String, icon: Glyph, current: Boolean, change: () -> Unit) {
    val tint = if (current) colors.primary else colors.onSurfaceVariant
    Box(
        Modifier.weight(1f).heightIn(min = 48.dp).selectable(current, role = Role.Tab, onClick = change),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            Modifier.padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (LocalDensity.current.fontScale <= 1.3f) Symbol(icon, 19.dp, tint)
            Text(
                title, color = tint, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                fontWeight = if (current) FontWeight.SemiBold else FontWeight.Medium,
            )
        }
        if (current) Box(Modifier.align(Alignment.BottomCenter).fillMaxWidth(.6f).height(3.dp).background(tint))
    }
}
