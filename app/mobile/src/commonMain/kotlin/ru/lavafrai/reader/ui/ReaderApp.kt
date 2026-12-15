package ru.lavafrai.reader.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.backhandler.BackHandler
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import ru.lavafrai.reader.OPEN_READER_HINT
import ru.lavafrai.reader.ReaderController
import ru.lavafrai.reader.ReaderState

@OptIn(ExperimentalComposeUiApi::class)
@Suppress("DEPRECATION")
@Composable
fun ReaderApp(
    controller: ReaderController,
    openFile: (() -> Unit)? = null,
    saveFile: ((name: String, text: String, onWritten: () -> Unit) -> Unit)? = null,
) {
    val state by controller.state.collectAsState()
    val list = rememberLazyListState()
    var query by retain { mutableStateOf("") }
    var session by remember { mutableStateOf(false) }
    var next by remember(state.draftKey) { mutableStateOf<(() -> Unit)?>(null) }

    fun navigate(action: () -> Unit) {
        if (state.busy != null) return
        if (state.draft == null) action() else next = {
            next = null
            controller.closeDraft()
            action()
        }
    }

    LaunchedEffect(state.connected) {
        if (!state.connected) {
            session = false
            query = ""
        }
    }
    BackHandler(enabled = state.draft != null || state.connected || state.busy != null) {
        when {
            state.busy != null -> if (state.canCancel) controller.cancel()
            state.draft != null -> navigate {}
            query.isNotEmpty() -> query = ""
            state.connected -> session = true
        }
    }

    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) Night else Day) {
        Surface(Modifier.fillMaxSize(), color = colors.surfaceContainerLow, contentColor = colors.onSurface) {
            BoxWithConstraints(Modifier.safeDrawingPadding().imePadding()) {
                val split = state.connected && maxWidth >= 820.dp
                val pictureWidth = minOf(320.dp, maxWidth * .74f)
                val draft = state.draft
                val availableHeight = maxHeight
                Row(Modifier.fillMaxSize()) {
                    if (state.connected && (split || draft == null)) {
                        Library(
                            controller, state, list, query, { query = it },
                            openFile, saveFile, ::navigate, { session = true },
                            if (split) Modifier.width(370.dp) else Modifier.fillMaxWidth(),
                        )
                    }
                    if (draft != null) {
                        key(state.draftKey) {
                            Editor(
                                controller, state, draft, saveFile, availableHeight,
                                back = { navigate {} },
                                onSession = { session = true },
                                onExit = next,
                                stay = { next = null },
                            )
                        }
                    } else if (!state.connected) {
                        Welcome(controller, openFile, pictureWidth)
                    } else if (split) {
                        Column(
                            Modifier.fillMaxSize().background(colors.surface),
                            verticalArrangement = Arrangement.Center,
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            ReaderWatch(Modifier.width(220.dp))
                            Text("Выберите документ", fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            }
        }

        val error = state.error
        when {
            error != null && state.canDiscardUpload -> ReaderDialog("Передача не завершена", controller::clearError) {
                Text(error)
                Text("После отмены можно будет снова нажать «Сохранить».")
                Confirm(
                    "Отменить прежнюю передачу", controller::clearError,
                    destructive = true, dismissLabel = if (state.draft == null) "Назад" else "К черновику",
                ) { controller.discardUpload() }
            }
            error != null -> ReaderDialog(
                if (state.conflict) "На часах другая версия" else "Не удалось выполнить действие",
                controller::clearError,
            ) {
                Text(error)
                if (state.conflict && state.draft != null) {
                    Text("Черновик открыт. В меню документа можно сохранить копию.", color = colors.onSurfaceVariant)
                }
                Button(onClick = controller::clearError, modifier = Modifier.align(Alignment.End)) {
                    Text(if (state.draft == null) "Понятно" else "К черновику")
                }
            }
            state.code != null || state.busy != null && (!state.connected || state.draft == null) ->
                TransferDialog(state, controller::cancel)
            session && state.connected -> ReaderDialog("Подключение", { session = false }) {
                WatchCard(state.device.orEmpty())
                Text("Завершите сеанс, чтобы читать на часах. Открытый черновик останется в редакторе.")
                Column {
                    ActionRow("Обновить библиотеку", Glyph.Redo) {
                        session = false
                        controller.refresh()
                    }
                    ActionRow("Завершить сеанс", Glyph.Bluetooth) {
                        session = false
                        controller.disconnect()
                    }
                }
            }
        }
    }
}

@Composable
private fun Welcome(controller: ReaderController, openFile: (() -> Unit)?, pictureWidth: Dp) {
    var help by remember { mutableStateOf(false) }
    val largeText = LocalDensity.current.fontScale > 1.3f
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(vertical = if (largeText) 16.dp else 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center,
    ) {
        ReaderWatch(Modifier.width(if (largeText) minOf(160.dp, pictureWidth) else pictureWidth))
        Spacer(Modifier.height(24.dp))
        Text(
            "Документы на часах", Modifier.padding(horizontal = 16.dp), textAlign = TextAlign.Center,
            fontWeight = FontWeight.SemiBold, letterSpacing = (-1).sp,
            fontSize = if (largeText) 24.sp else 32.sp, lineHeight = if (largeText) 28.sp else 36.sp,
        )
        Spacer(Modifier.height(13.dp))
        Text(
            OPEN_READER_HINT,
            Modifier.widthIn(max = 370.dp).padding(horizontal = 22.dp),
            color = colors.onSurfaceVariant, textAlign = TextAlign.Center, fontSize = 16.sp, lineHeight = 24.sp,
        )
        Spacer(Modifier.height(25.dp))
        MainAction("Подключить", Glyph.Bluetooth) { controller.connect() }
        TextButton(onClick = { help = true }) { Text("Инструкция", fontSize = 15.sp) }
        Spacer(Modifier.height(10.dp))
        FlowRow(horizontalArrangement = Arrangement.Center) {
            TextButton(onClick = { controller.newDraft() }) {
                Symbol(Glyph.Plus, 20.dp, colors.onSurfaceVariant)
                Spacer(Modifier.width(8.dp))
                Text("Создать", fontSize = 15.sp, color = colors.onSurfaceVariant)
            }
            if (openFile != null) TextButton(onClick = openFile) {
                Symbol(Glyph.Upload, 20.dp, colors.onSurfaceVariant)
                Spacer(Modifier.width(8.dp))
                Text("Открыть файл", fontSize = 15.sp, color = colors.onSurfaceVariant)
            }
        }
    }
    if (help) ReaderDialog("Как подключиться", { help = false }) {
        listOf(
            "Включите Bluetooth и откройте на часах библиотеку Reader.",
            "Разрешите Reader доступ к Bluetooth на телефоне. Выберите часы, если их несколько.",
            "Сверьте шесть цифр на обоих экранах и коснитесь «Разрешить» на часах.",
        ).forEachIndexed { index, step ->
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Box(Modifier.size(32.dp).background(colors.tertiaryContainer, CircleShape), Alignment.Center) {
                    Text((index + 1).toString(), color = colors.primary, fontWeight = FontWeight.Bold)
                }
                Text(step)
            }
        }
        Button(onClick = { help = false }, modifier = Modifier.align(Alignment.End)) { Text("Понятно") }
    }
}

@Composable
private fun TransferDialog(state: ReaderState, cancel: () -> Unit) {
    val code = state.code
    ReaderDialog(
        if (code != null) "Сверьте код на часах" else state.busy.orEmpty(),
        { if (state.canCancel) cancel() },
    ) {
        if (code != null) {
            Text(
                code.chunked(3).joinToString(" "),
                Modifier.align(Alignment.CenterHorizontally).semantics { liveRegion = LiveRegionMode.Polite },
                fontWeight = FontWeight.Bold, fontSize = 36.sp, lineHeight = 42.sp, letterSpacing = 3.sp,
            )
        }
        state.busyHint?.let { Text(it) }
        TransferProgress(state.progress)
        if (state.canCancel) TextButton(onClick = cancel, modifier = Modifier.align(Alignment.End)) {
            Text("Отмена")
        }
    }
}

@Composable
internal fun TransferProgress(percent: Int?) {
    if (percent == null) {
        LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
    } else {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            LinearProgressIndicator(progress = { percent / 100f }, modifier = Modifier.weight(1f))
            Text("$percent %", fontSize = 14.sp)
        }
    }
}
