package app.verse.verse_app

import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattServer
import android.bluetooth.BluetoothGattServerCallback
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelUuid
import android.util.Log
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.util.ArrayDeque
import java.util.UUID

/**
 * Bluetooth LE transport for Verse.
 *
 * Every phone is both a GATT server (peripheral, advertises the Verse
 * service) and a GATT client (central, scans for it and connects). Bytes are
 * opaque here: encryption, fragmentation and retries live in the Rust core.
 * A "link" is one connection; central -> peripheral bytes are characteristic
 * writes, peripheral -> central bytes are notifications.
 *
 * All state is touched only on the main thread.
 */
@SuppressLint("MissingPermission") // Permissions are checked in MainActivity before start().
class BleTransport(private val context: Context) :
    MethodChannel.MethodCallHandler, EventChannel.StreamHandler {

    companion object {
        private const val TAG = "VerseBle"
        val SERVICE_UUID: UUID = UUID.fromString("6a5e0001-8c1d-4f2a-9b3e-5d0c7e1a2b3c")
        val DATA_UUID: UUID = UUID.fromString("6a5e0002-8c1d-4f2a-9b3e-5d0c7e1a2b3c")
        val CCCD_UUID: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
        private const val WANTED_MTU = 517
        private const val DEFAULT_MTU = 23
        private const val ATT_OVERHEAD = 3
        /** Don't reconnect to the same address more often than this. */
        private const val RECONNECT_BACKOFF_MS = 5_000L
        /** How often signal strength is read while proximity is on. */
        private const val RSSI_EVERY_MS = 400L
    }

    private val main = Handler(Looper.getMainLooper())
    private val manager = context.getSystemService(Context.BLUETOOTH_SERVICE) as BluetoothManager
    private val adapter: BluetoothAdapter? get() = manager.adapter

    private var sink: EventChannel.EventSink? = null
    private var running = false
    private var server: BluetoothGattServer? = null
    private var dataChar: BluetoothGattCharacteristic? = null
    private var nextLink = 1

    private abstract inner class Link(val id: Int) {
        var mtu = DEFAULT_MTU
        val queue = ArrayDeque<ByteArray>()
        var busy = false
        abstract fun write(data: ByteArray): Boolean
        abstract fun close()
        fun pump() {
            while (!busy && queue.isNotEmpty()) {
                val next = queue.peekFirst()!!
                if (write(next)) {
                    queue.pollFirst()
                    busy = true
                } else {
                    // Stack is busy; retry shortly.
                    main.postDelayed({ pump() }, 20)
                    return
                }
            }
        }
    }

    /** We are the central: we connected to their GATT server. */
    private inner class CentralLink(id: Int, val gatt: BluetoothGatt) : Link(id) {
        var char: BluetoothGattCharacteristic? = null
        var up = false

        override fun write(data: ByteArray): Boolean {
            val c = char ?: return false
            return if (Build.VERSION.SDK_INT >= 33) {
                gatt.writeCharacteristic(c, data, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) ==
                    BluetoothStatusCodes.SUCCESS
            } else {
                @Suppress("DEPRECATION")
                c.writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
                @Suppress("DEPRECATION")
                c.value = data
                @Suppress("DEPRECATION")
                gatt.writeCharacteristic(c)
            }
        }

        override fun close() {
            gatt.disconnect()
            gatt.close()
        }
    }

    /** We are the peripheral: they connected to our GATT server. */
    private inner class PeripheralLink(id: Int, val device: BluetoothDevice) : Link(id) {
        override fun write(data: ByteArray): Boolean {
            val s = server ?: return false
            val c = dataChar ?: return false
            return if (Build.VERSION.SDK_INT >= 33) {
                s.notifyCharacteristicChanged(device, c, false, data) == BluetoothStatusCodes.SUCCESS
            } else {
                @Suppress("DEPRECATION")
                c.value = data
                @Suppress("DEPRECATION")
                s.notifyCharacteristicChanged(device, c, false)
            }
        }

        override fun close() {
            server?.cancelConnection(device)
        }
    }

    private val links = HashMap<Int, Link>()
    private val centralByAddress = HashMap<String, CentralLink>()
    private val peripheralByAddress = HashMap<String, PeripheralLink>()
    private val lastAttempt = HashMap<String, Long>()

    // ---- Flutter side ------------------------------------------------------

    override fun onListen(arguments: Any?, events: EventChannel.EventSink?) {
        sink = events
    }

    override fun onCancel(arguments: Any?) {
        sink = null
    }

    private fun emit(event: Map<String, Any?>) {
        main.post { sink?.success(event) }
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "start" -> start(result)
            "stop" -> { stop(); result.success(null) }
            "send" -> {
                val link = links[call.argument<Int>("link")!!]
                val data = call.argument<ByteArray>("data")!!
                if (link != null) {
                    link.queue.addLast(data)
                    link.pump()
                }
                result.success(null)
            }
            "proximity" -> {
                setProximity(call.argument<Boolean>("on") == true)
                result.success(null)
            }
            "disconnect" -> {
                links[call.argument<Int>("link")!!]?.let { drop(it) }
                result.success(null)
            }
            else -> result.notImplemented()
        }
    }

    // ---- proximity (touch to exchange contacts) -----------------------------

    private var proximity = false

    /**
     * While on (the app is in the foreground), report the signal strength of
     * every connected neighbour a few times a second. Phones held back to
     * back read about -30 dBm; a metre apart, -60 or weaker.
     */
    private fun setProximity(on: Boolean) {
        if (on == proximity) return
        proximity = on
        main.removeCallbacks(rssiTick)
        if (on) main.post(rssiTick)
    }

    private val rssiTick = object : Runnable {
        override fun run() {
            if (!proximity) return
            for (l in centralByAddress.values) {
                // Only when idle: an RSSI read holds the GATT queue briefly.
                if (l.up && !l.busy && l.queue.isEmpty()) {
                    try {
                        l.gatt.readRemoteRssi()
                    } catch (e: Exception) {
                        Log.w(TAG, "rssi: $e")
                    }
                }
            }
            main.postDelayed(this, RSSI_EVERY_MS)
        }
    }

    private fun emitRssi(address: String, rssi: Int) {
        if (!proximity) return
        centralByAddress[address]?.takeIf { it.up }?.let {
            emit(mapOf("type" to "rssi", "link" to it.id, "rssi" to rssi))
        }
        peripheralByAddress[address]?.let {
            emit(mapOf("type" to "rssi", "link" to it.id, "rssi" to rssi))
        }
    }

    // ---- lifecycle ---------------------------------------------------------

    private val stateReceiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, intent: Intent) {
            when (intent.getIntExtra(BluetoothAdapter.EXTRA_STATE, -1)) {
                BluetoothAdapter.STATE_ON -> if (running) startRadio()
                BluetoothAdapter.STATE_OFF -> {
                    stopRadio()
                    emit(mapOf("type" to "state", "on" to false, "reason" to "Bluetooth выключен"))
                }
            }
        }
    }

    private var receiverRegistered = false

    private fun start(result: MethodChannel.Result) {
        val a = adapter
        if (a == null) {
            result.error("no_ble", "На этом устройстве нет Bluetooth", null)
            return
        }
        if (!receiverRegistered) {
            context.registerReceiver(stateReceiver, IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED))
            receiverRegistered = true
        }
        running = true
        if (!a.isEnabled) {
            result.error("ble_off", "Включите Bluetooth", null)
            return
        }
        if (a.bluetoothLeAdvertiser == null) {
            Log.w(TAG, "BLE advertising not supported; scanning only")
        }
        startRadio()
        result.success(null)
    }

    private fun stop() {
        running = false
        setProximity(false)
        stopRadio()
        if (receiverRegistered) {
            context.unregisterReceiver(stateReceiver)
            receiverRegistered = false
        }
    }

    private fun startRadio() {
        if (server == null) openServer()
        startAdvertising()
        startScanning()
        emit(mapOf("type" to "state", "on" to true, "reason" to null))
    }

    private fun stopRadio() {
        try {
            adapter?.bluetoothLeScanner?.stopScan(scanCallback)
            adapter?.bluetoothLeAdvertiser?.stopAdvertising(advertiseCallback)
        } catch (e: Exception) {
            Log.w(TAG, "stop radio: $e")
        }
        for (l in links.values.toList()) drop(l)
        server?.close()
        server = null
        dataChar = null
    }

    // ---- peripheral (GATT server) -------------------------------------------

    private fun openServer() {
        val s = manager.openGattServer(context, serverCallback) ?: return
        val c = BluetoothGattCharacteristic(
            DATA_UUID,
            BluetoothGattCharacteristic.PROPERTY_WRITE or BluetoothGattCharacteristic.PROPERTY_NOTIFY,
            BluetoothGattCharacteristic.PERMISSION_WRITE,
        )
        c.addDescriptor(
            BluetoothGattDescriptor(
                CCCD_UUID,
                BluetoothGattDescriptor.PERMISSION_READ or BluetoothGattDescriptor.PERMISSION_WRITE,
            ),
        )
        val svc = BluetoothGattService(SERVICE_UUID, BluetoothGattService.SERVICE_TYPE_PRIMARY)
        svc.addCharacteristic(c)
        s.addService(svc)
        server = s
        dataChar = c
    }

    private val serverMtu = HashMap<String, Int>()

    private val serverCallback = object : BluetoothGattServerCallback() {
        override fun onConnectionStateChange(device: BluetoothDevice, status: Int, newState: Int) {
            main.post {
                if (newState == BluetoothProfile.STATE_DISCONNECTED) {
                    serverMtu.remove(device.address)
                    peripheralByAddress[device.address]?.let { drop(it) }
                }
            }
        }

        override fun onMtuChanged(device: BluetoothDevice, mtu: Int) {
            main.post {
                serverMtu[device.address] = mtu
                peripheralByAddress[device.address]?.let {
                    it.mtu = mtu
                    emit(mapOf("type" to "mtu", "link" to it.id, "mtu" to mtu - ATT_OVERHEAD))
                }
            }
        }

        override fun onDescriptorWriteRequest(
            device: BluetoothDevice, requestId: Int, descriptor: BluetoothGattDescriptor,
            preparedWrite: Boolean, responseNeeded: Boolean, offset: Int, value: ByteArray?,
        ) {
            main.post {
                if (responseNeeded) {
                    server?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, null)
                }
                if (descriptor.uuid != CCCD_UUID) return@post
                val enable = value != null && value.isNotEmpty() && value[0].toInt() != 0
                val existing = peripheralByAddress[device.address]
                if (enable && existing == null) {
                    val link = PeripheralLink(nextLink++, device)
                    link.mtu = serverMtu[device.address] ?: DEFAULT_MTU
                    links[link.id] = link
                    peripheralByAddress[device.address] = link
                    emit(mapOf("type" to "up", "link" to link.id,
                        "mtu" to link.mtu - ATT_OVERHEAD, "initiator" to false))
                } else if (!enable && existing != null) {
                    drop(existing)
                }
            }
        }

        override fun onCharacteristicWriteRequest(
            device: BluetoothDevice, requestId: Int, characteristic: BluetoothGattCharacteristic,
            preparedWrite: Boolean, responseNeeded: Boolean, offset: Int, value: ByteArray?,
        ) {
            main.post {
                if (responseNeeded) {
                    server?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, null)
                }
                val link = peripheralByAddress[device.address] ?: return@post
                if (characteristic.uuid == DATA_UUID && value != null) {
                    emit(mapOf("type" to "data", "link" to link.id, "data" to value))
                }
            }
        }

        override fun onNotificationSent(device: BluetoothDevice, status: Int) {
            main.post {
                peripheralByAddress[device.address]?.let {
                    it.busy = false
                    it.pump()
                }
            }
        }
    }

    private val advertiseCallback = object : AdvertiseCallback() {
        override fun onStartFailure(errorCode: Int) {
            Log.w(TAG, "advertising failed: $errorCode")
        }
    }

    private fun startAdvertising() {
        val adv = adapter?.bluetoothLeAdvertiser ?: return
        val settings = AdvertiseSettings.Builder()
            .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_HIGH)
            .setConnectable(true)
            .build()
        val data = AdvertiseData.Builder()
            .setIncludeDeviceName(false)
            .addServiceUuid(ParcelUuid(SERVICE_UUID))
            .build()
        adv.startAdvertising(settings, data, advertiseCallback)
    }

    // ---- central (GATT client) ---------------------------------------------

    private val scanCallback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            main.post {
                emitRssi(result.device.address, result.rssi)
                maybeConnect(result.device)
            }
        }

        override fun onBatchScanResults(results: MutableList<ScanResult>) {
            main.post {
                results.forEach {
                    emitRssi(it.device.address, it.rssi)
                    maybeConnect(it.device)
                }
            }
        }

        override fun onScanFailed(errorCode: Int) {
            Log.w(TAG, "scan failed: $errorCode")
        }
    }

    private fun startScanning() {
        val scanner = adapter?.bluetoothLeScanner ?: return
        val filter = ScanFilter.Builder().setServiceUuid(ParcelUuid(SERVICE_UUID)).build()
        val settings = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
            .build()
        scanner.startScan(listOf(filter), settings, scanCallback)
    }

    private fun maybeConnect(device: BluetoothDevice) {
        if (!running) return
        val addr = device.address
        if (centralByAddress.containsKey(addr)) return
        val now = System.currentTimeMillis()
        if (now - (lastAttempt[addr] ?: 0L) < RECONNECT_BACKOFF_MS) return
        lastAttempt[addr] = now
        val gatt = device.connectGatt(context, false, gattCallback, BluetoothDevice.TRANSPORT_LE)
            ?: return
        val link = CentralLink(nextLink++, gatt)
        centralByAddress[addr] = link
        links[link.id] = link
    }

    private fun centralFor(gatt: BluetoothGatt) = centralByAddress[gatt.device.address]

    private val gattCallback = object : BluetoothGattCallback() {
        override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, newState: Int) {
            main.post {
                val link = centralFor(gatt) ?: return@post
                if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                    if (!gatt.requestMtu(WANTED_MTU)) gatt.discoverServices()
                } else {
                    drop(link)
                }
            }
        }

        override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
            main.post {
                val link = centralFor(gatt) ?: return@post
                if (status == BluetoothGatt.GATT_SUCCESS) link.mtu = mtu
                gatt.discoverServices()
            }
        }

        override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) {
            main.post {
                val link = centralFor(gatt) ?: return@post
                val c = gatt.getService(SERVICE_UUID)?.getCharacteristic(DATA_UUID)
                if (status != BluetoothGatt.GATT_SUCCESS || c == null) {
                    drop(link)
                    return@post
                }
                link.char = c
                gatt.setCharacteristicNotification(c, true)
                val cccd = c.getDescriptor(CCCD_UUID)
                if (cccd == null) {
                    drop(link)
                    return@post
                }
                val ok = if (Build.VERSION.SDK_INT >= 33) {
                    gatt.writeDescriptor(cccd, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE) ==
                        BluetoothStatusCodes.SUCCESS
                } else {
                    @Suppress("DEPRECATION")
                    cccd.value = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                    @Suppress("DEPRECATION")
                    gatt.writeDescriptor(cccd)
                }
                if (!ok) drop(link)
            }
        }

        override fun onDescriptorWrite(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
            main.post {
                val link = centralFor(gatt) ?: return@post
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    drop(link)
                    return@post
                }
                if (!link.up) {
                    link.up = true
                    emit(mapOf("type" to "up", "link" to link.id,
                        "mtu" to link.mtu - ATT_OVERHEAD, "initiator" to true))
                }
            }
        }

        override fun onReadRemoteRssi(gatt: BluetoothGatt, rssi: Int, status: Int) {
            if (status != BluetoothGatt.GATT_SUCCESS) return
            main.post { emitRssi(gatt.device.address, rssi) }
        }

        override fun onCharacteristicWrite(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, status: Int) {
            main.post {
                val link = centralFor(gatt) ?: return@post
                link.busy = false
                link.pump()
            }
        }

        // Android 13+
        override fun onCharacteristicChanged(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, value: ByteArray) {
            val copy = value.copyOf()
            main.post { centralFor(gatt)?.let { emit(mapOf("type" to "data", "link" to it.id, "data" to copy)) } }
        }

        // Android 12 and older
        @Deprecated("Deprecated in Android 13")
        override fun onCharacteristicChanged(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic) {
            if (Build.VERSION.SDK_INT >= 33) return
            @Suppress("DEPRECATION")
            val copy = characteristic.value?.copyOf() ?: return
            main.post { centralFor(gatt)?.let { emit(mapOf("type" to "data", "link" to it.id, "data" to copy)) } }
        }
    }

    // ---- common ------------------------------------------------------------

    private fun drop(link: Link) {
        if (links.remove(link.id) == null) return
        when (link) {
            is CentralLink -> centralByAddress.entries.removeAll { it.value === link }
            is PeripheralLink -> peripheralByAddress.entries.removeAll { it.value === link }
        }
        try {
            link.close()
        } catch (e: Exception) {
            Log.w(TAG, "close: $e")
        }
        emit(mapOf("type" to "down", "link" to link.id))
    }
}
