package ru.lavafrai.reader

import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull

private const val PING = 0x90a7
private const val MESSAGE = 0x90a5
private const val STATE = 0xb0a7
private const val ACK = 0xb0a5
private const val EVENT = 0xb0a6
private const val HEADER = 11

/** One outstanding SDK write. A GATT write response is not a loader acknowledgement. */
internal class SdkChannel(private val link: GattLink, private val codec: Codec) : ReaderPackets {
    private val events = ArrayDeque<ByteArray>()
    private var fragments = byteArrayOf()
    private var slot: Byte = -1
    private var key = byteArrayOf()
    private var valid = false

    suspend fun start() {
        delay(600)
        key = withTimeoutOrNull(12_000) {
            link.write(GattUuid.SHELL, "AT GETSECRET\r\n".encodeToByteArray())
            readSessionKey()
        } ?: throw LinkLost("Канал Reader не отвечает. Проверьте версию загрузчика.")
        val state = withTimeoutOrNull(8_000) {
            write(PING, byteArrayOf(0))
            waitFor(STATE)
        }
        if (state == null || state.size != 3 || state[0] != 0.toByte() ||
            state[1] == (-1).toByte() || state[2].toInt() and 1 == 0
        ) throw LinkLost("Откройте библиотеку Reader на часах и подключитесь снова.")
        slot = state[1]
        valid = true
    }

    private suspend fun readSessionKey(): ByteArray {
        var response = byteArrayOf()
        while (response.size < 128) {
            val part = link.receive()
            if (part.uuid != GattUuid.SHELL_NOTIFY) continue
            response += part.bytes
            val line = response.decodeToString().trim()
            if (!line.endsWith(",OK")) continue
            if (!line.startsWith("GETSECRET:")) break
            val hex = line.removePrefix("GETSECRET:").removeSuffix(",OK")
            if (hex.length != 32 || !hex.all { it.digitToIntOrNull(16) != null }) break
            return hex.hexToByteArray()
        }
        throw LinkLost("Некорректный ответ канала часов.")
    }

    private suspend fun write(command: Int, payload: ByteArray) {
        val frame = codec.invoke(2, key + command.toByte() + (command ushr 8).toByte() + payload)
        link.write(GattUuid.COMMAND, frame)
    }

    override suspend fun send(packet: ByteArray) {
        if (!valid) throw LinkLost("Подключитесь к часам заново.")
        // Never allow a late, unnumbered ACK to be consumed by another command.
        valid = false
        var backoff = 25L
        val accepted = withTimeoutOrNull(30_000) {
            var sent = false
            while (!sent) {
                val ack = withTimeoutOrNull(8_000) {
                    write(MESSAGE, byteArrayOf(slot) + packet)
                    waitFor(ACK)
                } ?: throw LinkLost("Часы не подтвердили получение пакета.")
                when (ack.firstOrNull()?.toInt()) {
                    0 -> sent = true
                    8, 9 -> {
                        delay(backoff)
                        backoff = (2 * backoff).coerceAtMost(500)
                    }
                    7 -> throw LinkLost("Откройте Reader на часах.")
                    else -> throw LinkLost("Часы отклонили пакет.")
                }
            }
        }
        if (accepted == null) throw LinkLost("Reader на часах не принимает данные.")
        valid = true
    }

    override suspend fun receive(timeoutMillis: Long): ByteArray? {
        events.removeFirstOrNull()?.let { return it }
        return withTimeoutOrNull(timeoutMillis) {
            var message: ByteArray? = null
            while (message == null) {
                message = withTimeoutOrNull(250) { waitFor(EVENT) }
                if (message == null) write(PING, byteArrayOf(0))
            }
            message
        }
    }

    private suspend fun waitFor(expected: Int): ByteArray {
        while (true) {
            val frame = nextFrame()
            if (frame == null) {
                val notification = link.receive()
                if (notification.uuid == GattUuid.NOTIFY) fragments += notification.bytes
                continue
            }
            val decoded = codec.invoke(3, key + frame)
            if (decoded.size < 2) continue
            val command = decoded.unsigned(0) or (decoded.unsigned(1) shl 8)
            if (command == EVENT) {
                if (decoded.size < 5 || decoded[3] != slot) continue
                val event = decoded.copyOfRange(4, decoded.size)
                if (expected == EVENT) return event
                if (events.size >= 64) throw LinkLost("Очередь сообщений часов переполнена.")
                events.addLast(event)
            } else if (command == expected) {
                return decoded.copyOfRange(2, decoded.size)
            }
        }
    }

    // Nothing X shares the stream. Lengths are big endian in the SDK header.
    private fun nextFrame(): ByteArray? {
        while (true) {
            val start = fragments.indexOf(0xf5.toByte())
            if (start < 0) {
                fragments = byteArrayOf()
                return null
            }
            if (start > 0) fragments = fragments.copyOfRange(start, fragments.size)
            if (fragments.size < HEADER) return null
            var length = fragments.wordBe(1)
            if (fragments.wordBe(3) == 0xffff && fragments.wordBe(9) == 0x48) length -= 4
            if (length !in 0..4096) {
                fragments = fragments.copyOfRange(1, fragments.size)
                continue
            }
            val end = HEADER + length
            if (fragments.size < end) return null
            val frame = fragments.copyOf(end)
            fragments = fragments.copyOfRange(end, fragments.size)
            return frame
        }
    }

    fun clear() {
        valid = false
        key.fill(0)
        events.clear()
        fragments = byteArrayOf()
    }

    private fun ByteArray.unsigned(index: Int) = this[index].toInt() and 255
    private fun ByteArray.wordBe(index: Int) = (unsigned(index) shl 8) or unsigned(index + 1)
}
