package ru.lavafrai.reader.protocol

import kotlinx.coroutines.*
import ru.lavafrai.reader.Conflict
import ru.lavafrai.reader.LinkLost
import ru.lavafrai.reader.ReaderPackets
import kotlin.time.TimeSource

internal const val BATCH = 2022
private const val HEADER = 14
private const val PAYLOAD = 128 - HEADER
private const val VERSION = 4
private const val PENDING = 1
private const val DRAIN_MS = 2_000L
private const val METADATA_WRITE_MS = 15_000L

internal enum class Op(val code: Int, val slow: Boolean = false) {
    HELLO(1), INFO(2), LIST(3), META(4), READ(6),
    BEGIN(7, true), OFFER(8), WRITE(9), COMMIT(10, true), ABORT(11, true),
    RENAME(12), DELETE(13), GC(14, true), CLOSE(15),
    READ_OVERLAY(16), SET_FORMAT(17), WRITE_LZ4(18), TX_STATUS(19), RESUME(20, true),
}

internal fun ByteArray.byte(at: Int) = this[at].toInt() and 0xff

internal fun ByteArray.word(at: Int) =
    byte(at) or (byte(at + 1) shl 8) or (byte(at + 2) shl 16) or (byte(at + 3) shl 24)

internal fun Int.le() = ByteArray(4) { (this ushr (8 * it)).toByte() }
internal fun Boolean.flag(): Byte = if (this) 1 else 0

internal fun validate(ok: Boolean) {
    if (!ok) throw LinkLost("Некорректный ответ Reader. Подключитесь заново.")
}

internal fun frames(op: Int, session: Int, seq: Int, data: ByteArray, status: Int = 0): List<ByteArray> {
    require(data.size <= BATCH)
    val count = maxOf(1, (data.size + PAYLOAD - 1) / PAYLOAD)
    val header = byteArrayOf(0x52, VERSION.toByte(), op.toByte(), status.toByte()) + session.le() + seq.le()
    return List(count) { part ->
        val start = part * PAYLOAD
        header + byteArrayOf(part.toByte(), count.toByte()) +
            data.copyOfRange(start, minOf(start + PAYLOAD, data.size))
    }
}

// One command may span several attempts. Duplicates must agree, even on the final fragment's size.
internal class Assembly(private val op: Op, private val session: Int, private val seq: Int) {
    private var count = 0
    private var status = 0
    private var received = 0
    private val parts = arrayOfNulls<ByteArray>((BATCH + PAYLOAD - 1) / PAYLOAD)

    fun accept(packet: ByteArray): Pair<Int, ByteArray>? {
        if (packet.size !in HEADER..128 || packet.byte(0) != 0x52 ||
            packet.byte(2) != (op.code or 0x80) || packet.word(4) != session || packet.word(8) != seq
        ) return null
        if (packet.byte(1) != VERSION) incompatible()
        val index = packet.byte(12)
        val total = packet.byte(13)
        val size = packet.size - HEADER
        if (index >= total || total > parts.size || index * PAYLOAD + size > BATCH ||
            (index + 1 < total && size != PAYLOAD) || (total > 1 && size == 0)
        ) return null
        if (count != 0) validate(count == total && status == packet.byte(3))
        count = total
        status = packet.byte(3)
        val data = packet.copyOfRange(HEADER, packet.size)
        val prior = parts[index]
        if (prior != null) {
            validate(prior.contentEquals(data))
            return null
        }
        parts[index] = data
        if (++received < total) return null
        val reply = ByteArray((total - 1) * PAYLOAD + parts[total - 1]!!.size)
        for (i in 0 until total) parts[i]!!.copyInto(reply, i * PAYLOAD)
        return status to reply
    }
}

private fun incompatible(): Nothing =
    throw LinkLost("Версии протокола не совпадают. Обновите Reader на часах и приложение.")

private fun checkStatus(code: Int, opening: Boolean = false) {
    when (code) {
        0 -> return
        2 -> throw LinkLost(if (opening) "Часы отклонили подключение." else "Сеанс завершён на часах.")
        3 -> incompatible()
        4 -> throw LinkLost("Нарушена последовательность обмена. Подключитесь заново.")
        5 -> error("Не удалось прочитать или записать данные на часах.")
        6 -> error("На часах не хватает места или библиотека заполнена.")
        7 -> error("Часы обнаружили повреждённые данные.")
        8 -> error("Часы отклонили запрос. Проверьте документ.")
        9 -> throw Conflict("Документ или его часть недоступны на часах.")
        10 -> throw Conflict("На часах другая версия документа.")
        11 -> if (opening) {
            error("Reader занят. Завершите предыдущий сеанс на часах и подключитесь снова.")
        } else error("Reader занят. Завершите прерванную запись с исходного устройства.")
        else -> throw LinkLost("Неизвестный ответ Reader ($code).")
    }
}

internal class Wire(private val packets: ReaderPackets, private val session: Int) {
    private var seq = 0
    private var active = false

    suspend fun open(onCode: (String) -> Unit) {
        require(session > 0 && !active && seq == 0)
        var shown = false
        withTimeoutOrNull(60_000L) {
            while (!active) {
                val (status, data) = command(Op.HELLO, byteArrayOf())
                validate(data.isEmpty())
                if (status != PENDING) {
                    checkStatus(status, opening = true)
                    active = true
                } else {
                    if (!shown) onCode((session % 1_000_000).toString().padStart(6, '0'))
                    shown = true
                    delay(500)
                }
            }
        } ?: throw LinkLost("Время подтверждения истекло. Подключитесь заново.")
    }

    suspend fun call(op: Op, body: ByteArray = byteArrayOf()): ByteArray {
        currentCoroutineContext().ensureActive()
        if (!active || seq == Int.MAX_VALUE - 1) throw LinkLost("Подключитесь к часам заново.")
        seq++
        val (status, data) = try {
            command(op, body)
        } catch (e: Exception) {
            // We cannot know whether the watch consumed this sequence number.
            active = false
            throw e
        }
        checkStatus(status)
        currentCoroutineContext().ensureActive()
        return data
    }

    suspend fun close() {
        active = false
        endSession(session, seq + 1)
    }

    suspend fun closePrevious(previousSession: Int) {
        require(previousSession > 0 && seq == 0 && !active)
        endSession(previousSession, Int.MAX_VALUE)
    }

    private suspend fun endSession(id: Int, number: Int) {
        withContext(NonCancellable) {
            val (status, data) = withTimeoutOrNull(DRAIN_MS) {
                exchange(Op.CLOSE, byteArrayOf(), currentCoroutineContext().job, id, number)
            } ?: throw LinkLost("Часы не подтвердили завершение сеанса. Проверьте подключение на часах.")
            validate(data.isEmpty())
            // A stale ID is denied when the session already expired or belongs to someone else.
            if (status != 2) checkStatus(status)
        }
    }

    // The unnumbered SDK ACK and the complete Reader reply belong to one command.
    // Allow a cancelled caller to drain that command, but never start another retry.
    private suspend fun command(op: Op, body: ByteArray): Pair<Int, ByteArray> {
        val caller = currentCoroutineContext().job
        return withContext(NonCancellable) {
            supervisorScope {
                val reply = async(start = CoroutineStart.UNDISPATCHED) {
                    request(op, body, caller)
                }
                try {
                    withContext(caller) { reply.await() }
                } catch (_: CancellationException) {
                    withTimeoutOrNull(DRAIN_MS) { reply.await() } ?: run {
                        reply.cancel()
                        throw LinkLost("Часы не ответили при отмене. Подключитесь снова и проверьте результат.")
                    }
                }
            }
        }
    }

    private suspend fun request(op: Op, body: ByteArray, caller: Job): Pair<Int, ByteArray> = when (op) {
        Op.INFO -> withTimeoutOrNull(5_000) { exchange(op, body, caller) }
            ?: throw LinkLost("Reader не отвечает. Откройте библиотеку на часах.")
        Op.RENAME, Op.DELETE, Op.SET_FORMAT -> {
            // One deadline for all fragments, SDK acknowledgements and retries.
            // Reconnection will fetch the authoritative catalog.
            val result = try {
                withTimeoutOrNull(METADATA_WRITE_MS) { exchange(op, body, caller) }
            } catch (_: LinkLost) {
                null
            }
            result ?: throw LinkLost("Результат изменения неизвестен. Подключитесь снова и проверьте библиотеку.")
        }
        else -> exchange(op, body, caller)
    }

    private suspend fun exchange(
        op: Op,
        body: ByteArray,
        caller: Job,
        id: Int = session,
        number: Int = seq,
    ): Pair<Int, ByteArray> {
        val request = frames(op.code, id, number, body)
        val response = Assembly(op, id, number)
        val waits = when {
            op == Op.CLOSE -> listOf(2L)
            op == Op.HELLO -> listOf(2L, 2L, 2L)
            op == Op.INFO -> listOf(2L, 2L)
            op.slow -> listOf(60L, 90L, 180L)
            else -> listOf(8L, 8L, 8L)
        }
        try {
            for (seconds in waits) {
                if (!caller.isActive) throw LinkLost("Не удалось подтвердить отмену. Подключитесь снова.")
                for (frame in request) {
                    currentCoroutineContext().ensureActive()
                    packets.send(frame)
                }
                val start = TimeSource.Monotonic.markNow()
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val left = seconds * 1000 - start.elapsedNow().inWholeMilliseconds
                    if (left <= 0) break
                    val packet = packets.receive(left) ?: break
                    response.accept(packet)?.let { return it }
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: LinkLost) {
            throw e
        } catch (e: Exception) {
            throw LinkLost(e.message ?: "Потеряна связь с часами.")
        }
        throw LinkLost("Reader не отвечает. Откройте библиотеку на часах и подключитесь заново.")
    }
}
