package ru.lavafrai.reader.android

import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.activity.result.contract.ActivityResultContracts.OpenDocument
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.activity.viewModels
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import ru.lavafrai.reader.ui.ReaderApp

class MainActivity : ComponentActivity() {
    private val model: ReaderModel by viewModels()
    private val permission = registerForActivityResult(RequestPermission()) {
        model.permission?.result?.complete(it)
    }
    private val open = registerForActivityResult(OpenDocument()) { model.readFile(it) }
    private val saveText = registerForActivityResult(CreateDocument("text/plain")) { model.writeFile(it) }
    private val saveMarkdown = registerForActivityResult(CreateDocument("text/markdown")) { model.writeFile(it) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            ReaderApp(model.controller, openFile = ::openFile, saveFile = model::prepareExport)
            // ActivityResultRegistry reattaches to launched requests after rotation.
            val prompt = model.permission
            LaunchedEffect(prompt) {
                if (prompt != null && !prompt.launched) {
                    prompt.launched = true
                    permission.launch(prompt.name)
                }
            }
            val export = model.export
            LaunchedEffect(export) {
                if (export != null && !export.launched) {
                    export.launched = true
                    try {
                        val launcher = if (export.name.endsWith(".md", true)) saveMarkdown else saveText
                        launcher.launch(export.name)
                    } catch (_: ActivityNotFoundException) {
                        model.writeFile(null)
                        model.controller.reportError("Системное окно сохранения файла недоступно.")
                    }
                }
            }
            model.watches?.let { choice ->
                DisposableEffect(choice) {
                    val dialog = AlertDialog.Builder(this@MainActivity)
                        .setTitle("Выберите часы")
                        .setItems(choice.labels.toTypedArray()) { _, index -> choice.result.complete(index) }
                        .setNegativeButton("Отмена") { _, _ -> choice.result.cancel() }
                        .setOnCancelListener { choice.result.cancel() }
                        .show()
                    onDispose { dialog.dismiss() }
                }
            }
        }
    }

    private fun openFile() {
        try {
            open.launch(arrayOf("text/plain", "text/markdown", "text/x-markdown", "application/octet-stream"))
        } catch (_: ActivityNotFoundException) {
            model.controller.reportError("Системное окно выбора файла недоступно.")
        }
    }

    override fun onStart() {
        super.onStart()
        model.controller.setForeground(true)
    }

    override fun onStop() {
        model.controller.setForeground(false)
        super.onStop()
    }
}
