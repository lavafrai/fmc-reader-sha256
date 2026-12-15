package ru.lavafrai.reader.protocol

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import ru.lavafrai.reader.Codec
import ru.lavafrai.reader.EditsIssue
import ru.lavafrai.reader.LinkLost
import ru.lavafrai.reader.ReaderPackets
import kotlin.test.*

class WireTest {
    private val session = 0x01020304

    @Test
    fun rustVectorsAndLittleEndianWords() {
        // crates/document-sync/tests/fixtures/sync-vectors.txt
        val hello = frames(Op.HELLO.code, session, 0, byteArrayOf()).single()
        assertEquals("5204010004030201000000000001", hello.toHexString())
        val info = Assembly(Op.INFO, session, 1)
        val reply = info.accept("520482000403020101000000000100000000100000000004000000000100e6070000".hexToByteArray())
        val (status, data) = assertNotNull(reply)
        assertEquals(0, status)
        assertEquals(listOf(0, 16, 1024, 65536, 2022), List(5) { data.word(it * 4) })
        assertEquals(-1234567, (-1234567).le().word(0))
    }

    @Test
    fun allLengthsWithDuplicatesInReverseOrder() {
        for (size in 0..BATCH) {
            val data = ByteArray(size) { it.toByte() }
            val packets = frames(0x86, session, 1, data)
            val response = Assembly(Op.READ, session, 1)
            for (i in packets.lastIndex downTo 1) {
                assertTrue(packets[i].size in 15..128)
                assertNull(response.accept(packets[i]))
                assertNull(response.accept(packets[i]))
            }
            assertContentEquals(data, response.accept(packets.first())?.second)
        }
        assertFailsWith<IllegalArgumentException> { frames(1, 1, 1, ByteArray(BATCH + 1)) }
    }

    @Test
    fun ignoresUnrelatedPacketsAndRejectsChangedDuplicates() {
        val response = Assembly(Op.READ, session, 5)
        val packets = frames(0x86, session, 5, ByteArray(250))
        assertNull(response.accept(packets.first().copyOf(127)))
        for (at in listOf(0, 2, 4, 8, 13)) {
            assertNull(response.accept(packets.first().copyOf().apply { this[at] = 0 }))
        }
        assertNull(response.accept(packets.last()))
        assertFailsWith<LinkLost> {
            response.accept(packets.last().copyOf().apply { this[lastIndex] = 1 })
        }
        assertFailsWith<LinkLost> { response.accept(packets.last().dropLast(1).toByteArray()) }
        assertFailsWith<LinkLost> { response.accept(packets.first().copyOf().apply { this[1] = 3 }) }
    }

    @Test
    fun retryUsesTheSameSequenceAndKeepsPartialReply() = runTest {
        val response = frames(0x86, session, 1, ByteArray(200) { it.toByte() })
        val sent = mutableListOf<ByteArray>()
        val link = object : ReaderPackets {
            val replies = ArrayDeque<ByteArray>()
            override suspend fun send(packet: ByteArray) {
                sent += packet
                replies += when (sent.size) {
                    1 -> frames(0x81, session, 0, byteArrayOf()).single()
                    2 -> response.last()
                    else -> response.first()
                }
            }

            override suspend fun receive(timeoutMillis: Long) = replies.removeFirstOrNull()
        }
        val wire = Wire(link, session)
        wire.open { fail() }
        assertContentEquals(ByteArray(200) { it.toByte() }, wire.call(Op.READ, byteArrayOf(42)))
        assertContentEquals(sent[1], sent[2])
    }

    @Test
    @OptIn(ExperimentalCoroutinesApi::class)
    fun cancellationBoundsOutstandingReplyAndSkipsRetries() = runTest {
        suspend fun checkCancellation(op: Op, earlyTimeout: Boolean = false) {
            val waiting = CompletableDeferred<Unit>()
            val sent = mutableListOf<Int>()
            val link = object : ReaderPackets {
                override suspend fun send(packet: ByteArray) {
                    sent += packet.byte(2)
                }

                override suspend fun receive(timeoutMillis: Long): ByteArray? {
                    if (sent.last() == Op.HELLO.code) return frames(0x81, session, 0, byteArrayOf()).single()
                    waiting.complete(Unit)
                    delay(if (earlyTimeout) 1L else timeoutMillis)
                    return null
                }
            }
            val wire = Wire(link, session)
            wire.open { fail() }
            var failure: Throwable? = null
            val request = launch { failure = runCatching { wire.call(op) }.exceptionOrNull() }
            waiting.await()
            val started = testScheduler.currentTime
            request.cancelAndJoin()
            assertIs<LinkLost>(failure)
            assertEquals(if (earlyTimeout) 1L else 2_000L, testScheduler.currentTime - started)
            assertFailsWith<LinkLost> { wire.call(Op.INFO) }
            assertEquals(listOf(Op.HELLO.code, op.code), sent)
        }
        checkCancellation(Op.READ)
        checkCancellation(Op.GC)
        checkCancellation(Op.BEGIN)
        checkCancellation(Op.BEGIN, earlyTimeout = true)
    }

    @Test
    @OptIn(ExperimentalCoroutinesApi::class)
    fun metadataWritesHaveOneDeadlineAcrossSendsAndRetries() = runTest {
        for (op in listOf(Op.RENAME, Op.SET_FORMAT, Op.DELETE)) {
            var hello = true
            val link = object : ReaderPackets {
                override suspend fun send(packet: ByteArray) {
                    hello = packet.byte(2) == Op.HELLO.code
                    if (!hello) delay(1_000)
                }
                override suspend fun receive(timeoutMillis: Long): ByteArray? {
                    if (hello) return frames(0x81, session, 0, byteArrayOf()).single()
                    delay(timeoutMillis)
                    return null
                }
            }
            val wire = Wire(link, session)
            wire.open { fail() }
            val start = testScheduler.currentTime
            val lost = assertFailsWith<LinkLost> { wire.call(op) }
            assertContains(lost.message.orEmpty(), "Результат изменения неизвестен")
            assertEquals(15_000L, testScheduler.currentTime - start)
            assertFailsWith<LinkLost> { wire.call(Op.INFO) }
        }
    }

    @Test
    fun closeChecksTheReaderReplyNotJustTheSdkAck() = runTest {
        val sent = mutableListOf<ByteArray>()
        val link = object : ReaderPackets {
            override suspend fun send(packet: ByteArray) {
                sent += packet
            }

            override suspend fun receive(timeoutMillis: Long): ByteArray {
                val request = sent.last()
                return if (request.byte(2) == Op.HELLO.code) {
                    frames(0x81, session, 0, byteArrayOf(), 1).single()
                } else frames(0x8f, session, 1, byteArrayOf(), 4).single()
            }
        }
        val wire = Wire(link, session)
        val pending = CompletableDeferred<Unit>()
        val approval = launch { wire.open { pending.complete(Unit) } }
        pending.await()
        approval.cancelAndJoin()
        assertFailsWith<LinkLost> { wire.close() }
        assertContentEquals(frames(Op.CLOSE.code, session, 1, byteArrayOf()).single(), sent.last())
    }

    @Test
    fun damagedRecoveryRecordNeverSuppliesATransactionId() {
        for (value in listOf(null, "bad", "z".repeat(88), "0".repeat(88))) {
            assertNull(UploadJournal(value).pending)
        }
    }

    @Test
    fun approvalExpiresWithoutOpeningAnotherSession() = runTest {
        val codes = mutableListOf<String>()
        val link = object : ReaderPackets {
            override suspend fun send(packet: ByteArray) = assertEquals(0, packet.word(8))
            override suspend fun receive(timeoutMillis: Long) = frames(0x81, 33, 0, byteArrayOf(), 1).single()
        }
        val wire = Wire(link, 33)
        assertFailsWith<LinkLost> { wire.open { codes += it } }
        assertEquals(listOf("000033"), codes)
        assertFailsWith<LinkLost> { wire.call(Op.INFO) }
    }

    @Test
    fun unsafeSnapshotsAndNamesCannotBeSent() {
        val client = WatchClient(object : ReaderPackets {
            override suspend fun send(packet: ByteArray) = fail()
            override suspend fun receive(timeoutMillis: Long): ByteArray? = fail()
        }, Codec { _, _ -> fail() }, session)
        for (state in 2..3) {
            val data = ByteArray(110).apply { this[0] = 1; this[36] = state.toByte() }
            val damaged = client.metadata(data)
            assertEquals(if (state == 2) EditsIssue.DAMAGED else EditsIssue.UNAVAILABLE, damaged.editsIssue)
            assertFalse(damaged.editsAvailable)
            assertFailsWith<IllegalStateException> { damaged.snapshot() }
        }
        for (name in listOf("", " ", "bad\nname", "я".repeat(513))) {
            assertFailsWith<IllegalArgumentException> { name.titleBytes() }
        }
        assertEquals(1024, "я".repeat(512).titleBytes().size)
    }
}
