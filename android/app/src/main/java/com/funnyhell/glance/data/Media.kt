package com.funnyhell.glance.data

import android.content.ContentUris
import android.content.Context
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.OpenableColumns

/** Элемент галереи: видео или фото из MediaStore. */
data class MediaEntry(
    val uri: Uri,
    val name: String,
    val folder: String,
    val isVideo: Boolean,
    val durationMs: Long,
    val size: Long,
    val added: Long,
)

object MediaRepo {
    fun load(context: Context, video: Boolean): List<MediaEntry> {
        val base = if (video) MediaStore.Video.Media.EXTERNAL_CONTENT_URI else MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        val cols = buildList {
            add(MediaStore.MediaColumns._ID)
            add(MediaStore.MediaColumns.DISPLAY_NAME)
            add(MediaStore.MediaColumns.SIZE)
            add(MediaStore.MediaColumns.DATE_ADDED)
            add(MediaStore.MediaColumns.BUCKET_DISPLAY_NAME)
            if (video) add(MediaStore.Video.Media.DURATION)
        }.toTypedArray()
        val out = ArrayList<MediaEntry>()
        runCatching {
            context.contentResolver.query(base, cols, null, null, "${MediaStore.MediaColumns.DATE_ADDED} DESC")?.use { c ->
                val iId = c.getColumnIndexOrThrow(MediaStore.MediaColumns._ID)
                val iName = c.getColumnIndexOrThrow(MediaStore.MediaColumns.DISPLAY_NAME)
                val iSize = c.getColumnIndexOrThrow(MediaStore.MediaColumns.SIZE)
                val iAdded = c.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_ADDED)
                val iBucket = c.getColumnIndexOrThrow(MediaStore.MediaColumns.BUCKET_DISPLAY_NAME)
                val iDur = if (video) c.getColumnIndexOrThrow(MediaStore.Video.Media.DURATION) else -1
                while (c.moveToNext()) {
                    out += MediaEntry(
                        uri = ContentUris.withAppendedId(base, c.getLong(iId)),
                        name = c.getString(iName) ?: "?",
                        folder = c.getString(iBucket) ?: "",
                        isVideo = video,
                        durationMs = if (iDur >= 0) c.getLong(iDur) else 0,
                        size = c.getLong(iSize),
                        added = c.getLong(iAdded),
                    )
                }
            }
        }
        return out
    }

    fun permissions(): Array<String> =
        if (Build.VERSION.SDK_INT >= 33) {
            arrayOf(android.Manifest.permission.READ_MEDIA_VIDEO, android.Manifest.permission.READ_MEDIA_IMAGES)
        } else {
            arrayOf(android.Manifest.permission.READ_EXTERNAL_STORAGE)
        }
}

/** Очередь воспроизведения / просмотра: передаётся между активностями внутри процесса. */
object Queue {
    data class Item(val uri: Uri, val title: String)

    var items: List<Item> = emptyList()

    fun set(list: List<Item>) { items = list }

    fun indexOf(uri: Uri): Int = items.indexOfFirst { it.uri == uri }
}

fun displayName(context: Context, uri: Uri): String {
    if (uri.scheme == "content") {
        runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0)?.let { return it }
            }
        }
    }
    return uri.lastPathSegment?.substringAfterLast('/') ?: uri.toString()
}

fun formatTime(ms: Long): String {
    val s = (ms.coerceAtLeast(0) / 1000)
    val h = s / 3600
    val m = (s % 3600) / 60
    val sec = s % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, sec) else "%02d:%02d".format(m, sec)
}

fun formatSize(bytes: Long): String = when {
    bytes >= 1L shl 30 -> "%.1f ГБ".format(bytes / (1L shl 30).toDouble())
    bytes >= 1L shl 20 -> "%.0f МБ".format(bytes / (1L shl 20).toDouble())
    else -> "%d КБ".format(bytes / 1024)
}
