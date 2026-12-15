package ru.lavafrai.reader

// Some web decoders strip a leading signature. Preserve the document byte-for-byte.
internal fun ByteArray.utf8(): String {
    var start = 0
    while (start + 3 <= size && this[start] == 0xef.toByte() &&
        this[start + 1] == 0xbb.toByte() && this[start + 2] == 0xbf.toByte()
    ) start += 3
    val text = decodeToString(startIndex = start, throwOnInvalidSequence = true)
    return if (start == 0) text else "\uFEFF".repeat(start / 3) + text
}
