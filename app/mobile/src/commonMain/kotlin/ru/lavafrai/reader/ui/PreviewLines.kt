package ru.lavafrai.reader.ui

/** Offsets use the original UTF-16 indices, including CRLF and non-BMP characters. */
internal data class PreviewLine(val start: Int, val end: Int, val code: Boolean)

private const val PAGE_SIZE = 64
private const val LINE_LIMIT = 8192
private val fencePattern = Regex("""^[ \t]{0,3}(`{3,}|~{3,})""")

/** Sparse index for the lazy list. A large book can have millions of short lines. */
internal class PreviewLines(
    source: String,
    private val markdown: Boolean,
    checkActive: () -> Unit = {},
) {
    var source = source
        private set
    private val pages = mutableListOf<Cursor>()
    val size: Int

    init {
        var count = 0
        val cursor = Cursor()
        while (cursor.offset < source.length) {
            if (count % PAGE_SIZE == 0) {
                checkActive()
                pages.add(cursor.copy())
            }
            if (!cursor.next()) break
            count++
        }
        size = count
    }

    // The preview can only replace the single character inside a checkbox.
    // All line offsets and fence boundaries stay valid. Release the old text.
    fun checkboxChanged(offset: Int, updated: String) {
        require(updated.length == source.length && source[offset] in " xX" && updated[offset] in " xX")
        source = updated
    }

    operator fun get(index: Int): PreviewLine {
        require(index in 0 until size)
        val cursor = pages[index / PAGE_SIZE].copy()
        repeat(index % PAGE_SIZE + 1) { cursor.next() }
        return PreviewLine(cursor.start, cursor.end, cursor.fence.isNotEmpty())
    }

    private inner class Cursor(var offset: Int = 0, var fence: String = "") {
        var start = 0
        var end = 0

        fun copy() = Cursor(offset, fence)

        fun next(): Boolean {
            while (offset < source.length) {
                start = offset
                end = start
                // Limit a single text layout, without splitting surrogate pairs.
                val limit = minOf(source.length, start + LINE_LIMIT)
                while (end < limit && source[end] != '\n' && source[end] != '\r') end++
                if (end < source.length && source[end].isLowSurrogate() && source[end - 1].isHighSurrogate()) end--
                offset = end
                if (source.getOrNull(offset) == '\r') offset++
                if (source.getOrNull(offset) == '\n') offset++
                if (!markdown || end - start < 3 || source[start] !in " \t`~") return true
                val marker = fencePattern.find(source.substring(start, end))?.groupValues?.get(1) ?: return true
                when {
                    fence.isEmpty() -> fence = marker
                    marker.startsWith(fence) && source.substring(start, end).trim() == marker -> fence = ""
                    else -> return true
                }
            }
            return false
        }
    }
}

private val heading = Regex("""^(#{1,6})(?:[ \t]+|$)""")
private val bullet = Regex("""^([-*+]|\d{1,9}[.)])[ \t]+""")
private val task = Regex("""^\[([ xX])](?:[ \t]+|$)""")

internal class MarkdownPrefix(source: String) {
    private val trimmed = source.trimStart()
    val quote = trimmed.startsWith('>')
    private val body = if (quote) trimmed.removePrefix(">").trimStart().removePrefix(">").trimStart() else trimmed
    private val headingMatch = heading.find(body)
    private val listMatch = bullet.find(body)
    private val item = body.drop(listMatch?.value?.length ?: 0)
    val level = headingMatch?.groupValues?.get(1)?.length
    val marker = listMatch?.groupValues?.get(1)
    private val check = if (marker?.length == 1) task.find(item) else null
    val checkbox = if (check == null) null else source.length - item.length + 1
    val checked = check != null && check.groupValues[1] != " "
    val content = item.drop(check?.value?.length ?: headingMatch?.value?.length ?: 0)
}
