package ru.lavafrai.reader

import ru.lavafrai.reader.protocol.matches

data class Draft(
    val original: Document?,
    val title: String,
    val text: String,
    val markdown: Boolean,
    internal val baseline: String = "",
    internal val deviceId: String? = null,
    internal val file: FileSnapshot? = null,
) {
    // The local file and the watch are independent destinations.
    val dirty: Boolean
        get() = if (original == null) {
            file != null || text.isNotEmpty() || title.isNotEmpty()
        } else {
            text != baseline || markdown != original.markdown
        }

    val formatOnly: Boolean get() = original != null && markdown != original.markdown && text == baseline
    val needsDiscard: Boolean get() = dirty && file?.matches(this) != true
    val exported: Boolean get() = file?.exported == true && file.matches(this)
}

class FileSnapshot internal constructor(
    private val title: String,
    private val text: String,
    private val markdown: Boolean,
    internal val exported: Boolean,
) {
    internal fun matches(draft: Draft): Boolean =
        title == draft.title && markdown == draft.markdown && text == draft.text
}

const val OPEN_READER_HINT = "Откройте приложение Reader на часах и оставьте библиотеку на экране."

data class ReaderState(
    val device: String? = null,
    val deviceId: String? = null,
    val code: String? = null,
    val busy: String? = null,
    val busyHint: String? = null,
    val saving: Boolean = false,
    val canCancel: Boolean = false,
    val progress: Int? = null,
    val error: String? = null,
    val conflict: Boolean = false,
    val canDiscardUpload: Boolean = false,
    val hasPendingUpload: Boolean = false,
    val documents: List<Document> = emptyList(),
    val capacity: Int = 0,
    val draft: Draft? = null,
    val draftKey: Int = 0,
) {
    val stale: Boolean
        get() {
            val saved = draft?.original ?: return false
            return connected && (deviceId != draft.deviceId ||
                documents.none { it.id == saved.id && saved.matches(it) })
        }
    val connected: Boolean get() = device != null
    fun isOpen(document: Document): Boolean =
        deviceId != null && draft?.deviceId == deviceId && draft.original?.id == document.id
}
