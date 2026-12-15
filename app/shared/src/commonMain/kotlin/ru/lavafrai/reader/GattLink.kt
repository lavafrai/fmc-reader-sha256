package ru.lavafrai.reader

object GattUuid {
    const val COMMAND = "0000fff2-0000-1000-8000-00805f9b34fb"
    const val NOTIFY = "0000fff1-0000-1000-8000-00805f9b34fb"
    const val SHELL = "77d4ff01-2fe2-2334-0d35-9ccd078f529c"
    const val SHELL_NOTIFY = "77d4ff02-2fe2-2334-0d35-9ccd078f529c"
    const val DATA = "02f00000-0000-0000-0000-00000000ffe2"
}

class LinkLost(message: String) : Exception(message)

class Notification(val uuid: String, val bytes: ByteArray)

/** A single subscribed device. All writes are serialized by the session owner. */
interface GattLink {
    val id: String
    val name: String
    suspend fun write(uuid: String, bytes: ByteArray)
    suspend fun receive(): Notification
    fun close()
}
