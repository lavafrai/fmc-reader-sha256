package ru.lavafrai.reader

import androidx.compose.ui.window.ComposeUIViewController
import kotlinx.coroutines.*
import platform.CoreBluetooth.CBPeripheral
import platform.Foundation.NSData
import platform.Foundation.NSUserDefaults
import platform.UIKit.*
import ru.lavafrai.reader.protocol.UploadJournal
import ru.lavafrai.reader.ui.ReaderApp

/** SwiftUI owns the file dialogs and their security-scoped URLs. */
interface ReaderFiles {
    fun openFile()
    fun saveFile(name: String, text: String)
}

class ReaderHost {
    private val scope = MainScope()
    private var presenter: UIViewController? = null
    private var importing: CompletableDeferred<Pair<String, ByteArray>>? = null
    private var importId = 0
    private var onWritten: (() -> Unit)? = null
    private val recovery = Recovery { device, prior ->
        if (prior != null) return@Recovery prior
        val settings = NSUserDefaults.standardUserDefaults
        val key = "reader.upload.$device"
        UploadJournal(settings.stringForKey(key)) { value ->
            if (value == null) settings.removeObjectForKey(key) else settings.setObject(value, forKey = key)
        }
    }
    private val controller = ReaderController(scope, AppleCodec, recovery) {
        AppleGatt().connect(::chooseWatch)
    }

    fun viewController(files: ReaderFiles): UIViewController = ComposeUIViewController {
        ReaderApp(controller, openFile = files::openFile, saveFile = { name, text, complete ->
            onWritten = complete
            files.saveFile(name, text)
        })
    }.also { presenter = it }

    fun setForeground(active: Boolean) = controller.setForeground(active)

    fun beginImport(): Int {
        val request = CompletableDeferred<Pair<String, ByteArray>>()
        val id = ++importId
        importing = request
        controller.importFile {
            try {
                request.await()
            } finally {
                if (importing === request) importing = null
            }
        }
        return id
    }

    fun finishImport(id: Int, name: String, data: NSData?, error: String?) {
        if (id != importId) return
        val request = importing ?: return
        when {
            data == null -> request.completeExceptionally(IllegalStateException(error ?: "Не удалось открыть файл."))
            data.length > ReaderController.MAX_FILE_BYTES.toULong() ->
                request.completeExceptionally(IllegalArgumentException("Файл больше 16 МиБ."))
            else -> request.complete(name to data.toByteArray())
        }
    }

    fun finishExport(success: Boolean) {
        if (success) onWritten?.invoke()
        onWritten = null
    }

    fun reportError(message: String) = controller.reportError(message)

    fun dispose() {
        presenter = null
        controller.dispose()
        scope.cancel()
    }

    private suspend fun chooseWatch(watches: List<CBPeripheral>): CBPeripheral {
        val choice = CompletableDeferred<CBPeripheral>()
        val dialog = UIAlertController.alertControllerWithTitle("Выберите часы", null, UIAlertControllerStyleAlert)
        for (watch in watches) {
            val label = "${watch.name ?: "CMF Watch Pro 2"} · ${watch.identifier.UUIDString.takeLast(6)}"
            dialog.addAction(UIAlertAction.actionWithTitle(label, UIAlertActionStyleDefault) {
                choice.complete(watch)
            })
        }
        dialog.addAction(UIAlertAction.actionWithTitle("Отмена", UIAlertActionStyleCancel) { choice.cancel() })
        val top = generateSequence(checkNotNull(presenter)) { it.presentedViewController }.last()
        top.presentViewController(dialog, animated = true, completion = null)
        try {
            return choice.await()
        } finally {
            if (!choice.isCompleted) dialog.dismissViewControllerAnimated(false, completion = null)
        }
    }
}
