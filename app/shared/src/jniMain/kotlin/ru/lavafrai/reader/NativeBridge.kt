package ru.lavafrai.reader

object NativeBridge : Codec {
    init {
        System.loadLibrary("fmc_reader_bridge")
    }

    external override fun invoke(op: Int, bytes: ByteArray): ByteArray
}
