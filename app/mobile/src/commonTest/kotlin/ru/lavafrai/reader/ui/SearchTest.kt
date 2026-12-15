package ru.lavafrai.reader.ui

import kotlin.test.Test
import kotlin.test.assertEquals

class SearchTest {
    @Test
    fun missingOrClearedQueryDoesNotKeepPreviousMatch() {
        val text = "Alpha Beta Alpha"
        assertEquals(6, SearchRequest("beta").findIn(text))
        assertEquals(-1, SearchRequest("BetaZ").findIn(text))
        assertEquals(-1, SearchRequest("").findIn(text))
    }

    @Test
    fun wrapsBothDirectionsUsingEditorOffsets() {
        val text = "Ёлка 🍃 ёлка"
        val last = text.lastIndexOf('ё')
        assertEquals(0, SearchRequest("ёлка").findIn(text))
        assertEquals(last, SearchRequest("ЁЛКА", 4).findIn(text))
        assertEquals(0, SearchRequest("ёлка", text.length).findIn(text))
        assertEquals(0, SearchRequest("ёлка", last - 1, forward = false).findIn(text))
        assertEquals(last, SearchRequest("ёлка", -1, forward = false).findIn(text))
    }
}
