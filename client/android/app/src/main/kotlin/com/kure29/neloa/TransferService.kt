package com.kure29.neloa

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent

class TransferService : Service() {
  override fun onBind(intent: Intent?) = null

  override fun onCreate() {
    super.onCreate()
    val channel = "transfers"
    (getSystemService(NOTIFICATION_SERVICE) as NotificationManager).createNotificationChannel(
      NotificationChannel(channel, "文件传输", NotificationManager.IMPORTANCE_LOW)
    )
    val open = PendingIntent.getActivity(
      this, 0,
      Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    // Keep file names and device identities off the lock screen.
    val notice = Notification.Builder(this, channel)
      .setSmallIcon(android.R.drawable.stat_sys_upload)
      .setContentTitle("Neloa 正在传输文件")
      .setContentText("点按返回应用查看进度")
      .setContentIntent(open)
      .setOngoing(true)
      .build()
    startForeground(1, notice)
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int) = START_NOT_STICKY

  // Respect the Android 15 dataSync time limit.
  override fun onTimeout(startId: Int, fgsType: Int) {
    stopSelf()
  }
}
