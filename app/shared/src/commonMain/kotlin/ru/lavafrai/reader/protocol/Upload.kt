package ru.lavafrai.reader.protocol

import kotlinx.coroutines.*
import ru.lavafrai.reader.Codec
import ru.lavafrai.reader.Conflict
import ru.lavafrai.reader.Document
import ru.lavafrai.reader.Draft
import ru.lavafrai.reader.LinkLost
import ru.lavafrai.reader.ReaderController
import ru.lavafrai.reader.WritePhase
import ru.lavafrai.reader.WritePhaseListener
import kotlin.random.Random

private const val RECORD = 36
private const val HISTORY = 16 * 1024
private const val UNKNOWN = 0
private const val STAGED = 1
private const val COMMITTED = 2
private const val CONFLICT = 3

class PendingUpload(
    message: String = "Повторите сохранение с тем же названием, форматом и текстом или отмените передачу.",
) : IllegalStateException(message)

/** Per-watch recovery record. Document text, names and read permissions stay in memory. */
class UploadJournal(initial: String? = null, private val persist: (String?) -> Unit = {}) {
    internal val readOverlays = mutableMapOf<Int, ByteArray>()
    internal var pending: Pending? = Pending.restore(initial)
        set(value) {
            persist(value?.encode())
            field = value
        }
}

internal class Pending(
    val fingerprint: ByteArray,
    val tx: ByteArray = Random.nextBytes(8).also { if (it.all { byte -> byte == 0.toByte() }) it[0] = 1 },
    var assigned: Int = 0,
) {
    var committing = assigned != 0

    // Nonzero ID means COMMIT may already have published this document.
    fun encode(): String = (tx + fingerprint + (if (committing) assigned else 0).le()).toHexString()

    companion object {
        fun restore(value: String?): Pending? {
            // Hex-encoded 8-byte ID, 32-byte request fingerprint and 4-byte assigned ID.
            if (value == null || value.length != 88) return null
            val bytes = runCatching { value.hexToByteArray() }.getOrNull() ?: return null
            val tx = bytes.copyOfRange(0, 8)
            if (tx.all { it == 0.toByte() }) return null
            return Pending(bytes.copyOfRange(8, 40), tx, bytes.word(40))
        }
    }
}

private suspend fun Wire.status(tx: Pending): Int {
    val data = call(Op.TX_STATUS, tx.tx)
    validate(data.size == 8)
    val state = data.word(0)
    val id = data.word(4)
    validate(state in UNKNOWN..CONFLICT && (state == UNKNOWN || state == CONFLICT) == (id == 0))
    if (id != 0) {
        validate(tx.assigned == 0 || tx.assigned == id)
        tx.assigned = id
    }
    return state
}

private fun checkResumable(state: Int) {
    if (state == CONFLICT) {
        throw PendingUpload("Документ изменился на часах. Отмените передачу и откройте актуальную версию.")
    }
}

internal suspend fun WatchClient.checkPendingEdit(id: Int) {
    val tx = transfers.pending ?: return
    val state = wire.status(tx)
    checkResumable(state)
    if (state == STAGED && tx.assigned == id) throw PendingUpload()
}

internal suspend fun WatchClient.abort(tx: Pending, phase: WritePhaseListener = {}) {
    // v4 ABORT carries no ID. Check ownership under the same exclusive session
    // and client mutex. CONFLICT also proves ownership, but disallows resume.
    withTimeoutOrNull(2_000L) {
        val state = wire.status(tx)
        if (state == STAGED || state == CONFLICT) {
            phase(WritePhase.COMMIT)
            validate(wire.call(Op.ABORT).isEmpty())
        }
        transfers.pending = null
    } ?: throw LinkLost("Не удалось подтвердить отмену записи. Подключитесь снова и проверьте результат.")
}

// Fingerprint the entire write precondition as well as the desired result.
private fun Document.request(original: Document?, name: ByteArray): ByteArray {
    val snapshot = original?.snapshot() ?: ByteArray(69)
    val policy: Byte = if (original?.overlayHash != null) 2 else 0
    val flags = byteArrayOf(policy, if (markdown) 2 else 1, (original?.markdown == true).flag())
    return snapshot + size.le() + hash + flags + name
}

/** Recovery is read-only. In particular a lost copy must never rebind its original. */
internal suspend fun WatchClient.verifyCommit(draft: Draft): Document? {
    val tx = transfers.pending?.takeIf { it.committing } ?: return null
    val original = draft.original
    if (original != null && (original.id != tx.assigned || !original.editsAvailable)) return null
    val state = wire.status(tx)
    if (state != COMMITTED && state != UNKNOWN) return null
    val saved = try {
        metadata(wire.call(Op.META, tx.assigned.le()))
    } catch (_: Conflict) {
        return null // The document may have been deleted after a successful commit.
    }
    validate(saved.id == tx.assigned)
    if (!saved.editsAvailable || saved.overlayHash != null ||
        saved.markdown != draft.markdown || saved.title != (original?.title ?: draft.title.trim()) ||
        saved.size !in draft.text.length..ReaderController.MAX_FILE_BYTES
    ) return null
    val request = saved.request(original, saved.title.encodeToByteArray())
    if (!tx.fingerprint.contentEquals(digest(request))) return null

    // Encode the draft only for a matching transaction, without downloading a second copy.
    val matches = withContext(Dispatchers.Default) {
        val bytes = draft.text.encodeToByteArray(throwOnInvalidSequence = true)
        bytes.size == saved.size && digest(bytes).contentEquals(saved.hash)
    }
    if (!matches) return null
    completeUpload(saved)
    return saved
}

internal suspend fun WatchClient.upload(
    original: Document?,
    title: String,
    markdown: Boolean,
    text: String,
    phase: WritePhaseListener,
    progress: (Int) -> Unit,
): Document {
    progress(0)
    require(original == null || original.title == title) { "Переименуйте документ отдельно от сохранения текста." }
    val name = title.titleBytes()
    val (content, hash) = withContext(Dispatchers.Default) {
        val bytes = text.encodeToByteArray(throwOnInvalidSequence = true)
        require(bytes.size <= ReaderController.MAX_FILE_BYTES) { "Документ больше 16 МиБ." }
        bytes to digest(bytes)
    }
    val target = Document(original?.id ?: 0, title, content.size, markdown, hash, null, digest(name))
    val request = target.request(original, name)
    val fingerprint = digest(request)
    val prior = transfers.pending
    if (prior != null) {
        val state = wire.status(prior)
        checkResumable(state)
        val same = prior.fingerprint.contentEquals(fingerprint)
        if (state == COMMITTED || (state == UNKNOWN && prior.committing)) {
            // Only the most recent COMMIT is remembered by v4. Never re-create an
            // ambiguous upload. Its assigned ID and exact META can still confirm it.
            if (!same) {
                transfers.pending = null
                error("Проверьте результат предыдущей записи в библиотеке часов.")
            }
            progress(99)
            return confirm(prior, target, progress)
        }
        if (state == STAGED && !same) throw PendingUpload()
        if (state == UNKNOWN) transfers.pending = null
    }
    // A prior commit can be verified without a new read. Writing bytes over an
    // overlay, even on resume, still requires a verified read in this process.
    if (original?.overlayHash != null && !original.snapshot().contentEquals(transfers.readOverlays[original.id])) {
        throw Conflict("Перед заменой откройте актуальный текст с отметками на часах.")
    }
    if (original != null) checkCurrent(original)
    val blocks = withContext(Dispatchers.Default) { codec.invoke(6, content) }
    check(blocks.size % RECORD == 0)
    cleanup(phase)
    phase(WritePhase.TRANSFER)
    val tx = transfers.pending ?: Pending(fingerprint)
    tx.committing = false
    transfers.pending = tx
    try {
        val staged = wire.begin(tx, target, request, blocks)
        wire.writeBlocks(content, blocks, staged, codec, progress)
        currentCoroutineContext().ensureActive()
        phase(WritePhase.COMMIT)
        progress(99)
        tx.committing = true
        transfers.pending = tx
        return withContext(NonCancellable) {
            val reply = try {
                wire.call(Op.COMMIT)
            } catch (e: LinkLost) {
                // A new connection will check TX_STATUS before considering another BEGIN.
                throw LinkLost("Связь прервалась при сохранении. Подключитесь снова, чтобы проверить результат.")
            } catch (e: IllegalStateException) {
                // Storage may have reported an I/O failure after publishing the root.
                if (wire.status(tx) != COMMITTED) throw e
                null
            }
            if (reply != null) {
                validate(target.copy(id = tx.assigned).matches(metadata(reply, title)))
                validate(reply.word(73) == blocks.size / RECORD)
            }
            confirm(tx, target, progress)
        }
    } catch (e: Exception) {
        if (!tx.committing && e !is LinkLost) {
            withContext(NonCancellable) { abort(tx) }
        }
        throw e
    }
}

private suspend fun WatchClient.confirm(tx: Pending, target: Document, progress: (Int) -> Unit): Document {
    validate(tx.assigned != 0 && (target.id == 0 || tx.assigned == target.id))
    val saved = target.copy(id = tx.assigned)
    checkCurrent(saved)
    completeUpload(saved)
    progress(100)
    return saved
}

private fun WatchClient.completeUpload(saved: Document) {
    transfers.readOverlays.remove(saved.id)
    transfers.pending = null
}

private suspend fun Wire.begin(tx: Pending, target: Document, request: ByteArray, blocks: ByteArray): Int {
    var reply = call(Op.BEGIN, tx.tx + request)
    var verified = 0
    var offset = 0
    while (true) {
        validate(reply.size == 16)
        val assigned = reply.word(0)
        val staged = reply.word(4)
        val ready = reply.word(12)
        validate(assigned != 0 && (target.id == 0 || target.id == assigned))
        validate(tx.assigned == 0 || tx.assigned == assigned)
        tx.assigned = assigned
        validate(staged in verified..blocks.size / RECORD && ready in 0..1)
        validate(ready == 1 || staged > verified)
        while (verified < staged) offset += blocks.word(verified++ * RECORD)
        validate(offset in 0..target.size && offset == reply.word(8))
        if (ready == 1) return staged
        reply = call(Op.RESUME)
    }
}

private suspend fun Wire.writeBlocks(
    content: ByteArray,
    blocks: ByteArray,
    staged: Int,
    codec: Codec,
    progress: (Int) -> Unit,
) {
    var offset = 0
    for (index in 0 until blocks.size / RECORD) {
        val start = index * RECORD
        val len = blocks.word(start)
        check(len in 1..minOf(BLOCK_MAX, content.size - offset))
        val end = offset + len
        if (index >= staged) {
            val reply = call(Op.OFFER, index.le() + blocks.copyOfRange(start, start + RECORD))
            validate(reply.size == 1 && reply.byte(0) <= 1)
            if (reply.byte(0) == 0) {
                var pos = offset
                while (pos < end) {
                    // LZ4 history resets at each 16 KiB boundary within a block.
                    val window = HISTORY - (pos - offset) % HISTORY
                    val count = minOf(end - pos, window, BATCH * 2)
                    val chunk = content.copyOfRange(pos, pos + count)
                    val packed = codec.invoke(4, chunk)
                    if (packed.isEmpty()) {
                        val n = minOf(count, BATCH)
                        validate(call(Op.WRITE, chunk.copyOf(n)).isEmpty())
                        pos += n
                    } else {
                        validate(call(Op.WRITE_LZ4, packed).isEmpty())
                        pos += count
                    }
                    progress(transferPercent(pos, content.size))
                }
            }
        }
        offset = end
        progress(transferPercent(offset, content.size))
    }
    check(offset == content.size)
}
