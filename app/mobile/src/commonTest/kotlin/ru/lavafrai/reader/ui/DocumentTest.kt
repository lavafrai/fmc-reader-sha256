package ru.lavafrai.reader.ui

import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.buildAnnotatedString
import kotlin.test.*

class DocumentTest {
    @Test
    fun togglingTasksReusesAllPreviewPages() {
        val source = "- [ ] Пункт\r\n" + "~~~\n" + "пример\n".repeat(150) + "~~~\n- [ ] Конец"
        var pages = 0
        val rows = PreviewLines(source, true) { pages++ }
        val before = List(rows.size) { rows[it] }
        for (index in listOf(0, rows.size - 1)) {
            val at = rows[index].start + 3
            rows.checkboxChanged(at, rows.source.replaceRange(at, at + 1, "x"))
            assertEquals('x', rows.source[at])
        }
        assertEquals(3, pages)
        assertEquals(before, List(rows.size) { rows[it] })
        assertFailsWith<IllegalArgumentException> { rows.checkboxChanged(3, source + "\n") }
    }

    @Test
    fun indexingCanStopBetweenPages() {
        var pages = 0
        assertFailsWith<kotlin.coroutines.cancellation.CancellationException> {
            PreviewLines("строка\n".repeat(1000), true) {
                if (++pages == 2) throw kotlin.coroutines.cancellation.CancellationException("Left preview")
            }
        }
        assertEquals(2, pages)
    }

    @Test
    fun checkboxesUseExactSourceOffsets() {
        val source = "🌲 Лес\r\n\r\n>   - [X] Тропинка\r+ [ ] Привал\n"
        val rows = PreviewLines(source, true)
        assertEquals(4, rows.size)
        val checked = rows[2]
        val task = MarkdownPrefix(source.substring(checked.start, checked.end))
        assertTrue(task.quote)
        assertTrue(task.checked)
        assertEquals("Тропинка", task.content)
        val marker = checked.start + assertNotNull(task.checkbox)
        assertEquals("🌲 Лес\r\n\r\n>   - [ ] Тропинка\r+ [ ] Привал\n", source.replaceRange(marker, marker + 1, " "))
        assertFalse(MarkdownPrefix("+ [ ] Привал").checked)
        assertNull(MarkdownPrefix("1. [x] Список").checkbox)
        assertNull(MarkdownPrefix("- [ ]без пробела").checkbox)
    }

    @Test
    fun fencedTasksAreLiteralAcrossIndexPages() {
        val code = "- [x] пример\n".repeat(130)
        val source = "## Задачи\n~~~text\n$code~~~\n* [ ] Пункт"
        val rows = PreviewLines(source, true)
        assertEquals(132, rows.size)
        assertTrue(rows[128].code)
        assertTrue(rows[1].code)
        assertFalse(rows[131].code)
        assertEquals("* [ ] Пункт", source.substring(rows[131].start, rows[131].end))
        val plain = PreviewLines(source, false)
        assertEquals(134, plain.size)
        assertFalse(plain[128].code)
        assertEquals("~~~text", source.substring(plain[1].start, plain[1].end))
    }

    @Test
    fun longLinesStayValidUnicode() {
        val source = "я".repeat(8191) + "📖" + "а".repeat(9000)
        val rows = PreviewLines(source, false)
        assertEquals(3, rows.size)
        val parts = List(rows.size) { source.substring(rows[it].start, rows[it].end) }
        parts.forEach { it.encodeToByteArray(throwOnInvalidSequence = true) }
        assertEquals(source, parts.joinToString(""))
    }

    @Test
    fun inlineSpansAreLocalAndImagesNeverFetch() {
        val source = "**жирный** *курсив* ~~нет~~ ==цвет== <ins>низ</ins> `**код**` " +
            "[сайт](https://example.org) ![лес](forest.png)"
        val rich = buildAnnotatedString { inlineText(source, Day, 0) { fail("Unexpected navigation") } }
        assertEquals("жирный курсив нет цвет низ **код** сайт лес", rich.text)
        val onlyLink = rich.getLinkAnnotations(0, rich.length).single().item
        assertEquals("https://example.org", assertIs<LinkAnnotation.Clickable>(onlyLink).tag)
    }

    @Test
    fun exportedNamesAndSizes() {
        assertEquals("Путь_туда_обратно.md", fileName("Путь/туда\\обратно", true))
        assertEquals("Документ.txt", fileName("..", false))
        assertEquals("258 Б", sizeLabel(258))
        assertEquals("1,1 КБ", sizeLabel(1126))
        assertEquals("5,07 МБ", sizeLabel(5316280))
    }
}
