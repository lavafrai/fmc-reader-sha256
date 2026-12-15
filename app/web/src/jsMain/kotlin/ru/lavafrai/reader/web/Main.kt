package ru.lavafrai.reader.web

import kotlinx.coroutines.*
import ru.lavafrai.reader.*
import ru.lavafrai.reader.protocol.UploadJournal
import kotlin.js.Promise

// Only an unfinished write survives closing the tab. Session IDs are handed off
// on pagehide, so a new tab cannot terminate a live session in another tab.
private class BrowserRecovery : Recovery {
    private var current: Pair<String, Int>? = null
    private val unsaved = mutableSetOf<String>()

    override fun journal(deviceId: String, previous: UploadJournal?): UploadJournal {
        // A readable store can be full. Keep the live receipt until a write succeeds.
        if (previous != null && deviceId in unsaved) return previous
        val key = "reader.upload.$deviceId"
        var saved = runCatching { browser.localStorage.getItem(key) as String? }.getOrElse {
            if (previous != null) return previous
            null
        }
        return UploadJournal(saved) { value ->
            runCatching {
                val storage = browser.localStorage
                // An older tab must not erase a newer transaction from another tab.
                if (storage.getItem(key) == saved) {
                    if (value == null) storage.removeItem(key) else storage.setItem(key, value)
                    saved = value
                    unsaved.remove(deviceId)
                }
            }.onFailure { unsaved.add(deviceId) }
        }
    }

    override fun previousSession(deviceId: String): Int? {
        val key = "reader.closed.$deviceId"
        return runCatching {
            val saved = browser.sessionStorage.getItem(key) as String?
            saved?.toIntOrNull()?.takeIf { it > 0 }
        }.getOrNull()
    }

    override fun rememberSession(deviceId: String, sessionId: Int) {
        runCatching { browser.sessionStorage.removeItem("reader.closed.$deviceId") }
        current = deviceId to sessionId
    }

    fun leave() {
        val (device, session) = current ?: return
        runCatching { browser.sessionStorage.setItem("reader.closed.$device", session.toString()) }
    }
}

private fun ReaderState.view(): dynamic {
    val result = js("({})")
    result.device = device
    result.deviceId = deviceId
    result.code = code
    result.error = error
    result.conflict = conflict
    result.canDiscardUpload = canDiscardUpload
    result.hasPendingUpload = hasPendingUpload
    result.busy = busy
    result.busyHint = busyHint
    result.saving = saving
    result.progress = progress
    result.canCancel = canCancel
    result.capacity = capacity
    result.documents = documents.map {
        val doc = js("({})")
        doc.id = it.id
        doc.titleHash = it.titleHash.toHexString()
        doc.title = it.title
        doc.markdown = it.markdown
        doc.size = it.size
        doc.available = it.editsAvailable
        doc.issue = it.editsIssue?.label
        doc.guidance = it.editsIssue?.guidance
        doc
    }.toTypedArray()
    result.draft = draft?.let {
        val editor = js("({})")
        editor.id = it.original?.id
        editor.key = draftKey
        editor.stale = stale
        val current = documents.firstOrNull(::isOpen)
        editor.issue = current?.editsIssue?.label
        editor.canReload = editor.stale == true && current?.editsAvailable == true
        editor.formatOnly = it.formatOnly
        editor.title = it.title
        editor.text = it.text
        editor.markdown = it.markdown
        editor.dirty = it.dirty
        editor.needsDiscard = it.needsDiscard
        editor
    }
    return result
}

private fun ReaderController.actions(picker: DevicePicker): dynamic {
    fun document(id: Int) = state.value.documents.first { it.id == id }
    val api = js("({})")
    api.openReaderHint = OPEN_READER_HINT
    api.connect = { picker.request(this) }
    api.disconnect = { disconnect() }
    api.refresh = { refresh() }
    api.reloadDraft = { reloadDraft() }
    api.discardUpload = { discardUpload() }
    api.cancel = { cancel() }
    api.clearError = { clearError() }
    api.create = { newDraft() }
    api.importFile = { name: String, file: dynamic ->
        importFile {
            val buffer = try {
                file.arrayBuffer().unsafeCast<Promise<dynamic>>().await()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Throwable) {
                error("Не удалось прочитать файл. Проверьте доступ и повторите попытку.")
            }
            name to js("new Int8Array(buffer)").unsafeCast<ByteArray>()
        }
    }
    api.limit = ReaderController.MAX_FILE_BYTES
    api.open = { id: Int -> open(document(id)) }
    api.rename = { id: Int, name: String -> rename(document(id), name) }
    api.delete = { id: Int -> delete(document(id)) }
    api.format = { id: Int, md: Boolean -> setFormat(document(id), md) }
    api.download = { id: Int, callback: (String) -> Unit -> export(document(id), callback) }
    api.downloadBase = { id: Int, callback: (String) -> Unit -> exportBase(document(id), callback) }
    api.edit = { text: String, name: String, md: Boolean -> edit(text, name, md) }
    api.dismiss = { closeDraft() }
    api.save = { name: String, md: Boolean, copy: Boolean -> save(name, md, copy) }
    return api
}

fun main() {
    val scope = MainScope()
    val ui = browser.ReaderUi
    scope.launch {
        val codec = try {
            WasmCodec.load()
        } catch (_: Throwable) {
            ui.failed()
            return@launch
        }
        val picker = DevicePicker()
        val recovery = BrowserRecovery()
        val controller = ReaderController(scope, codec, recovery, picker::open)
        ui.start(controller.actions(picker))
        browser.document.addEventListener("visibilitychange", { _: dynamic ->
            controller.setForeground(browser.document.hidden == false)
        })
        browser.addEventListener("pagehide", { event: dynamic ->
            if (event.persisted != true) {
                recovery.leave()
                controller.dispose()
                scope.cancel()
            }
        })
        controller.state.collect { ui.render(it.view()) }
    }
}
