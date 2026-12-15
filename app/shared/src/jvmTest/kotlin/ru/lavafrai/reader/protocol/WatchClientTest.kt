package ru.lavafrai.reader.protocol

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import ru.lavafrai.reader.*
import kotlin.random.Random
import kotlin.test.*

// Unmodified Reader Sync server and document store, with a RAM backend and line-framed stdio.
private class Watch : ReaderPackets, AutoCloseable {
    private val process = ProcessBuilder(requireNotNull(System.getenv("READER_SERVER")))
        .redirectError(ProcessBuilder.Redirect.INHERIT).start()
    private val input = process.inputStream.bufferedReader()
    private val output = process.outputStream.bufferedWriter()
    private val replies = ArrayDeque<ByteArray>()
    private val transfers = UploadJournal()
    private var session = 0
    val commands = mutableListOf<Int>()
    var drop: (ByteArray) -> Boolean = { false }
    var corrupt: Int? = null
    var beforeReceive: suspend (ByteArray) -> Unit = {}

    private fun exchange(line: String): String {
        output.write(line)
        output.newLine()
        output.flush()
        return checkNotNull(input.readLine())
    }

    fun patch(id: Int, checked: Boolean) {
        assertEquals("OK", exchange("patch $id 3 ${if (checked) 120 else 32}"))
    }

    fun endSession() {
        assertEquals("OK", exchange("close"))
    }

    override suspend fun send(packet: ByteArray) {
        if (packet.byte(12) == 0) commands += packet.byte(2)
        val reply = exchange(packet.toHexString())
        if (reply.isNotEmpty() && !drop(packet)) {
            for (part in reply.split(' ').asReversed()) {
                val data = part.hexToByteArray()
                if (packet.byte(2) == corrupt) data[14] = (data.byte(14) xor 1).toByte()
                replies += data
            }
        }
    }

    override suspend fun receive(timeoutMillis: Long) = replies.removeFirstOrNull()?.also { beforeReceive(it) }

    suspend fun open(journal: UploadJournal = transfers): WatchClient {
        val client = WatchClient(this, NativeBridge, ++session, journal)
        client.open { assertEquals(session.toString().padStart(6, '0'), it) }
        return client
    }

    override fun close() {
        output.close()
        input.close()
        process.destroy()
    }
}

class WatchClientTest {
    @Test
    fun unavailableEditsAllowOnlyVerifiedBaseExportUntilRetry() = runTest {
        Watch().use { watch ->
            val client = watch.open()
            val text = "- [ ] Хлеб"
            val doc = client.save(null, "Список", true, text) {}
            watch.patch(doc.id, true)
            watch.beforeReceive = { packet ->
                // Simulate UNAVAILABLE_EDITS in part zero of LIST and META.
                val op = packet.byte(2) and 0x7f
                if (packet.byte(12) == 0 && (op == Op.LIST.code || op == Op.META.code)) {
                    packet[14 + 36] = 3
                }
            }
            val unavailable = client.list().documents.single()
            assertEquals(EditsIssue.UNAVAILABLE, unavailable.editsIssue)
            assertFailsWith<IllegalStateException> { client.read(unavailable) {} }
            assertFailsWith<IllegalStateException> { client.delete(unavailable) }
            assertEquals(text, client.readBase(unavailable) {})
            assertTrue(client.transfers.readOverlays.isEmpty())
            watch.corrupt = Op.READ.code
            assertFailsWith<LinkLost> { client.readBase(unavailable) {} }
            watch.corrupt = null
            watch.beforeReceive = {}
            val restored = client.list().documents.single()
            assertTrue(restored.editsAvailable)
            assertEquals("- [x] Хлеб", client.read(restored) {})
            client.close()
        }
    }

    @Test
    fun cancellationDrainsMultipartReadAndDoesNotStartAnotherChunk() = runTest {
        Watch().use { watch ->
            val client = watch.open()
            val doc = client.save(null, "Книга", false, "текст".repeat(900)) {}
            val other = client.save(null, "Другой", false, "новый") {}
            watch.commands.clear()
            val receiving = CompletableDeferred<Unit>()
            val resume = CompletableDeferred<Unit>()
            var fragments = 0
            watch.beforeReceive = { packet ->
                if (packet.byte(2) == (Op.READ.code or 0x80) && ++fragments == 2) {
                    receiving.complete(Unit)
                    resume.await()
                }
            }
            val read = launch {
                client.read(doc) {}
                fail("Cancelled read returned a document")
            }
            receiving.await()
            read.cancel()
            resume.complete(Unit)
            read.join()
            assertTrue(read.isCancelled)
            assertEquals(18, fragments)
            assertEquals(listOf(Op.META.code, Op.READ.code), watch.commands)
            client.ping()
            assertEquals(2, client.list().documents.size)
            assertEquals("новый", client.read(other) {})
            assertTrue(watch.commands.none { it in listOf(Op.HELLO.code, Op.CLOSE.code, Op.ABORT.code) })
            client.close()
        }
    }

    @Test
    fun remoteCloseIsDetectedByInfoWithoutReopeningApproval() = runTest {
        Watch().use { watch ->
            val client = watch.open()
            watch.commands.clear()
            watch.endSession()
            val error = assertFailsWith<LinkLost> { client.ping() }
            assertEquals("Сеанс завершён на часах.", error.message)
            assertEquals(listOf(Op.INFO.code), watch.commands)
        }
    }

    @Test
    fun roundTripUtf8CompressionEmptyAndMetadata() = runTest {
        Watch().use { watch ->
            val client = watch.open()
            assertEquals(Catalog(emptyList(), 16), client.list())
            val name = "Книга 📖".repeat(50)
            val text = "\uFEFFПривет\r\n" + "История о чае ☕\r\n".repeat(6500) + "e\u0301\n"
            val progress = mutableListOf<Int>()
            val book = client.save(null, name, true, text) { progress += it }
            assertEquals(listOf(99, 100), progress.takeLast(2))
            assertTrue(progress.zipWithNext().all { (a, b) -> a <= b })
            assertTrue(Op.WRITE_LZ4.code in watch.commands)
            assertEquals(text, client.read(book) {})
            val other = client.save(null, name, true, "") {}
            assertNotEquals(book.id, other.id)
            assertEquals("", client.read(other) {})
            client.rename(book, "Новое название")
            val renamed = client.list().documents.first()
            assertEquals("Новое название", renamed.title)
            assertFailsWith<Conflict> { client.delete(book) }
            client.changeFormat(renamed, false)
            assertFailsWith<Conflict> { client.save(renamed, renamed.title, true, "stale") {} }
            val updated = client.list().documents.first()
            assertFalse(updated.markdown)
            client.delete(updated)
            client.delete(other)
            assertTrue(client.list().documents.isEmpty())
            client.close()
        }
    }

    @Test
    fun patchesAreVerifiedAndIncludedInEdits() = runTest {
        Watch().use { watch ->
            val client = watch.open()
            val old = client.save(null, "Список", true, "- [ ] Чай\r\n") {}
            watch.patch(old.id, true)
            assertFailsWith<Conflict> { client.read(old) {} }
            val doc = client.list().documents.single()
            assertNotNull(doc.overlayHash)
            assertFailsWith<Conflict> { client.save(doc, doc.title, true, "замена") {} }
            val text = client.read(doc) {}
            assertEquals("- [x] Чай\r\n", text)
            watch.patch(doc.id, false)
            assertFailsWith<Conflict> { client.save(doc, doc.title, true, text) {} }
            watch.patch(doc.id, true)
            // Exporting another document must not invalidate the editor's verified snapshot.
            val second = client.save(null, "Книга", true, "- [ ] Дочитать") {}
            watch.patch(second.id, true)
            client.read(client.list().documents.last()) {}
            val next = text + "- [ ] Молоко"
            val saved = client.save(doc, doc.title, false, next) {}
            assertEquals(doc.id, saved.id)
            assertNull(saved.overlayHash)
            assertEquals(next, client.read(saved) {})
            client.close()
        }
    }

    @Test
    fun neverExposesCorruptOrMixedSnapshots() = runTest {
        Watch().use { watch ->
            val client = watch.open()
            val doc = client.save(null, "Задачи", true, "- [ ] Встреча") {}
            watch.corrupt = Op.READ.code
            assertFailsWith<LinkLost> { client.read(doc) { assertTrue(it < 100) } }
            watch.corrupt = null
            assertFailsWith<Conflict> {
                client.read(doc) { if (it == 99) watch.patch(doc.id, true) }
            }
            val patched = client.list().documents.single()
            watch.corrupt = Op.READ_OVERLAY.code
            assertFailsWith<LinkLost> { client.read(patched) { assertTrue(it < 100) } }
            client.close()
        }
    }

    @Test
    fun lostCommitReplyDoesNotCreateDuplicate() = runTest {
        Watch().use { watch ->
            val first = watch.open()
            watch.drop = { it.byte(2) == Op.COMMIT.code }
            assertFailsWith<LinkLost> {
                first.save(null, "📚", false, "текст") { assertTrue(it < 100) }
            }
            first.close()
            watch.drop = { false }
            val second = watch.open()
            watch.commands.clear()
            val saved = second.save(null, "📚", false, "текст") {}
            assertEquals(listOf(Op.TX_STATUS.code, Op.META.code), watch.commands)
            assertTrue(second.list().documents.single().matches(saved))
            val copy = second.save(null, "📚", false, "текст") {}
            assertNotEquals(saved.id, copy.id)
            second.close()
        }
    }

    @Test
    fun reloadedTabClosesOnlyItsPreviousSessionBeforeFreshApproval() = runTest {
        Watch().use { watch ->
            val first = watch.open()
            first.ping()
            val other = WatchClient(watch, NativeBridge, 2)
            other.closePrevious(1_000_001)
            assertFailsWith<IllegalStateException> { other.open { fail() } }
            first.ping()
            val reloaded = WatchClient(watch, NativeBridge, 3)
            reloaded.closePrevious(1)
            var prompt: String? = null
            reloaded.open { prompt = it }
            assertEquals("000003", prompt)
            assertFailsWith<LinkLost> { first.ping() }
            reloaded.ping()
            reloaded.close()
        }
    }

    @Test
    fun lostCommitInLastSlotIsVerifiedAfterRestart() = runTest {
        Watch().use { watch ->
            var record: String? = null
            val first = watch.open(UploadJournal { record = it })
            repeat(15) { first.save(null, "Книга $it", false, "") {} }
            assertNull(record)
            watch.drop = { it.byte(2) == Op.COMMIT.code }
            assertFailsWith<LinkLost> { first.save(null, "Последний", false, "текст") {} }
            first.close()
            watch.drop = { false }
            val second = watch.open(UploadJournal(assertNotNull(record)) { record = it })
            val full = second.list()
            assertEquals(full.capacity, full.documents.size)
            assertTrue(second.hasPendingUpload)
            val draft = Draft(null, "Последний", "текст", false)
            assertNull(second.verifyUpload(draft.copy(text = "Текст")))
            assertNull(second.verifyUpload(draft.copy(title = "Копия")))
            assertNull(second.verifyUpload(draft.copy(markdown = true)))
            assertTrue(second.hasPendingUpload)
            watch.commands.clear()
            val saved = assertNotNull(second.verifyUpload(draft))
            assertEquals(listOf(Op.TX_STATUS.code, Op.META.code), watch.commands)
            assertTrue(full.documents.last().matches(saved))
            assertFalse(second.hasPendingUpload)
            assertNull(record)
            second.close()
        }
    }

    @Test
    fun lostCopyWithIdenticalMetadataNeverRebindsItsOriginal() = runTest {
        Watch().use { watch ->
            val first = watch.open()
            val original = first.save(null, "Пример", true, "текст") {}
            watch.drop = { it.byte(2) == Op.COMMIT.code }
            assertFailsWith<LinkLost> { first.save(null, "Пример", true, "текст") {} }
            first.close()
            watch.drop = { false }
            val second = watch.open()
            watch.commands.clear()
            assertNull(second.verifyUpload(Draft(original, "Пример", "текст", true)))
            assertTrue(watch.commands.isEmpty())
            val copy = second.save(null, "Пример", true, "текст") {}
            assertNotEquals(original.id, copy.id)
            assertEquals(2, second.list().documents.size)
            second.close()
        }
    }

    @Test
    fun cancelCleanupBeforeRenameOrDeleteKeepsTheSessionAndOriginal() = runTest {
        Watch().use { watch ->
            val seed = watch.open()
            val book = seed.save(null, "Книга", false, "Текст") {}
            seed.close()
            val reader = ReaderController(backgroundScope) {
                Connection("watch", "Watch", WatchClient(watch, NativeBridge, 2)) {}
            }
            reader.connect()
            reader.state.first { it.busy == null }
            watch.commands.clear()
            for (op in listOf(Op.RENAME, Op.DELETE, Op.SET_FORMAT)) {
                val ready = CompletableDeferred<Unit>()
                val resume = CompletableDeferred<Unit>()
                val waitFor = if (op == Op.SET_FORMAT) Op.META else Op.GC
                watch.beforeReceive = { packet ->
                    if (packet.byte(2) == (waitFor.code or 0x80)) {
                        ready.complete(Unit)
                        resume.await()
                    }
                }
                when (op) {
                    Op.RENAME -> reader.rename(book, "Новое название")
                    Op.DELETE -> reader.delete(book)
                    else -> reader.setFormat(book, true)
                }
                ready.await()
                if (waitFor == Op.GC) assertEquals("Освобождаем место на часах", reader.state.value.busy)
                assertTrue(reader.state.value.canCancel)
                reader.cancel()
                resume.complete(Unit)
                val idle = reader.state.first { it.busy == null }
                assertTrue(idle.connected)
                assertNull(idle.error)
                assertFalse(op.code in watch.commands)
            }
            reader.refresh()
            assertTrue(reader.state.first { it.busy == null }.documents.single().matches(book))
            reader.disconnect()
        }
    }

    @Test
    fun editorSwitchesFormatWithOneMetadataWriteAndPreservesOverlay() = runTest {
        Watch().use { watch ->
            val seed = watch.open()
            val book = seed.save(null, "План", true, "- [ ] Чай") {}
            watch.patch(book.id, true)
            seed.close()
            val reader = ReaderController(backgroundScope) {
                Connection("watch", "Watch", WatchClient(watch, NativeBridge, 2)) {}
            }
            reader.connect()
            val current = reader.state.first { it.busy == null }.documents.single()
            reader.open(current)
            val draft = assertNotNull(reader.state.first { it.busy == null }.draft)
            assertEquals("- [x] Чай", draft.text)
            watch.commands.clear()
            reader.edit(draft.text, markdown = false)
            reader.save(current.title, false)
            val saved = reader.state.first { it.busy == null }
            assertEquals(listOf(Op.META.code, Op.SET_FORMAT.code), watch.commands)
            assertFalse(saved.draft!!.dirty)
            assertFalse(saved.stale)
            reader.refresh()
            val latest = reader.state.first { it.busy == null }.documents.single()
            assertTrue(current.copy(markdown = false).matches(latest))
            assertNotNull(latest.overlayHash)
            reader.disconnect()
        }
    }

    @Test
    fun deletingAnotherBookDoesNotPreventExplicitAbortOfAnInterruptedUpload() = runTest {
        Watch().use { watch ->
            val first = watch.open()
            val book = first.save(null, "Старый", false, "Текст") {}
            watch.drop = { it.byte(2) == Op.OFFER.code }
            assertFailsWith<LinkLost> { first.save(null, "Новый", false, "Запись") {} }
            first.close()
            watch.drop = { false }
            val second = watch.open()
            second.delete(book)
            watch.commands.clear()
            val phases = mutableListOf<WritePhase>()
            second.discardUpload { phases += it }
            assertEquals(listOf(WritePhase.CLEANUP, WritePhase.COMMIT), phases)
            assertEquals(Op.GC.code, watch.commands.first())
            assertEquals(listOf(Op.TX_STATUS.code, Op.ABORT.code), watch.commands.takeLast(2))
            assertFalse(second.hasPendingUpload)
            assertTrue(second.list().documents.isEmpty())
            second.save(null, "Новый", false, "Другая запись") {}
            second.close()
        }
    }

    @Test
    fun changedDraftNeedsExplicitDiscardAndStaleOrUnknownIdCannotAbort() = runTest {
        Watch().use { watch ->
            var record: String? = null
            val first = watch.open(UploadJournal { record = it })
            val text = "Личный текст".repeat(9000)
            watch.drop = { it.byte(2) == Op.OFFER.code && it.word(14) == 1 }
            assertFailsWith<LinkLost> { first.save(null, "Книга", true, text) {} }
            first.close()
            val own = assertNotNull(record)
            assertEquals(88, own.length)
            watch.drop = { false }
            watch.commands.clear()
            val unrelated = watch.open(UploadJournal(Pending(ByteArray(32)).encode()))
            unrelated.discardUpload()
            unrelated.close()
            val second = watch.open(UploadJournal(own) { record = it })
            assertFailsWith<PendingUpload> { second.save(null, "Книга", true, "$text!") {} }
            assertFailsWith<PendingUpload> { second.save(null, "Книга", false, text) {} }
            assertFailsWith<PendingUpload> { second.save(null, "Копия", true, text) {} }
            assertEquals(own, record)
            assertFalse(Op.ABORT.code in watch.commands)
            assertFalse(Op.BEGIN.code in watch.commands)
            second.discardUpload()
            assertEquals(listOf(Op.TX_STATUS.code, Op.ABORT.code), watch.commands.takeLast(2))
            assertNull(record)
            assertTrue(second.list().documents.isEmpty())
            val changed = second.save(null, "Книга", false, "Новый текст") {}
            assertEquals("Новый текст", second.read(changed) {})
            second.close()
        }
    }

    @Test
    fun restartedUpdateWithOverlayRequiresReadForResumeButNotForCommitVerification() = runTest {
        Watch().use { watch ->
            var record: String? = null
            fun restore() = UploadJournal(record) { record = it }
            val first = watch.open(restore())
            val task = first.save(null, "План", true, "- [ ] Чай") {}
            watch.patch(task.id, true)
            val original = first.list().documents.single()
            val edit = first.read(original) {} + "\n- [ ] Кофе"
            watch.drop = { it.byte(2) == Op.OFFER.code }
            assertFailsWith<LinkLost> { first.save(original, original.title, true, edit) {} }
            first.close()
            watch.drop = { false }
            val second = watch.open(restore())
            assertFailsWith<PendingUpload> { second.save(original, original.title, true, "$edit!") {} }
            assertFailsWith<Conflict> { second.save(original, original.title, true, edit) {} }
            second.read(original) {}
            watch.drop = { it.byte(2) == Op.COMMIT.code }
            assertFailsWith<LinkLost> { second.save(original, original.title, true, edit) {} }
            second.close()
            watch.drop = { false }
            val third = watch.open(restore())
            watch.commands.clear()
            val saved = assertNotNull(third.verifyUpload(Draft(original, original.title, edit, true)))
            assertEquals(listOf(Op.TX_STATUS.code, Op.META.code), watch.commands)
            assertEquals(edit, third.read(saved) {})
            assertNull(record)
            third.close()
        }
    }

    @Test
    fun changedWatchOverlayAllowsDiscardButNeverPublishOfStaleStage() = runTest {
        Watch().use { watch ->
            val first = watch.open()
            val task = first.save(null, "План", true, "- [ ] Чай") {}
            watch.drop = { it.byte(2) == Op.OFFER.code }
            assertFailsWith<LinkLost> { first.save(task, task.title, true, "Изменения") {} }
            first.close()
            watch.patch(task.id, true)
            watch.drop = { false }
            val second = watch.open()
            watch.commands.clear()
            assertFailsWith<PendingUpload> { second.save(task, task.title, true, "Изменения") {} }
            assertEquals(listOf(Op.TX_STATUS.code), watch.commands)
            second.discardUpload()
            val original = second.list().documents.single()
            assertEquals("- [x] Чай", second.read(original) {})
            second.close()
        }
    }

    @Test
    fun interruptedUploadResumesOnlyItsOwnBlocks() = runTest {
        Watch().use { watch ->
            val first = watch.open()
            val random = Random(31)
            val text = String(CharArray(150_000) { random.nextInt(32, 127).toChar() })
            watch.drop = { it.byte(2) == Op.OFFER.code && it.word(14) == 2 }
            assertFailsWith<LinkLost> { first.save(null, "book", true, text) {} }
            first.close()
            assertTrue(Op.WRITE.code in watch.commands)
            watch.drop = { false }
            val stranger = WatchClient(watch, NativeBridge, 101)
            stranger.open {}
            assertFailsWith<IllegalStateException> { stranger.save(null, "unrelated", true, "b") {} }
            assertFalse(Op.ABORT.code in watch.commands)
            stranger.close()
            val second = watch.open()
            val saved = second.save(null, "book", true, text) {}
            assertTrue(Op.RESUME.code in watch.commands)
            assertEquals(text, second.read(saved) {})
            second.close()
        }
    }

    @Test
    fun cancelledUploadDoesNotPublishOrLockTheStore() = runTest {
        Watch().use { watch ->
            val client = watch.open()
            val upload = launch {
                client.save(null, "Отмена", false, "aaa".repeat(30_000)) {
                    if (it > 0) cancel()
                }
            }
            upload.join()
            assertTrue(upload.isCancelled)
            assertTrue(Op.ABORT.code in watch.commands)
            assertFalse(Op.COMMIT.code in watch.commands)
            assertTrue(client.list().documents.isEmpty())
            val saved = client.save(null, "Новый", false, "a") {}
            assertEquals("a", client.read(saved) {})
            client.close()
        }
    }
}
