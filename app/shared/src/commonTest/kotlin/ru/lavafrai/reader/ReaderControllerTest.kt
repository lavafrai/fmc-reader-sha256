package ru.lavafrai.reader

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.*

@OptIn(ExperimentalCoroutinesApi::class)
class ReaderControllerTest {
    private data class Write(val target: Int?, val text: String, val markdown: Boolean)

    private class Watch(private val id: String = "watch-1") : LibrarySession {
        var text = "- [x] Хлеб"
        var book = Document(1, "Покупки", text.encodeToByteArray().size, true, ByteArray(32), null, ByteArray(32))
        val writes = mutableListOf<Write>()
        var approval: CompletableDeferred<Unit>? = null
        var finishList: CompletableDeferred<Unit>? = null
        var finishVerification: CompletableDeferred<Unit>? = null
        var finishRead: CompletableDeferred<Unit>? = null
        var finishPing: CompletableDeferred<Unit>? = null
        var finishSave: CompletableDeferred<Unit>? = null
        var saveError: Exception? = null
        var failPing = false
        var pings = 0
        var reads = 0
        var closes = 0
        var releases = 0

        fun connection() = Connection(id, "CMF Watch Pro 2", this) { releases++ }

        override suspend fun open(onCode: (String) -> Unit) {
            onCode("000712")
            approval?.await()
        }

        override suspend fun ping() {
            pings++
            finishPing?.let { withContext(NonCancellable) { it.await() } }
            if (failPing) throw LinkLost("Disconnected")
        }

        override val hasPendingUpload: Boolean get() = finishVerification != null

        override suspend fun verifyUpload(draft: Draft): Document? {
            finishVerification?.await()
            return null
        }

        override suspend fun list(): Catalog {
            finishList?.await()
            return Catalog(listOf(book), 16)
        }

        override suspend fun read(document: Document, progress: (Int) -> Unit): String {
            reads++
            assertEquals(book.id, document.id)
            finishRead?.await()
            return text
        }

        override suspend fun readBase(document: Document, progress: (Int) -> Unit): String =
            fail("Unexpected recovery export")

        override suspend fun save(
            original: Document?,
            title: String,
            markdown: Boolean,
            text: String,
            phase: WritePhaseListener,
            progress: (Int) -> Unit,
        ): Document {
            writes.add(Write(original?.id, text, markdown))
            progress(50)
            finishSave?.await()
            saveError?.let { throw it }
            progress(100)
            return book.copy(
                id = original?.id ?: 2, title = title, markdown = markdown,
                size = text.encodeToByteArray().size, hash = ByteArray(32) { 1 },
            )
        }

        override suspend fun rename(document: Document, title: String, phase: WritePhaseListener) =
            fail("Unexpected rename")

        override suspend fun changeFormat(
            document: Document,
            markdown: Boolean,
            phase: WritePhaseListener,
        ): Document {
            assertEquals(book, document)
            phase(WritePhase.COMMIT)
            finishSave?.await()
            book = document.copy(markdown = markdown)
            saveError?.let { throw it }
            return book
        }

        override suspend fun delete(document: Document, phase: WritePhaseListener) = fail("Unexpected delete")
        override suspend fun close() { closes++ }
    }

    private fun TestScope.openBook(watch: Watch): ReaderController {
        val reader = ReaderController(backgroundScope) { watch.connection() }
        reader.connect()
        runCurrent()
        reader.open(watch.book)
        runCurrent()
        assertFalse(assertNotNull(reader.state.value.draft).dirty)
        return reader
    }

    @Test
    fun approvalPrecedesCatalogAndKeepaliveStopsInBackgroundAndAfterDisconnect() = runTest {
        val watch = Watch()
        val approval = CompletableDeferred<Unit>()
        watch.approval = approval
        val selected = CompletableDeferred<Unit>()
        val reader = ReaderController(backgroundScope) {
            selected.await()
            watch.connection()
        }
        reader.connect()
        assertEquals(OPEN_READER_HINT, reader.state.value.busyHint)
        assertNull(reader.state.value.code)
        selected.complete(Unit)
        runCurrent()
        assertEquals("000712", reader.state.value.code)
        assertNotEquals(OPEN_READER_HINT, reader.state.value.busyHint)
        assertFalse(reader.state.value.connected)
        assertTrue(reader.state.value.documents.isEmpty())
        approval.complete(Unit)
        runCurrent()
        assertNull(reader.state.value.code)
        assertNull(reader.state.value.busyHint)
        assertTrue(reader.state.value.connected)
        assertEquals(watch.book, reader.state.value.documents.single())

        advanceTimeBy(2_000)
        runCurrent()
        assertEquals(1, watch.pings)
        reader.setForeground(false)
        advanceTimeBy(120_000)
        runCurrent()
        assertEquals(1, watch.pings)
        reader.setForeground(true)
        runCurrent()
        assertEquals(2, watch.pings)
        val count = watch.pings
        reader.disconnect()
        runCurrent()
        advanceTimeBy(90_000)
        runCurrent()
        assertEquals(count, watch.pings)
        assertEquals(1, watch.closes)
        assertEquals(1, watch.releases)
        assertFalse(reader.state.value.connected)
    }

    @Test
    fun lostHeartbeatAndDifferentWatchWithIdenticalNameAndDocumentIdRequireCopy() = runTest {
        val first = Watch("first")
        val second = Watch("second")
        var selected = first
        val reader = ReaderController(backgroundScope) { selected.connection() }
        reader.connect()
        runCurrent()
        reader.open(first.book)
        runCurrent()
        reader.edit("правки")
        val draft = assertNotNull(reader.state.value.draft)
        first.failPing = true
        advanceTimeBy(2_000)
        runCurrent()
        assertFalse(reader.state.value.connected)
        assertTrue(reader.state.value.documents.isEmpty())
        assertEquals(1, first.releases)
        assertEquals(draft, reader.state.value.draft)
        assertNotNull(reader.state.value.error)

        selected = second
        reader.connect()
        runCurrent()
        assertTrue(reader.state.value.conflict)
        assertFalse(reader.state.value.isOpen(second.book))
        reader.clearError()
        reader.save("Покупки", true)
        runCurrent()
        assertTrue(reader.state.value.conflict)
        assertTrue(second.writes.isEmpty())
        assertEquals(draft, reader.state.value.draft)
        reader.save("Копия", true, copy = true)
        runCurrent()
        assertEquals(listOf(Write(null, "правки", true)), second.writes)
        assertNull(reader.state.value.error)
        assertEquals(listOf(1, 2), reader.state.value.documents.map { it.id }.sorted())
        val copy = assertNotNull(reader.state.value.draft)
        assertEquals("second", copy.deviceId)
        assertEquals(2, copy.original?.id)
        assertFalse(copy.dirty)
    }

    @Test
    fun interruptedSaveRetainsTheOriginalSnapshotForRetry() = runTest {
        val watch = Watch()
        val reader = openBook(watch)
        reader.edit("новый текст")
        val before = assertNotNull(reader.state.value.draft)
        watch.saveError = LinkLost("Interrupted")
        reader.save(before.title, true)
        runCurrent()
        assertFalse(reader.state.value.connected)
        assertEquals(before, reader.state.value.draft)
        assertEquals(1, watch.releases)
        watch.saveError = null
        reader.connect()
        runCurrent()
        reader.save(before.title, true)
        runCurrent()
        assertEquals(List(2) { Write(1, "новый текст", true) }, watch.writes)
        assertFalse(assertNotNull(reader.state.value.draft).dirty)
    }

    @Test
    fun dirtyDraftCannotBeOverwrittenOrDeleted() = runTest {
        val watch = Watch()
        val reader = openBook(watch)
        reader.edit("не сохранено")
        val before = assertNotNull(reader.state.value.draft)
        val replacements = listOf<() -> Unit>(
            { reader.open(watch.book) },
            { reader.newDraft() },
            { reader.importFile("other.txt", "замена".encodeToByteArray()) },
            { reader.delete(watch.book) },
        )
        for (replace in replacements) {
            reader.clearError()
            replace()
            runCurrent()
            assertNotNull(reader.state.value.error)
            assertEquals(before, reader.state.value.draft)
        }
        assertEquals(1, watch.reads)
        var exported: String? = null
        reader.export(watch.book) { exported = it }
        runCurrent()
        assertEquals(watch.text, exported)
        assertEquals(before, reader.state.value.draft)
    }

    @Test
    fun cancellingInFlightWritePreservesSessionAndEdits() = runTest {
        val watch = Watch()
        val reader = openBook(watch)
        watch.finishSave = CompletableDeferred()
        reader.edit("новый текст")
        val draft = assertNotNull(reader.state.value.draft)
        reader.save("Покупки", true)
        runCurrent()
        assertTrue(reader.state.value.canCancel)
        reader.cancel()
        assertFalse(reader.state.value.canCancel)
        runCurrent()
        assertTrue(reader.state.value.connected)
        assertNull(reader.state.value.busy)
        assertNull(reader.state.value.error)
        assertEquals(0, watch.closes)
        assertEquals(0, watch.releases)
        assertEquals(draft, reader.state.value.draft)
        watch.finishSave = null
        reader.save("Покупки", true)
        runCurrent()
        assertFalse(assertNotNull(reader.state.value.draft).dirty)
    }

    @Test
    fun cancelReadAndExportThenReopenInTheSameSession() = runTest {
        val watch = Watch()
        val reader = ReaderController(backgroundScope) { watch.connection() }
        reader.connect()
        runCurrent()
        watch.finishRead = CompletableDeferred()
        reader.open(watch.book)
        runCurrent()
        reader.cancel()
        runCurrent()
        assertTrue(reader.state.value.connected)
        assertNull(reader.state.value.draft)
        assertEquals(listOf(watch.book), reader.state.value.documents)
        reader.export(watch.book) { fail("Cancelled export must not open the file picker") }
        runCurrent()
        reader.cancel()
        runCurrent()
        assertEquals(0, watch.closes)
        assertEquals(0, watch.releases)
        assertNull(reader.state.value.error)
        watch.finishRead = null
        reader.open(watch.book)
        runCurrent()
        assertTrue(reader.state.value.isOpen(watch.book))
        reader.closeDraft()
        assertFalse(reader.state.value.isOpen(watch.book))
        assertEquals(3, watch.reads)
    }

    @Test
    fun cancellationBeforeApprovalStillReleasesTheLink() = runTest {
        val watch = Watch().apply { approval = CompletableDeferred() }
        val reader = ReaderController(backgroundScope) { watch.connection() }
        reader.connect()
        reader.cancel()
        runCurrent()
        assertFalse(reader.state.value.connected)
        assertNull(reader.state.value.code)
        assertNull(reader.state.value.busy)
        assertNull(reader.state.value.busyHint)
        assertEquals(1, watch.releases)
    }

    @Test
    fun failedInFlightHeartbeatWinsOverQueuedRead() = runTest {
        val watch = Watch()
        val reader = ReaderController(backgroundScope) { watch.connection() }
        reader.connect()
        runCurrent()
        val gate = CompletableDeferred<Unit>()
        watch.finishPing = gate
        watch.failPing = true
        advanceTimeBy(2_000)
        runCurrent()
        reader.open(watch.book)
        gate.complete(Unit)
        runCurrent()
        assertFalse(reader.state.value.connected)
        assertEquals(0, watch.reads)
        assertEquals(1, watch.releases)
        assertNotNull(reader.state.value.error)
        assertNull(reader.state.value.busy)
    }

    @Test
    fun offlineImportValidatesUtf8AndPreservesTextAndFormat() = runTest {
        val reader = ReaderController(backgroundScope) { fail("Unexpected Bluetooth request") }
        for (bytes in listOf(byteArrayOf(0xc3.toByte(), 0x28), byteArrayOf(65, 0, 66))) {
            reader.importFile("broken.txt", bytes)
            assertNotNull(reader.state.value.error)
            assertNull(reader.state.value.draft)
            reader.clearError()
        }
        val text = "\uFEFF🚆\r\n- [x] Билеты\r\nи\u0306"
        for (extension in listOf("md", "MARKDOWN", "TXT")) {
            reader.importFile("Путь.1.$extension", text.encodeToByteArray())
            val draft = assertNotNull(reader.state.value.draft)
            assertEquals("Путь.1", draft.title)
            assertEquals(text, draft.text)
            assertEquals(extension != "TXT", draft.markdown)
            assertTrue(draft.dirty)
            assertFalse(draft.needsDiscard)
            reader.closeDraft()
        }
    }

    @Test
    fun onlyACompletedExportOfThisDraftSuppressesDiscard() = runTest {
        val reader = ReaderController(backgroundScope) { fail("Unexpected connection") }
        reader.importFile("Book.txt", "a".encodeToByteArray())
        val key = reader.state.value.draftKey
        reader.edit("b")
        val firstExport = reader.onFileWritten("b")
        assertTrue(reader.state.value.draft!!.needsDiscard)
        reader.edit("c")
        firstExport()
        assertTrue(reader.state.value.draft!!.needsDiscard)
        val finish = reader.onFileWritten("c")
        finish()
        val exported = reader.state.value.draft!!
        assertTrue(exported.exported)
        assertTrue(exported.dirty)
        assertFalse(exported.needsDiscard)
        reader.edit("c", markdown = true)
        assertTrue(reader.state.value.draft!!.needsDiscard)
        reader.closeDraft()
        reader.newDraft("Book", "c", markdown = false)
        assertNotEquals(key, reader.state.value.draftKey)
        finish()
        assertTrue(reader.state.value.draft!!.needsDiscard)
    }

    @Test
    fun cancellingSlowImportCannotReplaceTheNextDocument() = runTest {
        val watch = Watch()
        val reader = ReaderController(backgroundScope) { watch.connection() }
        reader.connect()
        runCurrent()
        val gate = CompletableDeferred<Unit>()
        reader.importFile {
            gate.await()
            "slow.txt" to "slow".encodeToByteArray()
        }
        reader.open(watch.book)
        assertTrue(reader.state.value.canCancel)
        assertEquals(0, watch.reads)
        reader.cancel()
        runCurrent()
        reader.open(watch.book)
        gate.complete(Unit)
        runCurrent()
        assertEquals(watch.text, reader.state.value.draft?.text)
        assertEquals(1, watch.reads)
        assertEquals(0, watch.releases)
    }

    @Test
    fun reconnectReloadsChangedMarksAndPreservesConcurrentEdits() = runTest {
        val watch = Watch()
        val reader = openBook(watch)
        val key = reader.state.value.draftKey
        reader.disconnect()
        runCurrent()
        watch.text = "- [ ] Хлеб"
        watch.book = watch.book.copy(overlayHash = ByteArray(32) { 1 })
        reader.connect()
        runCurrent()
        assertEquals(watch.text, reader.state.value.draft?.text)
        assertNotEquals(key, reader.state.value.draftKey)
        assertFalse(reader.state.value.stale)
        reader.refresh()
        runCurrent()
        assertEquals(2, watch.reads)
        watch.book = watch.book.copy(overlayHash = null)
        watch.text = "- [x] Хлеб"
        val gate = CompletableDeferred<Unit>()
        watch.finishRead = gate
        reader.refresh()
        runCurrent()
        reader.edit("локальные правки")
        gate.complete(Unit)
        runCurrent()
        assertTrue(reader.state.value.stale)
        assertTrue(reader.state.value.conflict)
        assertEquals("локальные правки", reader.state.value.draft?.text)
        reader.refresh()
        runCurrent()
        assertEquals(3, watch.reads)
        assertEquals("локальные правки", reader.state.value.draft?.text)
        reader.reloadDraft()
        runCurrent()
        assertFalse(reader.state.value.stale)
        assertFalse(reader.state.value.conflict)
        assertEquals(watch.text, reader.state.value.draft?.text)
    }

    @Test
    fun editsAfterReloadConfirmationSurviveCatalogAndPendingUploadChecks() = runTest {
        for (confirmDiscard in listOf(true, false)) {
            val watch = Watch()
            val reader = openBook(watch)
            val gate = CompletableDeferred<Unit>()
            watch.book = watch.book.copy(overlayHash = ByteArray(32) { 1 })
            if (confirmDiscard) {
                reader.edit("старый черновик")
                watch.finishList = gate
                reader.reloadDraft()
            } else {
                watch.finishVerification = gate
                reader.refresh()
            }
            runCurrent()
            assertNotNull(reader.state.value.busy)
            reader.edit("после подтверждения")
            gate.complete(Unit)
            runCurrent()
            assertTrue(reader.state.value.conflict)
            assertTrue(reader.state.value.stale)
            assertEquals("после подтверждения", reader.state.value.draft?.text)
            assertEquals(1, watch.reads)
        }
    }

    @Test
    fun formatOnlySaveKeepsOverlayAndConcurrentTextAndFormatChanges() = runTest {
        val watch = Watch()
        watch.book = watch.book.copy(overlayHash = ByteArray(32) { 1 })
        val reader = openBook(watch)
        val gate = CompletableDeferred<Unit>()
        watch.finishSave = gate
        reader.edit(watch.text, markdown = false)
        assertTrue(reader.state.value.draft!!.formatOnly)
        reader.save(watch.book.title, false)
        runCurrent()
        assertFalse(reader.state.value.canCancel)
        reader.cancel()
        reader.edit("новая правка", markdown = true)
        gate.complete(Unit)
        runCurrent()
        assertTrue(watch.writes.isEmpty())
        val draft = assertNotNull(reader.state.value.draft)
        assertEquals("новая правка", draft.text)
        assertTrue(draft.markdown)
        assertTrue(draft.dirty)
        assertFalse(draft.formatOnly)
        assertEquals(watch.text, draft.baseline)
        assertEquals(watch.book, draft.original)
        assertNotNull(watch.book.overlayHash)
        assertFalse(watch.book.markdown)
        assertFalse(reader.state.value.stale)
    }

    @Test
    fun reconnectVerifiesLostFormatReplyWithoutReplacingEdits() = runTest {
        val watch = Watch()
        val reader = openBook(watch)
        reader.edit(watch.text, markdown = false)
        watch.saveError = LinkLost("No reply")
        reader.save(watch.book.title, false)
        runCurrent()
        assertFalse(reader.state.value.connected)
        reader.edit("дальнейшие правки")
        reader.connect()
        runCurrent()
        assertFalse(reader.state.value.stale)
        assertNull(reader.state.value.error)
        val draft = assertNotNull(reader.state.value.draft)
        assertTrue(draft.dirty)
        assertEquals("дальнейшие правки", draft.text)
        assertEquals(watch.book, draft.original)
        assertEquals(1, watch.reads)
    }

    @Test
    fun saveAcknowledgesOnlySubmittedTextAndFormat() = runTest {
        val watch = Watch()
        val reader = openBook(watch)
        val gate = CompletableDeferred<Unit>()
        watch.finishSave = gate
        reader.edit("первая версия")
        reader.save("Покупки", true)
        runCurrent()
        assertEquals(50, reader.state.value.progress)
        reader.edit("следующая версия", markdown = false)
        reader.save("Покупки", false)
        reader.closeDraft()
        advanceTimeBy(90_000)
        runCurrent()
        assertEquals(0, watch.pings)
        assertEquals(listOf(Write(1, "первая версия", true)), watch.writes)
        gate.complete(Unit)
        runCurrent()
        assertNull(reader.state.value.busy)
        assertNull(reader.state.value.progress)
        val after = assertNotNull(reader.state.value.draft)
        assertEquals("следующая версия", after.text)
        assertFalse(after.markdown)
        assertTrue(after.dirty)
        assertEquals("первая версия", after.baseline)
        assertTrue(assertNotNull(after.original).markdown)
        reader.edit("первая версия", markdown = true)
        assertFalse(assertNotNull(reader.state.value.draft).dirty)
    }
}
