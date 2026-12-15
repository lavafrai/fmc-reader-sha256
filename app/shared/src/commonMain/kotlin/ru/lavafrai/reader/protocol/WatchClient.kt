package ru.lavafrai.reader.protocol

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import ru.lavafrai.reader.*

private const val META_SIZE = 110
private const val TITLE_MAX = 1024
internal const val BLOCK_MAX = 64 * 1024

internal fun Document.snapshot(): ByteArray {
    editsIssue?.let { error(it.guidance) }
    return id.le() + hash + (overlayHash != null).flag() + (overlayHash ?: ByteArray(32))
}

internal fun Document.matches(other: Document): Boolean =
    id == other.id && title == other.title && titleHash.contentEquals(other.titleHash) &&
        markdown == other.markdown && size == other.size && hash.contentEquals(other.hash) &&
        editsIssue == other.editsIssue && overlayHash.contentEquals(other.overlayHash)

internal fun String.titleBytes(): ByteArray {
    val bytes = encodeToByteArray(throwOnInvalidSequence = true)
    require(isNotBlank() && bytes.size <= TITLE_MAX && none { it.isISOControl() }) {
        "Введите название до 1024 байт UTF-8 без управляющих символов."
    }
    return bytes
}

internal fun transferPercent(done: Int, total: Int): Int = (98L * done / total.coerceAtLeast(1)).toInt()

/** Serialize complete operations, so that a keepalive cannot split an upload. */
class WatchClient(
    packets: ReaderPackets,
    internal val codec: Codec,
    sessionId: Int,
    internal val transfers: UploadJournal = UploadJournal(),
) : LibrarySession {
    private val lock = Mutex()
    internal val wire = Wire(packets, sessionId)

    override val hasPendingUpload: Boolean get() = transfers.pending != null

    override suspend fun verifyUpload(draft: Draft): Document? = lock.withLock { verifyCommit(draft) }

    override suspend fun discardUpload(phase: WritePhaseListener) = lock.withLock {
        val tx = transfers.pending ?: return@withLock
        // Deleting another document may have left pages to reclaim. The watch
        // cannot reclaim them in the background while this session is active.
        cleanup(phase)
        abort(tx, phase)
    }

    suspend fun closePrevious(previousSession: Int) = lock.withLock { wire.closePrevious(previousSession) }

    override suspend fun open(onCode: (String) -> Unit) = lock.withLock { wire.open(onCode) }

    override suspend fun close() = lock.withLock { wire.close() }

    override suspend fun ping() = lock.withLock {
        info()
        Unit
    }

    private suspend fun info(): Pair<Int, Int> {
        val data = wire.call(Op.INFO)
        validate(data.size == 20 && data.word(0) in 0..data.word(4) && data.word(4) in 1..16)
        validate(data.word(8) == TITLE_MAX && data.word(12) == BLOCK_MAX && data.word(16) == BATCH)
        return data.word(0) to data.word(4)
    }

    override suspend fun list(): Catalog = lock.withLock {
        val (count, capacity) = info()
        val documents = List(count) { index -> metadata(wire.call(Op.LIST, index.le())) }
        validate(documents.distinctBy { it.id }.size == count)
        Catalog(documents, capacity)
    }

    internal fun digest(bytes: ByteArray) = codec.invoke(1, bytes).also { check(it.size == 32) }

    // Only LIST and META include the actual title. COMMIT and RENAME return its digest.
    internal fun metadata(data: ByteArray, expectedTitle: String? = null): Document {
        validate(data.size in META_SIZE..META_SIZE + TITLE_MAX)
        val state = data.byte(36)
        val size = data.word(69)
        val blocks = data.word(73)
        validate(data.word(0) != 0 && state <= 3 && data.byte(77) <= 1)
        validate(blocks in 0..size && (blocks == 0) == (size == 0) && blocks.toLong() * BLOCK_MAX >= size)
        val title = if (expectedTitle == null) {
            data.copyOfRange(META_SIZE, data.size).utf8()
        } else {
            validate(data.size == META_SIZE)
            expectedTitle
        }
        val titleHash = data.copyOfRange(78, META_SIZE)
        if (title.isNotEmpty()) validate(digest(title.encodeToByteArray()).contentEquals(titleHash))
        return Document(
            id = data.word(0),
            title = title,
            size = size,
            markdown = data.byte(77) == 1,
            hash = data.copyOfRange(4, 36),
            overlayHash = if (state == 1) data.copyOfRange(37, 69) else null,
            titleHash = titleHash,
            editsIssue = when (state) {
                2 -> EditsIssue.DAMAGED
                3 -> EditsIssue.UNAVAILABLE
                else -> null
            },
        )
    }

    internal suspend fun checkCurrent(expected: Document) {
        val current = metadata(wire.call(Op.META, expected.id.le()))
        if (!expected.matches(current)) throw Conflict("На часах другая версия документа.", current)
    }

    override suspend fun read(document: Document, progress: (Int) -> Unit): String =
        download(document, document.snapshot(), progress)

    // Export only. Reading the base cannot authorize an edit or create a writable draft.
    override suspend fun readBase(document: Document, progress: (Int) -> Unit): String =
        download(document, null, progress)

    private suspend fun download(
        document: Document,
        snapshot: ByteArray?,
        progress: (Int) -> Unit,
    ): String = lock.withLock {
        progress(0)
        require(document.size in 0..ReaderController.MAX_FILE_BYTES) { "Документ больше 16 МиБ." }
        checkCurrent(document)
        val edits = if (snapshot == null) null else document.overlayHash?.let { hash ->
            val bytes = wire.call(Op.READ_OVERLAY, snapshot)
            validate(bytes.isNotEmpty() && bytes.size % 5 == 0 && hash.contentEquals(digest(bytes)))
            bytes
        }
        val base = ByteArray(document.size)
        val key = document.id.le() + document.hash
        var position = 0
        while (position < base.size) {
            val size = minOf(BATCH, base.size - position)
            val bytes = wire.call(Op.READ, key + position.le() + size.le())
            validate(bytes.size == size)
            bytes.copyInto(base, position)
            position += size
            progress(transferPercent(position, base.size))
        }
        progress(99)
        val text = withContext(Dispatchers.Default) {
            validate(document.hash.contentEquals(digest(base)))
            val effective = if (edits == null) base else codec.invoke(5, base.size.le() + base + edits)
            validate(effective.size == base.size)
            effective.utf8()
        }
        checkCurrent(document)
        if (edits != null && snapshot != null) transfers.readOverlays[document.id] = snapshot
        progress(100)
        text
    }

    override suspend fun save(
        original: Document?,
        title: String,
        markdown: Boolean,
        text: String,
        phase: WritePhaseListener,
        progress: (Int) -> Unit,
    ): Document = lock.withLock { upload(original, title, markdown, text, phase, progress) }

    override suspend fun rename(document: Document, title: String, phase: WritePhaseListener) = lock.withLock {
        val name = title.titleBytes()
        checkPendingEdit(document.id)
        checkCurrent(document)
        cleanup(phase)
        phase(WritePhase.COMMIT)
        val reply = wire.call(Op.RENAME, document.id.le() + document.titleHash + name)
        val expected = document.copy(title = title, titleHash = digest(name))
        validate(expected.matches(metadata(reply, title)))
        expected
    }

    override suspend fun changeFormat(document: Document, markdown: Boolean, phase: WritePhaseListener) = lock.withLock {
        checkPendingEdit(document.id)
        checkCurrent(document)
        val data = document.id.le() + document.markdown.flag() + markdown.flag()
        phase(WritePhase.COMMIT)
        validate(wire.call(Op.SET_FORMAT, data).isEmpty())
        document.copy(markdown = markdown)
    }

    override suspend fun delete(document: Document, phase: WritePhaseListener) = lock.withLock {
        val data = document.snapshot() + document.markdown.flag() + document.titleHash
        checkPendingEdit(document.id)
        checkCurrent(document)
        cleanup(phase)
        phase(WritePhase.COMMIT)
        validate(wire.call(Op.DELETE, data).isEmpty())
        transfers.readOverlays.remove(document.id)
        Unit
    }

    internal suspend fun cleanup(phase: WritePhaseListener) {
        phase(WritePhase.CLEANUP)
        while (true) {
            val result = wire.call(Op.GC)
            validate(result.size == 4 && result.word(0) in 0..1)
            if (result.word(0) == 1) return
        }
    }
}
