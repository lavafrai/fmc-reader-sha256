package ru.lavafrai.reader

import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.test.runTest
import kotlin.test.*

private val testKey = ByteArray(16) { it.toByte() }

private fun frame(command: Int, payload: ByteArray) =
    NativeBridge.invoke(2, testKey + command.toByte() + (command ushr 8).toByte() + payload)

private class FakeGatt : GattLink {
    override val id = "test"
    override val name = "Test watch"
    private val notifications = Channel<Notification>(Channel.UNLIMITED)
    val writes = mutableListOf<Notification>()

    fun notify(bytes: ByteArray, uuid: String = GattUuid.NOTIFY) {
        notifications.trySend(Notification(uuid, bytes)).getOrThrow()
    }

    override suspend fun write(uuid: String, bytes: ByteArray) {
        writes += Notification(uuid, bytes.copyOf())
    }

    override suspend fun receive() = notifications.receive()

    override fun close() {
        notifications.close()
    }

    suspend fun open(slot: Byte = 3): SdkChannel {
        notify("GETSEC".encodeToByteArray(), GattUuid.SHELL_NOTIFY)
        notify(byteArrayOf(1), GattUuid.DATA)
        notify("RET:${testKey.toHexString()},OK\r\n".encodeToByteArray(), GattUuid.SHELL_NOTIFY)
        val state = frame(0xb0a7, byteArrayOf(0, slot, 1))
        notify(state.copyOfRange(0, 7))
        notify(state.copyOfRange(7, state.size))
        val sdk = SdkChannel(this, NativeBridge)
        sdk.start()
        assertEquals(listOf(GattUuid.SHELL, GattUuid.COMMAND), writes.map { it.uuid })
        assertEquals("AT GETSECRET\r\n", writes[0].bytes.decodeToString())
        // Independent CLI fixture for SDK PING with the same test key.
        val ping = "f50010ffff0001000190a7d7a03ccf08ff2d1d1569f9684f3d6223".hexToByteArray()
        assertContentEquals(ping, writes[1].bytes)
        writes.clear()
        return sdk
    }
}

class SdkChannelTest {
    @Test
    fun reassemblesEventBeforeAckAndSkipsUnrelatedTraffic() = runTest {
        val link = FakeGatt()
        val sdk = link.open()
        val request = "5204010004030201000000000001".hexToByteArray()
        val response = "5204810104030201000000000001".hexToByteArray()
        val event = frame(0xb0a6, byteArrayOf(0, 3) + response)
        val otherSlot = frame(0xb0a6, byteArrayOf(0, 4, 1))
        val corrupt = event.copyOf().apply { this[lastIndex] = (last() + 1).toByte() }
        val ack = frame(0xb0a5, byteArrayOf(0))
        link.notify(byteArrayOf(42) + otherSlot + corrupt + event.copyOf(1))
        link.notify(event.copyOfRange(1, 21))
        link.notify(event.copyOfRange(21, event.size) + ack.copyOf(10))
        link.notify(ack.copyOfRange(10, ack.size))
        sdk.send(request)
        assertEquals(GattUuid.COMMAND, link.writes.single().uuid)
        assertContentEquals(frame(0x90a5, byteArrayOf(3) + request), link.writes.single().bytes)
        assertContentEquals(response, sdk.receive(100))
        assertNull(sdk.receive(100))
    }

    @Test
    fun retriesOnlyAfterExplicitBackpressure() = runTest {
        val link = FakeGatt()
        val sdk = link.open()
        for (code in listOf(8, 9, 0)) link.notify(frame(0xb0a5, byteArrayOf(code.toByte())))
        val packet = ByteArray(128) { it.toByte() }
        sdk.send(packet)
        assertEquals(3, link.writes.size)
        val expected = frame(0x90a5, byteArrayOf(3) + packet)
        for (write in link.writes) assertContentEquals(expected, write.bytes)
    }

    @Test
    fun missingAckInvalidatesChannelEvenIfAckArrivesLate() = runTest {
        val link = FakeGatt()
        val sdk = link.open()
        assertFailsWith<LinkLost> { sdk.send(byteArrayOf(1)) }
        link.notify(frame(0xb0a5, byteArrayOf(0)))
        assertFailsWith<LinkLost> { sdk.send(byteArrayOf(2)) }
        assertEquals(1, link.writes.size)
    }

    @Test
    fun rejectsMalformedHandshakeAndUnavailableSlot() = runTest {
        val link = FakeGatt()
        link.notify("GETSECRET:00,OK".encodeToByteArray(), GattUuid.SHELL_NOTIFY)
        assertFailsWith<LinkLost> { SdkChannel(link, NativeBridge).start() }
        assertEquals(GattUuid.SHELL, link.writes.single().uuid)
        assertFailsWith<LinkLost> { FakeGatt().open(slot = -1) }
    }
}
