package com.kure29.neloa

import android.content.Context
import android.content.Intent
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import android.Manifest
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import io.crates.keyring.Keyring

class MainActivity : io.flutter.embedding.android.FlutterActivity() {
  private var picker: MethodChannel.Result? = null
  private var askedNotifications = false
  private var multicastLock: WifiManager.MulticastLock? = null
  private var wifiDirectBridge: WifiDirectBridge? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    // Register the Android context before the Flutter engine boots Rust.
    Keyring.initializeNdkContext(applicationContext)
    DocumentSource(applicationContext).register()
    super.onCreate(savedInstanceState)

    val wifiManager = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    multicastLock = wifiManager?.createMulticastLock("neloa-mdns")?.apply {
      setReferenceCounted(false)
      acquire()
    }

    wifiDirectBridge = WifiDirectBridge(this).also { bridge ->
      bridge.activate()
      requestWifiDirectPermission()
    }
  }

  override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
    super.configureFlutterEngine(flutterEngine)
    MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "com.kure29.neloa/transfer")
      .setMethodCallHandler { call, result ->
        when (call.method) {
          "pick" -> {
            if (picker != null) {
              result.error("busy", "文件选择器已打开", null)
              return@setMethodCallHandler
            }
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
              addCategory(Intent.CATEGORY_OPENABLE)
              type = "*/*"
              putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
              addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            picker = result
            try {
              startActivityForResult(intent, PICK_DOCUMENTS)
            } catch (e: Exception) {
              picker = null
              result.error("picker", "无法打开文件选择器", null)
            }
          }
          "active" -> {
            val service = Intent(this, TransferService::class.java)
            try {
              if (call.arguments == true) {
                startForegroundService(service)
                if (Build.VERSION.SDK_INT >= 33 && !askedNotifications &&
                    checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                  askedNotifications = true
                  requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFICATIONS)
                }
              } else {
                stopService(service)
              }
              result.success(null)
            } catch (e: RuntimeException) {
              result.error("service", "后台传输受限，请保持应用在前台", null)
            }
          }
          else -> result.notImplemented()
        }
      }
  }

  override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
    if (requestCode != PICK_DOCUMENTS) {
      super.onActivityResult(requestCode, resultCode, data)
      return
    }
    val result = picker ?: return
    picker = null
    val paths = linkedSetOf<String>()
    if (resultCode == RESULT_OK) {
      data?.data?.takeIf { it.scheme == "content" }?.let { paths.add(it.toString()) }
      data?.clipData?.let { clip ->
        for (index in 0 until clip.itemCount) {
          val uri = clip.getItemAt(index).uri ?: continue
          if (uri.scheme == "content") paths.add(uri.toString())
          if (paths.size >= 21) break // Dart warns when over the 20 item cap.
        }
      }
    }
    result.success(paths.toList())
  }

  fun requestWifiDirectPermission() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return
    val permission = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      Manifest.permission.NEARBY_WIFI_DEVICES
    } else {
      Manifest.permission.ACCESS_FINE_LOCATION
    }
    if (checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) {
      requestPermissions(arrayOf(permission), WIFI_DIRECT_PERMISSION_REQUEST)
    }
  }

  override fun onRequestPermissionsResult(
    requestCode: Int,
    permissions: Array<out String>,
    grantResults: IntArray,
  ) {
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    if (requestCode == WIFI_DIRECT_PERMISSION_REQUEST) {
      wifiDirectBridge?.permissionsChanged()
    }
  }

  override fun onDestroy() {
    picker?.success(emptyList<String>())
    picker = null
    stopService(Intent(this, TransferService::class.java))
    multicastLock?.let { lock ->
      if (lock.isHeld) lock.release()
    }
    multicastLock = null
    wifiDirectBridge?.close()
    wifiDirectBridge = null
    super.onDestroy()
  }

  companion object {
    private const val PICK_DOCUMENTS = 48633
    private const val NOTIFICATIONS = 48634
    private const val WIFI_DIRECT_PERMISSION_REQUEST = 48632
  }
}
