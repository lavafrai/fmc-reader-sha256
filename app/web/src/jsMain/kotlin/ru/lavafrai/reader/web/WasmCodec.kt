package ru.lavafrai.reader.web

import kotlinx.coroutines.await
import ru.lavafrai.reader.Codec
import kotlin.js.Promise

internal val browser: dynamic = js("globalThis")

internal fun copyBytes(buffer: dynamic, offset: Int, size: Int): ByteArray =
    js("new Int8Array(buffer, offset, size).slice()").unsafeCast<ByteArray>()

internal class WasmCodec private constructor(private val wasm: dynamic) : Codec {
    companion object {
        suspend fun load(): WasmCodec {
            val response = browser.fetch("fmc_reader_bridge.wasm").unsafeCast<Promise<dynamic>>().await()
            check(response.ok == true) { "Не удалось загрузить модуль Reader." }
            val bytes = response.arrayBuffer().unsafeCast<Promise<dynamic>>().await()
            val module = browser.WebAssembly.instantiate(bytes).unsafeCast<Promise<dynamic>>().await()
            return WasmCodec(module.instance.exports)
        }
    }

    override fun invoke(op: Int, bytes: ByteArray): ByteArray {
        val input = wasm.fmc_alloc(bytes.size) as Int
        check(input != 0) { "Недостаточно памяти." }
        try {
            val buffer = wasm.memory.buffer
            js("new Int8Array(buffer, input, bytes.length)").set(bytes)
            val output = wasm.fmc_invoke(op, input, bytes.size) as Int
            check(output != 0) { "Reader не смог обработать данные." }
            // The allocator can grow Wasm memory and detach the previous buffer.
            val result = wasm.memory.buffer
            val size = js("new DataView(result).getUint32(output, true)") as Int
            return try {
                copyBytes(result, output + 4, size)
            } finally {
                wasm.fmc_free(output, size + 4)
            }
        } finally {
            wasm.fmc_free(input, bytes.size)
        }
    }
}
