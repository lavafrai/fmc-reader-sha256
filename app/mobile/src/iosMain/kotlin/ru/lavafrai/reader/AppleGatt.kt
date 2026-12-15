@file:OptIn(kotlinx.cinterop.ExperimentalForeignApi::class)

package ru.lavafrai.reader

import kotlinx.cinterop.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import platform.CoreBluetooth.*
import platform.Foundation.*
import platform.darwin.NSObject

private const val WATCH_NAME = "CMF Watch Pro 2"
private const val SERVICE = "FFF0"
private val notifications = listOf(GattUuid.NOTIFY, GattUuid.SHELL_NOTIFY, GattUuid.DATA)
private val required = notifications + listOf(GattUuid.COMMAND, GattUuid.SHELL)

private fun CBCharacteristic.readerUuid(): String? {
    val value = UUID.UUIDString.lowercase()
    // CoreBluetooth shortens Bluetooth SIG UUIDs (FFF1 / FFF2) on discovery.
    val full = if (value.length == 4) "0000$value-0000-1000-8000-00805f9b34fb" else value
    return full.takeIf { it in required }
}

internal fun NSData.toByteArray(): ByteArray {
    require(length <= Int.MAX_VALUE.toULong())
    if (length == 0uL) return byteArrayOf()
    return checkNotNull(bytes).reinterpret<ByteVar>().readBytes(length.toInt())
}

private enum class Step { READY, CONNECTED, SERVICES, CHARACTERISTICS, SUBSCRIBED, WRITTEN }

/** Construct only after a user action. A nil delegate queue delivers all callbacks on main. */
internal class AppleGatt : GattLink {
    private val session = BluetoothSession()

    suspend fun connect(select: suspend (List<CBPeripheral>) -> CBPeripheral): GattLink {
        session.connect(select)
        return this
    }

    override val id: String get() = session.id
    override val name: String get() = session.deviceName
    override suspend fun write(uuid: String, bytes: ByteArray) = session.write(uuid, bytes)
    override suspend fun receive() = session.receive()
    override fun close() = session.close()
}

private class BluetoothSession : NSObject(), CBCentralManagerDelegateProtocol, CBPeripheralDelegateProtocol {
    private val steps = Channel<Step>(8)
    private val incoming = Channel<Notification>(128)
    private val found = linkedMapOf<String, CBPeripheral>()
    private val attributes = mutableMapOf<String, CBCharacteristic>()
    private val manager = CBCentralManager(delegate = this, queue = null)
    private var device: CBPeripheral? = null
    private var closed = false

    val id: String get() = checkNotNull(device).identifier.UUIDString
    val deviceName: String get() = device?.name ?: WATCH_NAME

    suspend fun connect(select: suspend (List<CBPeripheral>) -> CBPeripheral) {
        try {
            await(Step.READY, 60_000L)
            val service = CBUUID.UUIDWithString(SERVICE)
            manager.retrieveConnectedPeripheralsWithServices(listOf(service))
                .filterIsInstance<CBPeripheral>()
                .filter { it.name?.contains(WATCH_NAME, ignoreCase = true) == true }
                .forEach { found[it.identifier.UUIDString] = it }
            if (found.isEmpty()) {
                // Older firmware can advertise the model name without a service list.
                manager.scanForPeripheralsWithServices(null, null)
                delay(5_000)
                manager.stopScan()
            }
            val watch = when (found.size) {
                0 -> throw LinkLost("Часы не найдены. Проверьте Bluetooth и откройте Reader на часах.")
                1 -> found.values.single()
                else -> select(found.values.toList())
            }
            found.clear()
            device = watch
            watch.delegate = this
            manager.connectPeripheral(watch, options = null)
            await(Step.CONNECTED, 20_000)
            watch.discoverServices(null)
            await(Step.SERVICES)
            val wanted = required.map { CBUUID.UUIDWithString(it) }
            for (item in watch.services.orEmpty().filterIsInstance<CBService>()) {
                watch.discoverCharacteristics(wanted, forService = item)
                await(Step.CHARACTERISTICS)
                for (attr in item.characteristics.orEmpty().filterIsInstance<CBCharacteristic>()) {
                    attr.readerUuid()?.let { attributes[it] = attr }
                }
                if (attributes.size == required.size) break
            }
            if (!attributes.keys.containsAll(required)) throw LinkLost("На часах нет канала Reader.")
            for (uuid in notifications) {
                watch.setNotifyValue(true, forCharacteristic = attributes.getValue(uuid))
                await(Step.SUBSCRIBED)
            }
        } catch (failure: Throwable) {
            close()
            throw failure
        }
    }

    private suspend fun await(expected: Step, timeout: Long = 8_000) {
        val step = withTimeoutOrNull(timeout) { steps.receive() }
        if (step != expected) throw LinkLost("Нет подтверждения Bluetooth от часов. Подключитесь снова.")
    }

    suspend fun write(uuid: String, bytes: ByteArray) {
        val watch = device ?: throw LinkLost("Часы отключены.")
        val type = CBCharacteristicWriteWithResponse
        if (bytes.size.toULong() > watch.maximumWriteValueLengthForType(type)) {
            throw LinkLost("Bluetooth не поддерживает передачу полного пакета Reader.")
        }
        val value = bytes.usePinned { NSData.dataWithBytes(it.addressOf(0), bytes.size.toULong()) }
        watch.writeValue(value, forCharacteristic = attributes.getValue(uuid), type = type)
        await(Step.WRITTEN)
    }

    suspend fun receive(): Notification = incoming.receive()

    fun close() = finish("Соединение с часами завершено.")

    private fun finish(message: String) {
        if (closed) return
        closed = true
        manager.delegate = null
        if (manager.isScanning) manager.stopScan()
        device?.let {
            it.delegate = null
            manager.cancelPeripheralConnection(it)
        }
        device = null
        found.clear()
        attributes.clear()
        steps.close(LinkLost(message))
        incoming.close(LinkLost(message))
    }

    private fun complete(step: Step, error: NSError? = null) {
        if (error != null) finish(error.localizedDescription)
        else if (!steps.trySend(step).isSuccess) finish("Очередь Bluetooth переполнена.")
    }

    override fun centralManagerDidUpdateState(central: CBCentralManager) {
        when (central.state) {
            CBManagerStatePoweredOn -> complete(Step.READY)
            CBManagerStateUnknown, CBManagerStateResetting -> Unit
            CBManagerStateUnauthorized -> finish("Разрешите Reader доступ к Bluetooth в настройках iPhone.")
            CBManagerStatePoweredOff -> finish("Включите Bluetooth на iPhone.")
            else -> finish("Bluetooth недоступен на этом устройстве.")
        }
    }

    override fun centralManager(
        central: CBCentralManager,
        didDiscoverPeripheral: CBPeripheral,
        advertisementData: Map<Any?, *>,
        RSSI: NSNumber,
    ) {
        val advertised = advertisementData[CBAdvertisementDataLocalNameKey] as? String
        val model = advertised ?: didDiscoverPeripheral.name ?: return
        if (model.contains(WATCH_NAME, ignoreCase = true)) {
            found[didDiscoverPeripheral.identifier.UUIDString] = didDiscoverPeripheral
        }
    }

    override fun centralManager(central: CBCentralManager, didConnectPeripheral: CBPeripheral) =
        complete(Step.CONNECTED)

    @ObjCSignatureOverride
    override fun centralManager(central: CBCentralManager, didFailToConnectPeripheral: CBPeripheral, error: NSError?) =
        finish(error?.localizedDescription ?: "Не удалось подключиться к часам.")

    @ObjCSignatureOverride
    override fun centralManager(central: CBCentralManager, didDisconnectPeripheral: CBPeripheral, error: NSError?) =
        finish(error?.localizedDescription ?: "Часы отключились.")

    override fun peripheral(peripheral: CBPeripheral, didDiscoverServices: NSError?) =
        complete(Step.SERVICES, didDiscoverServices)

    override fun peripheral(peripheral: CBPeripheral, didDiscoverCharacteristicsForService: CBService, error: NSError?) =
        complete(Step.CHARACTERISTICS, error)

    @ObjCSignatureOverride
    override fun peripheral(
        peripheral: CBPeripheral,
        didUpdateNotificationStateForCharacteristic: CBCharacteristic,
        error: NSError?,
    ) {
        if (didUpdateNotificationStateForCharacteristic.isNotifying) complete(Step.SUBSCRIBED, error)
        else finish(error?.localizedDescription ?: "Часы не включили уведомления Reader.")
    }

    @ObjCSignatureOverride
    override fun peripheral(peripheral: CBPeripheral, didWriteValueForCharacteristic: CBCharacteristic, error: NSError?) =
        complete(Step.WRITTEN, error)

    @ObjCSignatureOverride
    override fun peripheral(peripheral: CBPeripheral, didUpdateValueForCharacteristic: CBCharacteristic, error: NSError?) {
        if (error != null) return finish(error.localizedDescription)
        val uuid = didUpdateValueForCharacteristic.readerUuid() ?: return
        val value = didUpdateValueForCharacteristic.value ?: return
        if (incoming.trySend(Notification(uuid, value.toByteArray())).isFailure) {
            finish("Не удалось принять все данные. Подключитесь заново.")
        }
    }
}
