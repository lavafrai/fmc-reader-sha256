package ru.lavafrai.reader.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog

internal val Day = lightColorScheme(
    surfaceContainerLow = Color(0xfff1f2ed), surface = Color.White, onSurface = Color(0xff202220),
    surfaceVariant = Color(0xffe6e8e2), onSurfaceVariant = Color(0xff5f635e), outlineVariant = Color(0xffdfe1da),
    primary = Color(0xff635196), primaryContainer = Color(0xffd5f86d), onPrimaryContainer = Color(0xff202a10),
    secondary = Color(0xff4c7561), secondaryContainer = Color(0xffdfedbf), onSecondaryContainer = Color(0xff273216),
    tertiary = Color(0xff7462a7), tertiaryContainer = Color(0xffe5e0fb), error = Color(0xffac3629),
)

internal val Night = darkColorScheme(
    surfaceContainerLow = Color(0xff17191a), surface = Color(0xff232527), onSurface = Color(0xfff5f5ee),
    surfaceVariant = Color(0xff313436), onSurfaceVariant = Color(0xffb6bbb9), outlineVariant = Color(0xff3a3e40),
    primary = Color(0xffc7bbff), primaryContainer = Day.primaryContainer, onPrimaryContainer = Day.onPrimaryContainer,
    secondary = Color(0xff57866a), secondaryContainer = Color(0xff3d4c25), onSecondaryContainer = Color(0xffe2f5af),
    tertiary = Color(0xff8e77cc), tertiaryContainer = Color(0xff413957), error = Color(0xffffada0),
)

internal val colors: ColorScheme
    @Composable get() = MaterialTheme.colorScheme

internal fun format(markdown: Boolean) = if (markdown) "Markdown" else "TXT"

internal fun sizeLabel(bytes: Int): String {
    if (bytes < 1024) return "$bytes Б"
    val megabytes = bytes >= 1024 * 1024
    val unit = if (megabytes) 1024 * 1024 else 1024
    val scale = if (megabytes) 100 else 10
    val rounded = (bytes.toLong() * scale + unit / 2) / unit
    val decimals = (rounded % scale).toString().padStart(if (megabytes) 2 else 1, '0').trimEnd('0')
    return buildString {
        append(rounded / scale)
        if (decimals.isNotEmpty()) append(",$decimals")
        append(if (megabytes) " МБ" else " КБ")
    }
}

internal fun fileName(title: String, markdown: Boolean): String {
    val safe = title.map { if (it in "/\\:*?\"<>|" || it.isISOControl()) '_' else it }
        .joinToString("").trim(' ', '.').ifBlank { "Документ" }
    return safe + if (markdown) ".md" else ".txt"
}

@Composable
internal fun MainAction(
    title: String,
    glyph: Glyph,
    modifier: Modifier = Modifier,
    action: () -> Unit,
) {
    Button(
        onClick = action,
        modifier = modifier.heightIn(min = 54.dp),
        colors = ButtonDefaults.buttonColors(colors.primaryContainer, colors.onPrimaryContainer),
        shape = if (glyph == Glyph.Plus) RoundedCornerShape(17.dp) else CircleShape,
        contentPadding = PaddingValues(horizontal = 24.dp, vertical = 10.dp),
    ) {
        Symbol(glyph)
        Spacer(Modifier.width(10.dp))
        Text(title, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
internal fun ReaderDialog(
    title: String,
    dismiss: () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    val largeText = LocalDensity.current.fontScale > 1.3f
    Dialog(onDismissRequest = dismiss) {
        Surface(shape = RoundedCornerShape(28.dp), color = colors.surface) {
            Column(
                Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(if (largeText) 16.dp else 24.dp),
                verticalArrangement = Arrangement.spacedBy(if (largeText) 8.dp else 14.dp),
            ) {
                var expandable by remember(title) { mutableStateOf(false) }
                var expanded by remember(title) { mutableStateOf(false) }
                Text(
                    title, Modifier.semantics { heading() }, fontSize = 23.sp,
                    lineHeight = 28.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-.5).sp,
                    maxLines = if (expanded) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis,
                    onTextLayout = { if (!expanded) expandable = it.hasVisualOverflow },
                )
                if (expandable) TextButton(onClick = { expanded = !expanded }) {
                    Text(if (expanded) "Свернуть" else "Развернуть")
                }
                content()
            }
        }
    }
}

@Composable
internal fun ColumnScope.Confirm(
    label: String,
    dismiss: () -> Unit,
    enabled: Boolean = true,
    destructive: Boolean = false,
    dismissLabel: String = "Отмена",
    action: () -> Unit,
) {
    FlowRow(
        Modifier.align(Alignment.End),
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
    ) {
        TextButton(onClick = dismiss) { Text(dismissLabel) }
        Button(
            onClick = action,
            enabled = enabled,
            colors = ButtonDefaults.buttonColors(if (destructive) colors.error else colors.onSurface, colors.surface),
        ) { Text(label) }
    }
}

@Composable
internal fun ActionRow(label: String, glyph: Glyph, destructive: Boolean = false, action: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(14.dp))
            .clickable(role = Role.Button, onClick = action).padding(horizontal = 8.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        val tint = if (destructive) colors.error else colors.onSurface
        if (LocalDensity.current.fontScale <= 1.6f) Symbol(glyph, color = tint)
        Text(label, color = tint, fontWeight = FontWeight.Medium, fontSize = 15.sp)
    }
}

@Composable
internal fun FormatPicker(markdown: Boolean, change: (Boolean) -> Unit) {
    val stacked = LocalDensity.current.fontScale > 1.25f
    FlowRow(
        Modifier.fillMaxWidth().selectableGroup()
            .background(colors.surfaceVariant, RoundedCornerShape(24.dp)).padding(4.dp),
        maxItemsInEachRow = if (stacked) 1 else 2,
    ) {
        listOf(false, true).forEach { md ->
            val selected = md == markdown
            Box(
                Modifier.weight(1f).clip(CircleShape)
                    .background(if (selected) colors.surface else Color.Transparent)
                    .selectable(selected, role = Role.RadioButton) { change(md) }
                    .heightIn(min = 48.dp).padding(4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(format(md), color = if (selected) colors.onSurface else colors.onSurfaceVariant, fontSize = 14.sp)
            }
        }
    }
}

@Composable
internal fun NameDialog(
    heading: String,
    initialName: String,
    dismiss: () -> Unit,
    formatChoice: Boolean? = null,
    taken: List<String> = emptyList(),
    submit: (String, Boolean) -> Unit,
) {
    var name by retain { mutableStateOf(initialName) }
    var markdown by retain { mutableStateOf(formatChoice == true) }
    val error = when {
        name.isBlank() -> "Введите название"
        name.any { it.isISOControl() } -> "Уберите управляющие символы"
        name.encodeToByteArray().size > 1024 -> "Для названия доступно 1024 байта UTF-8"
        else -> null
    }
    val duplicate = name.trim() in taken
    ReaderDialog(heading, dismiss) {
        OutlinedTextField(
            value = name, onValueChange = { name = it }, singleLine = true,
            modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(12.dp),
            label = { Text("Название") }, isError = error != null,
        )
        if (error != null) Text(error, color = colors.error, fontSize = 14.sp)
        if (formatChoice != null) FormatPicker(markdown) { markdown = it }
        if (duplicate) {
            Text("Такое название уже есть. Сохраним отдельным документом.", color = colors.onSurfaceVariant)
        }
        Confirm(if (duplicate) "Сохранить отдельно" else "Сохранить", dismiss, enabled = error == null) {
            submit(name, markdown)
        }
    }
}
