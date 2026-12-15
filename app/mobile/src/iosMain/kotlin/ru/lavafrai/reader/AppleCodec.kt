@file:OptIn(kotlinx.cinterop.ExperimentalForeignApi::class)

package ru.lavafrai.reader

import kotlinx.cinterop.*
import ru.lavafrai.reader.bridge.fmc_free
import ru.lavafrai.reader.bridge.fmc_invoke

internal object AppleCodec : Codec {
    override fun invoke(op: Int, bytes: ByteArray): ByteArray {
        // Rust only borrows the input. Pin it until fmc_invoke returns.
        val result = bytes.usePinned { pinned ->
            val input = if (bytes.isEmpty()) null else pinned.addressOf(0).reinterpret<UByteVar>()
            fmc_invoke(op, input, bytes.size.toUInt())
        } ?: throw IllegalArgumentException("Не удалось обработать данные Reader.")
        // The returned allocation has a 4-byte little-endian prefix and byte alignment.
        var length = 0u
        for (i in 0..3) length = length or (result[i].toUInt() shl (8 * i))
        try {
            check(length <= Int.MAX_VALUE.toUInt())
            return (result + 4)!!.reinterpret<ByteVar>().readBytes(length.toInt())
        } finally {
            fmc_free(result, length + 4u)
        }
    }
}
