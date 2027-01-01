package com.funnyhell.glance.data

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.Settings
import androidx.core.content.ContextCompat
import androidx.core.net.toUri
import androidx.media3.common.MimeTypes
import java.io.File
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.Charset
import java.nio.charset.CodingErrorAction
import java.util.Locale

/** Подготовленный внешний файл субтитров: UTF-8 копия, MIME-тип для ExoPlayer и её текст. */
data class SubtitleFile(val uri: Uri, val mime: String, val label: String, val text: String)

object Subtitles {
    val extensions = setOf("srt", "vtt", "ass", "ssa", "ttml", "dfxp")

    fun mimeFor(name: String): String = when (name.substringAfterLast('.', "").lowercase()) {
        "vtt" -> MimeTypes.TEXT_VTT
        "ass", "ssa" -> MimeTypes.TEXT_SSA
        "ttml", "dfxp", "xml" -> MimeTypes.APPLICATION_TTML
        else -> MimeTypes.APPLICATION_SUBRIP
    }

    /**
     * ExoPlayer читает субтитры только как UTF-8. Русские .srt часто лежат в windows-1251 (или UTF-16),
     * поэтому определяем кодировку и при необходимости перекодируем во временный файл.
     */
    fun prepare(context: Context, source: Uri): SubtitleFile? {
        val name = displayName(context, source)
        val bytes = runCatching { context.contentResolver.openInputStream(source)?.use { it.readBytes() } }.getOrNull()
            ?: return null
        val text = decode(bytes)
        return write(context, name, mimeFor(name), text, name)
    }

    private fun write(context: Context, name: String, mime: String, text: String, label: String): SubtitleFile {
        val out = File(context.cacheDir, "sub_${System.nanoTime()}_${name.substringAfterLast('/')}")
        out.writeText(text, Charsets.UTF_8)
        return SubtitleFile(out.toUri(), mime, label, text)
    }

    /** Копия субтитров со сдвигом времени на [delayMs] (положительный — позже). */
    fun shifted(context: Context, f: SubtitleFile, delayMs: Long): SubtitleFile {
        if (delayMs == 0L) return f
        if (f.mime !in shiftable) return f
        return write(context, f.label, f.mime, shiftText(f.text, f.mime, delayMs), f.label).copy(text = f.text)
    }

    private val shiftable = setOf(MimeTypes.APPLICATION_SUBRIP, MimeTypes.TEXT_VTT, MimeTypes.TEXT_SSA)

    internal fun shiftText(text: String, mime: String, delayMs: Long): String = when (mime) {
        MimeTypes.APPLICATION_SUBRIP -> shiftCues(text, Regex("""(\d{1,2}):(\d{2}):(\d{2})[,.](\d{3})"""), delayMs, ',')
        MimeTypes.TEXT_VTT -> shiftCues(text, Regex("""(?:(\d{1,2}):)?(\d{2}):(\d{2})\.(\d{3})"""), delayMs, '.')
        MimeTypes.TEXT_SSA -> shiftAss(text, delayMs)
        else -> text
    }

    private fun shiftCues(text: String, re: Regex, delay: Long, sep: Char): String =
        text.lineSequence().joinToString("\n") { line ->
            if ("-->" !in line) line else re.replace(line) { m ->
                val h = m.groupValues[1].toLongOrNull() ?: 0
                val total = (((h * 60 + m.groupValues[2].toLong()) * 60 + m.groupValues[3].toLong()) * 1000 +
                    m.groupValues[4].toLong() + delay).coerceAtLeast(0)
                "%02d:%02d:%02d%c%03d".format(total / 3_600_000, total / 60_000 % 60, total / 1000 % 60, sep, total % 1000)
            }
        }

    private val assTime = Regex("""(\d+):(\d{2}):(\d{2})\.(\d{2})""")

    private fun shiftAss(text: String, delay: Long): String = text.lineSequence().joinToString("\n") { line ->
        if (!line.startsWith("Dialogue:")) return@joinToString line
        val parts = line.split(",", limit = 10).toMutableList()
        if (parts.size < 10) return@joinToString line
        for (i in 1..2) {
            parts[i] = assTime.replace(parts[i]) { m ->
                val total = (((m.groupValues[1].toLong() * 60 + m.groupValues[2].toLong()) * 60 + m.groupValues[3].toLong()) * 1000 +
                    m.groupValues[4].toLong() * 10 + delay).coerceAtLeast(0)
                "%d:%02d:%02d.%02d".format(total / 3_600_000, total / 60_000 % 60, total / 1000 % 60, total % 1000 / 10)
            }
        }
        parts.joinToString(",")
    }

    fun decode(b: ByteArray): String {
        if (b.size >= 3 && b[0] == 0xEF.toByte() && b[1] == 0xBB.toByte() && b[2] == 0xBF.toByte()) {
            return String(b, 3, b.size - 3, Charsets.UTF_8)
        }
        if (b.size >= 2 && b[0] == 0xFF.toByte() && b[1] == 0xFE.toByte()) return String(b, 2, b.size - 2, Charsets.UTF_16LE)
        if (b.size >= 2 && b[0] == 0xFE.toByte() && b[1] == 0xFF.toByte()) return String(b, 2, b.size - 2, Charsets.UTF_16BE)
        strict(b, Charsets.UTF_8)?.let { return it }
        for (name in listOf("windows-1251", "windows-1250", "windows-1252")) {
            val cs = runCatching { Charset.forName(name) }.getOrNull() ?: continue
            return String(b, cs)
        }
        return String(b, Charsets.ISO_8859_1)
    }

    private fun strict(b: ByteArray, cs: Charset): String? = try {
        cs.newDecoder().onMalformedInput(CodingErrorAction.REPORT).onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(b)).toString()
    } catch (_: CharacterCodingException) {
        null
    }

    fun cleanCache(context: Context) {
        context.cacheDir.listFiles { f -> f.name.startsWith("sub_") }?.forEach { it.delete() }
    }
}

/** Доступ к файлам для автоподбора: на Android 11+ это «Доступ ко всем файлам», раньше — обычное разрешение. */
object FilesAccess {
    fun has(context: Context): Boolean =
        if (Build.VERSION.SDK_INT >= 30) Environment.isExternalStorageManager()
        else ContextCompat.checkSelfPermission(context, Manifest.permission.READ_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED

    /** Intent системного экрана разрешения; на Android ≤10 — null (нужен обычный запрос). */
    fun settingsIntent(context: Context): Intent? {
        if (Build.VERSION.SDK_INT < 30) return null
        return Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${context.packageName}"))
    }
}

/** Ищет рядом с видео файлы субтитров с тем же именем (и в папках Subs / Subtitles). */
object SubtitleFinder {
    private fun videoFile(context: Context, uri: Uri): File? {
        val path = when (uri.scheme) {
            "file" -> uri.path
            "content" -> runCatching {
                context.contentResolver.query(uri, arrayOf(MediaStore.MediaColumns.DATA), null, null, null)?.use { c ->
                    if (c.moveToFirst()) c.getString(0) else null
                }
            }.getOrNull()
            else -> null
        } ?: return null
        return File(path).takeIf { it.isFile }
    }

    /** Возвращает подготовленные субтитры и индекс выбираемых по умолчанию (по языку устройства). */
    fun find(context: Context, video: Uri): Pair<List<SubtitleFile>, Int> {
        val file = videoFile(context, video) ?: return emptyList<SubtitleFile>() to -1
        val base = file.nameWithoutExtension.lowercase()
        val dirs = listOfNotNull(file.parentFile) + listOf("Subs", "Subtitles", "Sub", "subs", "subtitles")
            .mapNotNull { file.parentFile?.resolve(it)?.takeIf { d -> d.isDirectory } }
        val found = dirs.flatMap { d -> d.listFiles()?.toList().orEmpty() }
            .filter { it.isFile && it.extension.lowercase() in Subtitles.extensions && it.name.lowercase().startsWith(base) }
            .sortedBy { it.name }
            .take(12)
        val subs = found.mapNotNull { Subtitles.prepare(context, it.toUri()) }
        if (subs.isEmpty()) return subs to -1
        val loc = Locale.getDefault()
        val words = setOf(loc.language, loc.isO3Language, loc.getDisplayLanguage(Locale.ENGLISH).lowercase(), loc.getDisplayLanguage(loc).lowercase())
        val pick = subs.indexOfFirst { s ->
            s.label.lowercase().removeSuffix("." + s.label.substringAfterLast('.').lowercase())
                .split('.', '_', '-', ' ', '(', ')', '[', ']').any { it in words }
        }
        return subs to if (pick >= 0) pick else 0
    }
}
