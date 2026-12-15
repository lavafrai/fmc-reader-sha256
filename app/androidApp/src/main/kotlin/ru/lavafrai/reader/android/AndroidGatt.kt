package ru.lavafrai.reader.android

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.BluetoothLeScanner
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanResult
import android.content.Context
import android.os.Build
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withTimeoutOrNull
import ru.lavafrai.reader.*

private const val MODEL = "CMF Watch Pro 2"
private val CCCD = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
private val subscriptions = listOf(GattUuid.NOTIFY, GattUuid.SHELL_NOTIFY, GattUuid.DATA)

private fun String?.isWatch() = this?.startsWith(MODEL, ignoreCase = true) == true

@SuppressLint("MissingPermission")
private suspend fun scan(scanner: BluetoothLeScanner): List<BluetoothDevice> {
    val results = Channel<ScanResult>(Channel.BUFFERED)
    val callback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            if (results.trySend(result).isFailure) {
                results.close(LinkLost("Слишком много устройств поблизости. Повторите поиск."))
            }
        }

        override fun onScanFailed(errorCode: Int) {
            results.close(LinkLost("Не удалось запустить поиск Bluetooth ($errorCode)."))
        }
    }

    val matches = linkedSetOf<BluetoothDevice>()
    scanner.startScan(callback)
    try {
        // Wait for other candidates before choosing the first advertisement.
        withTimeoutOrNull(5_000) {
            for (result in results) {
                if (!result.isConnectable) continue
                val device = result.device
                if (!(result.scanRecord?.deviceName ?: device.name).isWatch()) continue
                matches.add(device)
            }
        }
    } finally {
        results.cancel()
        scanner.stopScan(callback)
    }
    return matches.toList()
}

/** Ask for scan permission only when another client has no suitable connection. */
@SuppressLint("MissingPermission")
suspend fun openAndroidGatt(
    context: Context,
    requestScan: suspend () -> Unit,
    choose: suspend (List<String>) -> Int,
): GattLink {
    val manager = context.getSystemService(BluetoothManager::class.java)
        ?: throw LinkLost("Это устройство не поддерживает Bluetooth.")
    val adapter = manager.adapter?.takeIf { it.isEnabled } ?: throw LinkLost("Включите Bluetooth.")
    val devices = manager.getConnectedDevices(BluetoothProfile.GATT).filter { it.name.isWatch() }.ifEmpty {
        requestScan()
        scan(adapter.bluetoothLeScanner ?: throw LinkLost("Поиск Bluetooth недоступен."))
    }
    val device = when (devices.size) {
        0 -> throw LinkLost("Часы не найдены. Подключите $MODEL в Nothing X и откройте Reader на часах.")
        1 -> devices.single()
        else -> {
            val labels = devices.map { "${it.name ?: MODEL} · ${it.address.takeLast(5)}" }
            devices[choose(labels)]
        }
    }
    val link = AndroidGatt(device)
    try {
        link.connect(context.applicationContext)
        return link
    } catch (failure: Throwable) {
        link.close()
        throw failure
    }
}

@SuppressLint("MissingPermission")
private class AndroidGatt(private val device: BluetoothDevice) : BluetoothGattCallback(), GattLink {
    override val id: String = device.address
    override val name: String = device.name ?: MODEL

    private val notifications = Channel<Notification>(256)
    private val closed = AtomicBoolean()
    private var client: BluetoothGatt? = null
    private var characteristics = emptyMap<String, BluetoothGattCharacteristic>()
    private val mtuChanged = CompletableDeferred<Unit>()

    // The session serializes writes. Match callbacks by operation and UUID,
    // as the other client on a shared connection may change its MTU at any time.
    private enum class Operation { CONNECT, DISCOVER, SUBSCRIBE, WRITE }
    private class Pending(val operation: Operation, val uuid: String?) {
        val done = CompletableDeferred<Unit>()
    }

    @Volatile private var pending: Pending? = null
    @Volatile private var disconnected: LinkLost? = null

    @Suppress("DEPRECATION")
    suspend fun connect(context: Context) {
        request(Operation.CONNECT) {
            client = device.connectGatt(context, false, this, BluetoothDevice.TRANSPORT_LE)
            client != null
        }
        val gatt = client ?: throw LinkLost("Не удалось подключиться к часам.")
        // A refused MTU still permits a long write with response.
        if (gatt.requestMtu(247)) withTimeoutOrNull(3_000) { mtuChanged.await() }
        request(Operation.DISCOVER) { gatt.discoverServices() }
        characteristics = gatt.services.flatMap { it.characteristics }.associateBy { it.uuid.toString() }
        characteristic(GattUuid.COMMAND)
        characteristic(GattUuid.SHELL)
        for (uuid in subscriptions) {
            val char = characteristic(uuid)
            val cccd = char.getDescriptor(CCCD) ?: throw LinkLost("На часах недоступны уведомления Reader.")
            request(Operation.SUBSCRIBE, uuid) {
                if (!gatt.setCharacteristicNotification(char, true)) return@request false
                val enable = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                if (Build.VERSION.SDK_INT >= 33) {
                    gatt.writeDescriptor(cccd, enable) == BluetoothStatusCodes.SUCCESS
                } else {
                    cccd.value = enable
                    gatt.writeDescriptor(cccd)
                }
            }
        }
    }

    private fun characteristic(uuid: String) = characteristics[uuid]
        ?: throw LinkLost("Часы не поддерживают канал SDK для Reader. Проверьте версию загрузчика.")

    @Suppress("DEPRECATION")
    override suspend fun write(uuid: String, bytes: ByteArray) {
        val gatt = client ?: throw LinkLost("Соединение с часами закрыто.")
        val char = characteristic(uuid)
        val type = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
        request(Operation.WRITE, uuid) {
            if (Build.VERSION.SDK_INT >= 33) {
                gatt.writeCharacteristic(char, bytes, type) == BluetoothStatusCodes.SUCCESS
            } else {
                char.writeType = type
                char.value = bytes
                gatt.writeCharacteristic(char)
            }
        }
    }

    override suspend fun receive(): Notification {
        disconnected?.let { throw it }
        return notifications.receive()
    }

    private suspend fun request(operation: Operation, uuid: String? = null, start: () -> Boolean) {
        val call = Pending(operation, uuid)
        pending = call
        try {
            disconnected?.let { throw it }
            if (!start()) throw LinkLost("Android отклонил запрос Bluetooth. Подключитесь снова.")
            withTimeoutOrNull(15_000) { call.done.await() }
                ?: throw LinkLost("Часы не ответили на запрос Bluetooth. Подключитесь снова.")
        } catch (failure: Throwable) {
            // An unnumbered callback could still arrive after a timeout or cancellation.
            close()
            throw failure
        } finally {
            pending = null
        }
    }

    private fun complete(operation: Operation, status: Int, uuid: String? = null) {
        val call = pending ?: return
        if (call.operation != operation || call.uuid != uuid) return
        if (status == BluetoothGatt.GATT_SUCCESS) call.done.complete(Unit)
        else call.done.completeExceptionally(LinkLost("Ошибка Bluetooth ($status). Подключитесь снова."))
    }

    private fun fail(reason: LinkLost) {
        disconnected = reason
        pending?.done?.completeExceptionally(reason)
        mtuChanged.completeExceptionally(reason)
        notifications.close(reason)
    }

    override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, newState: Int) {
        if (status != BluetoothGatt.GATT_SUCCESS || newState == BluetoothProfile.STATE_DISCONNECTED) {
            fail(LinkLost("Соединение с часами потеряно. Подключитесь снова."))
        } else if (newState == BluetoothProfile.STATE_CONNECTED) {
            complete(Operation.CONNECT, status)
        }
    }

    override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
        mtuChanged.complete(Unit)
    }

    override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) =
        complete(Operation.DISCOVER, status)

    override fun onDescriptorWrite(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) =
        complete(Operation.SUBSCRIBE, status, descriptor.characteristic.uuid.toString())

    override fun onCharacteristicWrite(gatt: BluetoothGatt, char: BluetoothGattCharacteristic, status: Int) =
        complete(Operation.WRITE, status, char.uuid.toString())

    private fun enqueue(char: BluetoothGattCharacteristic, value: ByteArray) {
        val packet = Notification(char.uuid.toString(), value.copyOf())
        if (notifications.trySend(packet).isFailure && disconnected == null) {
            fail(LinkLost("Переполнена очередь Bluetooth. Подключитесь снова."))
        }
    }

    override fun onCharacteristicChanged(gatt: BluetoothGatt, char: BluetoothGattCharacteristic, value: ByteArray) =
        enqueue(char, value)

    @Deprecated("Only used on Android 12")
    @Suppress("DEPRECATION")
    override fun onCharacteristicChanged(gatt: BluetoothGatt, char: BluetoothGattCharacteristic) {
        if (Build.VERSION.SDK_INT < 33) enqueue(char, char.value ?: return)
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        fail(LinkLost("Соединение с часами закрыто."))
        val gatt = client ?: return
        // Unregister this client only. Disabling the watch's CCCDs could also
        // stop notifications for Nothing X on the same physical connection.
        for (char in subscriptions.mapNotNull(characteristics::get)) {
            runCatching { gatt.setCharacteristicNotification(char, false) }
        }
        runCatching { gatt.close() }
        client = null
    }
}
