package ru.lavafrai.reader.web

import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import ru.lavafrai.reader.*
import kotlin.js.Promise

// Web Bluetooth grants access by service, not by characteristic UUID.
private val services = arrayOf(
    "0000fff0-0000-1000-8000-00805f9b34fb",
    "77d4e67c-2fe2-2334-0d35-9ccd078f529c",
    "02f00000-0000-0000-0000-00000000ffe0",
)

internal class DevicePicker {
    private var selection: Promise<dynamic>? = null

    // Keep requestDevice in the click handler's transient user activation.
    fun request(controller: ReaderController) {
        if (controller.state.value.busy != null || controller.state.value.connected) return
        val options = js("({filters:[{namePrefix:'CMF Watch Pro 2'}]})")
        options.optionalServices = services
        selection = browser.navigator.bluetooth.requestDevice(options)
        controller.connect()
    }

    suspend fun open(): GattLink {
        val pending = checkNotNull(selection)
        selection = null
        val device = try {
            pending.await()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            throw LinkLost(when (e.asDynamic().name) {
                "NotFoundError" -> "Часы не выбраны. Проверьте Bluetooth и повторите поиск."
                "SecurityError" -> "Браузер запретил доступ к Bluetooth. Проверьте разрешения сайта."
                else -> "Не удалось открыть список устройств. Проверьте Bluetooth."
            })
        }
        val link = BrowserGatt(device)
        try {
            withTimeoutOrNull(20_000) { link.start() }
                ?: throw LinkLost("Часы не ответили. Подключитесь ещё раз.")
            return link
        } catch (e: Throwable) {
            link.close()
            if (e is CancellationException || e is LinkLost) throw e
            throw LinkLost("Не удалось подключиться. Проверьте, доступны ли часы на этом устройстве.")
        }
    }
}

private suspend fun awaitJs(value: dynamic): dynamic = value.unsafeCast<Promise<dynamic>>().await()

private class BrowserGatt(private val device: dynamic) : GattLink {
    override val id = device.id as String
    override val name = device.name as String? ?: "CMF Watch Pro 2"

    private val characteristics = mutableMapOf<String, dynamic>()
    private val inbox = Channel<Notification>(128)
    private var closed = false
    private val disconnected: (dynamic) -> Unit = { close() }
    private val notified: (dynamic) -> Unit = { event ->
        val value = event.target.value
        val bytes = copyBytes(value.buffer, value.byteOffset, value.byteLength)
        if (!inbox.trySend(Notification(event.target.uuid, bytes)).isSuccess) close()
    }

    suspend fun start() {
        device.addEventListener("gattserverdisconnected", disconnected)
        val connecting = device.gatt.connect().unsafeCast<Promise<dynamic>>()
        // The browser's native connect cannot itself be cancelled.
        connecting.then<Unit>({ if (closed) device.gatt.disconnect() }, {})
        val gatt = connecting.await()
        for (uuid in services) {
            val service = awaitJs(gatt.getPrimaryService(uuid))
            val items = awaitJs(service.getCharacteristics())
            for (index in 0 until (items.length as Int)) {
                val item = items[index]
                characteristics[item.uuid] = item
            }
        }
        for (uuid in listOf(GattUuid.NOTIFY, GattUuid.SHELL_NOTIFY, GattUuid.DATA)) {
            val item = characteristic(uuid)
            item.addEventListener("characteristicvaluechanged", notified)
            awaitJs(item.startNotifications())
        }
    }

    private fun characteristic(uuid: String): dynamic =
        characteristics[uuid] ?: throw LinkLost("На часах недоступен канал Reader.")

    override suspend fun write(uuid: String, bytes: ByteArray) {
        try {
            awaitJs(characteristic(uuid).writeValueWithResponse(bytes))
        } catch (e: CancellationException) {
            throw e
        } catch (_: Throwable) {
            throw LinkLost("Часы не приняли данные. Подключитесь заново.")
        }
    }

    override suspend fun receive() = inbox.receive()

    override fun close() {
        if (closed) return
        closed = true
        inbox.close(LinkLost("Связь с часами потеряна."))
        device.removeEventListener("gattserverdisconnected", disconnected)
        for (item in characteristics.values) item.removeEventListener("characteristicvaluechanged", notified)
        if (device.gatt.connected == true) device.gatt.disconnect()
    }
}
