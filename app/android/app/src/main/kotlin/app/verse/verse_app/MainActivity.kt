package app.verse.verse_app

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.wifi.WifiManager
import android.os.Build
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    private lateinit var ble: BleTransport
    private var pendingStart: MethodChannel.Result? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var updater: UpdateInstaller? = null

    private val blePermissions: Array<String>
        get() = if (Build.VERSION.SDK_INT >= 31) {
            arrayOf(
                Manifest.permission.BLUETOOTH_SCAN,
                Manifest.permission.BLUETOOTH_CONNECT,
                Manifest.permission.BLUETOOTH_ADVERTISE,
            )
        } else {
            arrayOf(Manifest.permission.ACCESS_FINE_LOCATION)
        }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        ble = BleTransport(applicationContext)
        val messenger = flutterEngine.dartExecutor.binaryMessenger
        EventChannel(messenger, "verse/ble/events").setStreamHandler(ble)
        MethodChannel(messenger, "verse/ble").setMethodCallHandler { call, result ->
            if (call.method == "start") startWithPermissions(call, result) else ble.onMethodCall(call, result)
        }
        // Self-update from GitHub Releases (see lib/src/updater.dart).
        updater?.unregister()
        updater = UpdateInstaller(this).also {
            it.register()
            MethodChannel(messenger, "verse/update").setMethodCallHandler(it)
        }
        // Calls: a foreground service so Android keeps the microphone and the
        // screen capture running while Verse is in the background.
        MethodChannel(messenger, "verse/call").setMethodCallHandler { call, result ->
            when (call.method) {
                "start" -> {
                    if (Build.VERSION.SDK_INT >= 33 &&
                        checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                    ) {
                        // Only for the "call in progress" notification; the call works without it.
                        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFY)
                    }
                    try {
                        CallService.start(applicationContext, call.argument<Boolean>("screen") == true)
                        result.success(null)
                    } catch (e: Exception) {
                        result.error("service", e.message, null)
                    }
                }
                "stop" -> {
                    CallService.stop(applicationContext)
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
        // Wi-Fi: Android drops broadcast packets unless we hold this lock.
        MethodChannel(messenger, "verse/lan").setMethodCallHandler { call, result ->
            when (call.method) {
                // DNS servers of the active network, for the Rust core (it
                // cannot ask Android itself).
                "dnsServers" -> {
                    val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
                    val net = cm.activeNetwork
                    val props = if (net != null) cm.getLinkProperties(net) else null
                    result.success(props?.dnsServers?.mapNotNull { it.hostAddress } ?: emptyList<String>())
                }
                "acquire" -> {
                    if (multicastLock == null) {
                        val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
                        multicastLock = wifi.createMulticastLock("verse-lan").apply {
                            setReferenceCounted(false)
                            acquire()
                        }
                    }
                    result.success(null)
                }
                "release" -> {
                    multicastLock?.release()
                    multicastLock = null
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    override fun onDestroy() {
        updater?.unregister()
        updater = null
        super.onDestroy()
    }

    private fun missingPermissions() =
        blePermissions.filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }

    private fun startWithPermissions(call: MethodCall, result: MethodChannel.Result) {
        val missing = missingPermissions()
        if (missing.isEmpty()) {
            ble.onMethodCall(call, result)
            return
        }
        pendingStart?.error("cancelled", "Запрос разрешений повторён", null)
        pendingStart = result
        requestPermissions(missing.toTypedArray(), REQUEST_BLE)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != REQUEST_BLE) return
        val result = pendingStart ?: return
        pendingStart = null
        if (missingPermissions().isEmpty()) {
            ble.onMethodCall(MethodCall("start", null), result)
        } else {
            result.error("no_permission", "Разрешите Verse доступ к устройствам рядом (Bluetooth)", null)
        }
    }

    companion object {
        private const val REQUEST_BLE = 42
        private const val REQUEST_NOTIFY = 43
    }
}
