package ru.lavafrai.reader.android

import android.Manifest
import android.app.Application
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.OpenableColumns
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.ByteArrayOutputStream
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.lavafrai.reader.LinkLost
import ru.lavafrai.reader.NativeBridge
import ru.lavafrai.reader.ReaderController
import ru.lavafrai.reader.Recovery
import ru.lavafrai.reader.protocol.UploadJournal

/** Keep drafts, in-flight prompts and export text across rotation, only in RAM. */
internal class ReaderModel(private val app: Application) : AndroidViewModel(app) {
    class Permission(val name: String) {
        val result = CompletableDeferred<Boolean>()
        var launched = false
    }

    class WatchChoice(val labels: List<String>) {
        val result = CompletableDeferred<Int>()
    }

    class Export(val name: String, val text: String, val onWritten: () -> Unit) {
        var launched = false
    }

    var permission by mutableStateOf<Permission?>(null)
        private set
    var watches by mutableStateOf<WatchChoice?>(null)
        private set
    var export by mutableStateOf<Export?>(null)
        private set

    private val recovery = Recovery { device, prior ->
        if (prior != null) return@Recovery prior
        val settings = app.getSharedPreferences("reader.uploads", 0)
        UploadJournal(settings.getString(device, null)) { value ->
            settings.edit { putString(device, value) }
        }
    }

    val controller = ReaderController(viewModelScope, NativeBridge, recovery) {
        request(Manifest.permission.BLUETOOTH_CONNECT)
        openAndroidGatt(app, requestScan = { request(Manifest.permission.BLUETOOTH_SCAN) }) { labels ->
            val choice = WatchChoice(labels)
            watches = choice
            try {
                choice.result.await()
            } finally {
                watches = null
            }
        }
    }

    private suspend fun request(name: String) {
        if (app.checkSelfPermission(name) == PackageManager.PERMISSION_GRANTED) return
        val prompt = Permission(name)
        permission = prompt
        try {
            if (!prompt.result.await()) {
                throw LinkLost("Разрешите доступ к устройствам поблизости в настройках приложения Reader.")
            }
        } finally {
            permission = null
        }
    }

    fun readFile(uri: Uri?) {
        if (uri == null) return
        controller.importFile {
            val (name, bytes) = try {
                withContext(Dispatchers.IO) {
                    val resolver = app.contentResolver
                    val fields = arrayOf(OpenableColumns.DISPLAY_NAME)
                    val name = resolver.query(uri, fields, null, null, null)?.use {
                        if (it.moveToFirst()) it.getString(0) else null
                    } ?: "Документ.txt"
                    // A provider can omit SIZE or return a stream of unknown length.
                    val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
                    val data = ByteArrayOutputStream()
                    resolver.openInputStream(uri)?.use { input ->
                        while (true) {
                            ensureActive()
                            val n = input.read(buffer)
                            if (n < 0) break
                            if (data.size() + n > ReaderController.MAX_FILE_BYTES) return@withContext name to null
                            data.write(buffer, 0, n)
                        }
                    } ?: throw IOException()
                    name to data.toByteArray()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                error("Не удалось прочитать файл. Проверьте доступ и повторите попытку.")
            }
            name to requireNotNull(bytes) { "Файл больше 16 МиБ." }
        }
    }

    fun prepareExport(name: String, text: String, onWritten: () -> Unit) {
        export = Export(name, text, onWritten)
    }

    fun writeFile(uri: Uri?) {
        val request = export
        export = null
        if (uri == null) return
        if (request == null) return controller.reportError("Откройте документ и повторите экспорт.")
        viewModelScope.launch {
            try {
                withContext(Dispatchers.IO) {
                    val bytes = request.text.encodeToByteArray(throwOnInvalidSequence = true)
                    app.contentResolver.openOutputStream(uri, "wt")?.use { it.write(bytes) }
                        ?: throw IOException()
                }
                request.onWritten()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                controller.reportError("Не удалось сохранить файл. Проверьте доступ и свободное место.")
            }
        }
    }

    override fun onCleared() = controller.dispose()
}
