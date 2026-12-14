package com.kure29.neloa

import android.app.Activity
import android.net.Uri
import androidx.annotation.Keep
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.concurrent.Executors

@Keep
@InvokeArg
class ContentSourceArgs {
  lateinit var uri: String
}

@Keep
@TauriPlugin
class ContentSourcePlugin(private val activity: Activity) : Plugin(activity) {
  private val workers = Executors.newFixedThreadPool(2)

  override fun onDestroy(activity: AppCompatActivity) {
    workers.shutdown()
  }

  // A provider may expose a slice of a larger file. Keep the bounds together
  // with the descriptor, which the generic filesystem bridge does not do.
  @Command
  fun openContent(invoke: Invoke) {
    val uri = Uri.parse(invoke.parseArgs(ContentSourceArgs::class.java).uri)
    require(uri.scheme == "content")
    workers.execute {
      try {
        val asset = requireNotNull(activity.contentResolver.openAssetFileDescriptor(uri, "r"))
        asset.use {
          val result = JSObject()
          result.put("offset", it.startOffset)
          result.put("length", it.declaredLength)
          result.put("fd", it.parcelFileDescriptor.detachFd())
          invoke.resolve(result)
        }
      } catch (_: Exception) {
        invoke.reject("无法打开 Android 选中的文件")
      }
    }
  }
}
