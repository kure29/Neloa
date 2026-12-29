package com.kure29.neloa

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import org.json.JSONObject

// Rust holds this object for the process lifetime. Both methods are invoked
// from blocking workers, never from the platform thread.
class DocumentSource(context: Context) {
  private val resolver = context.applicationContext.contentResolver

  external fun register()

  fun describe(path: String): String {
    val uri = Uri.parse(path)
    val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
    return resolver.query(uri, columns, null, null, null)?.use { cursor ->
      check(cursor.moveToFirst())
      val name = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
      val size = cursor.getColumnIndex(OpenableColumns.SIZE)
      JSONObject()
        .put("name", if (name < 0) "未命名文件" else cursor.getString(name) ?: "未命名文件")
        .put("size", if (size < 0 || cursor.isNull(size)) 0L else cursor.getLong(size).coerceAtLeast(0L))
        .toString()
    } ?: error("文件信息不可用")
  }

  // openFileDescriptor only supports whole files. Never detach an asset
  // descriptor for a subrange, which could expose unrelated bytes.
  fun open(path: String): Int =
    resolver.openFileDescriptor(Uri.parse(path), "r")?.use { it.detachFd() } ?: -1
}
