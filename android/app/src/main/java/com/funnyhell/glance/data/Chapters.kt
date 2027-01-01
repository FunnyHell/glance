package com.funnyhell.glance.data

import android.content.Context
import android.net.Uri
import java.io.FileInputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel

/** Метка (глава) внутри видео. */
data class Chapter(val startMs: Long, val title: String)

/**
 * Читает главы из контейнера: Matroska / WebM (элемент Chapters) и MP4 / M4V / MOV (Nero `chpl`).
 * ExoPlayer их не отдаёт, поэтому разбор свой, читаются только заголовки и сам блок глав.
 */
object Chapters {
    fun read(context: Context, uri: Uri): List<Chapter> {
        if (uri.scheme != "content" && uri.scheme != "file") return emptyList()
        return runCatching {
            context.contentResolver.openFileDescriptor(uri, "r")?.use { pfd -> parse(FileInputStream(pfd.fileDescriptor).channel) }
        }.getOrNull().orEmpty()
    }

    internal fun parse(ch: FileChannel): List<Chapter> {
        val head = ch.readAt(0, 12) ?: return emptyList()
        if (head.size < 8) return emptyList()
        val list = when {
            head[0] == 0x1A.toByte() && head[1] == 0x45.toByte() && head[2] == 0xDF.toByte() && head[3] == 0xA3.toByte() -> mkv(ch)
            head[4] == 'f'.code.toByte() && head[5] == 't'.code.toByte() && head[6] == 'y'.code.toByte() -> mp4(ch)
            else -> emptyList()
        }
        return list.sortedBy { it.startMs }.mapIndexed { i, c -> if (c.title.isBlank()) c.copy(title = "Глава ${i + 1}") else c }
    }

    private fun FileChannel.readAt(pos: Long, n: Int): ByteArray? {
        if (pos < 0 || n <= 0) return null
        val b = ByteBuffer.allocate(n)
        var p = pos
        while (b.hasRemaining()) {
            val r = read(b, p)
            if (r < 0) break
            p += r
        }
        if (b.position() == 0) return null
        return b.array().copyOf(b.position())
    }

    // ---------- Matroska ----------

    private class V(val value: Long, val len: Int)

    private fun vint(a: ByteArray, pos: Int, keepMarker: Boolean): V? {
        if (pos >= a.size) return null
        val first = a[pos].toInt() and 0xFF
        if (first == 0) return null
        val len = Integer.numberOfLeadingZeros(first) - 24 + 1
        if (pos + len > a.size) return null
        var v = if (keepMarker) first.toLong() else (first and (0xFF shr len)).toLong()
        var allOnes = (first and (0xFF shr len)) == (0xFF shr len)
        for (i in 1 until len) {
            val b = a[pos + i].toInt() and 0xFF
            if (b != 0xFF) allOnes = false
            v = (v shl 8) or b.toLong()
        }
        return V(if (!keepMarker && allOnes) -1 else v, len)
    }

    private const val ID_SEGMENT = 0x18538067L
    private const val ID_CHAPTERS = 0x1043A770L
    private const val ID_SEEKHEAD = 0x114D9B74L
    private const val ID_CLUSTER = 0x1F43B675L

    private fun mkv(ch: FileChannel): List<Chapter> {
        val head = ch.readAt(0, 64) ?: return emptyList()
        val id0 = vint(head, 0, true) ?: return emptyList()
        val sz0 = vint(head, id0.len, false) ?: return emptyList()
        val segPos = id0.len + sz0.len + sz0.value
        val sh = ch.readAt(segPos, 16) ?: return emptyList()
        val sid = vint(sh, 0, true) ?: return emptyList()
        if (sid.value != ID_SEGMENT) return emptyList()
        val ssz = vint(sh, sid.len, false) ?: return emptyList()
        val segData = segPos + sid.len + ssz.len

        var pos = segData
        var chaptersPos = -1L
        for (i in 0 until 64) {
            val h = ch.readAt(pos, 16) ?: break
            val id = vint(h, 0, true) ?: break
            val sz = vint(h, id.len, false) ?: break
            val data = pos + id.len + sz.len
            if (id.value == ID_CHAPTERS) { chaptersPos = pos; break }
            if (id.value == ID_CLUSTER || sz.value < 0) break
            if (id.value == ID_SEEKHEAD) {
                val body = ch.readAt(data, sz.value.coerceAtMost(8192).toInt())
                val target = if (body != null) seekTarget(body) else null
                if (target != null) { chaptersPos = segData + target; break }
            }
            pos = data + sz.value
        }
        if (chaptersPos < 0) return emptyList()
        val h = ch.readAt(chaptersPos, 16) ?: return emptyList()
        val id = vint(h, 0, true) ?: return emptyList()
        val sz = vint(h, id.len, false) ?: return emptyList()
        if (id.value != ID_CHAPTERS || sz.value <= 0 || sz.value > 4_000_000) return emptyList()
        val body = ch.readAt(chaptersPos + id.len + sz.len, sz.value.toInt()) ?: return emptyList()
        val out = ArrayList<Chapter>()
        editions(body, 0, body.size, out)
        return out
    }

    /** Позиция Chapters из SeekHead (относительно начала данных Segment). */
    private fun seekTarget(a: ByteArray): Long? {
        var p = 0
        while (p < a.size) {
            val id = vint(a, p, true) ?: return null
            val sz = vint(a, p + id.len, false) ?: return null
            val ds = p + id.len + sz.len
            val de = (ds + sz.value).toInt().coerceAtMost(a.size)
            if (id.value == 0x4DBBL) { // Seek
                var q = ds
                var seekId = 0L
                var seekPos = -1L
                while (q < de) {
                    val cid = vint(a, q, true) ?: break
                    val csz = vint(a, q + cid.len, false) ?: break
                    val cs = q + cid.len + csz.len
                    val ce = (cs + csz.value).toInt().coerceAtMost(de)
                    if (cid.value == 0x53ABL) seekId = uint(a, cs, ce)
                    if (cid.value == 0x53ACL) seekPos = uint(a, cs, ce)
                    q = ce
                }
                if (seekId == ID_CHAPTERS && seekPos >= 0) return seekPos
            }
            p = de
        }
        return null
    }

    private fun uint(a: ByteArray, s: Int, e: Int): Long {
        var v = 0L
        for (i in s until e) v = (v shl 8) or (a[i].toLong() and 0xFF)
        return v
    }

    private fun editions(a: ByteArray, s: Int, e: Int, out: MutableList<Chapter>) {
        var p = s
        while (p < e) {
            val id = vint(a, p, true) ?: return
            val sz = vint(a, p + id.len, false) ?: return
            val ds = p + id.len + sz.len
            val de = (ds + sz.value).toInt().coerceIn(ds, e)
            if (id.value == 0x45B9L && out.isEmpty()) atoms(a, ds, de, out) // EditionEntry: берём первую
            p = de
        }
    }

    private fun atoms(a: ByteArray, s: Int, e: Int, out: MutableList<Chapter>) {
        var p = s
        while (p < e) {
            val id = vint(a, p, true) ?: return
            val sz = vint(a, p + id.len, false) ?: return
            val ds = p + id.len + sz.len
            val de = (ds + sz.value).toInt().coerceIn(ds, e)
            if (id.value == 0xB6L) atom(a, ds, de, out)
            p = de
        }
    }

    private fun atom(a: ByteArray, s: Int, e: Int, out: MutableList<Chapter>) {
        var start = -1L
        var title = ""
        var hidden = false
        var enabled = true
        val nested = ArrayList<IntArray>()
        var p = s
        while (p < e) {
            val id = vint(a, p, true) ?: break
            val sz = vint(a, p + id.len, false) ?: break
            val ds = p + id.len + sz.len
            val de = (ds + sz.value).toInt().coerceIn(ds, e)
            when (id.value) {
                0x91L -> start = uint(a, ds, de) / 1_000_000
                0x98L -> hidden = uint(a, ds, de) != 0L
                0x4598L -> enabled = uint(a, ds, de) != 0L
                0x80L -> { // ChapterDisplay
                    var q = ds
                    while (q < de) {
                        val cid = vint(a, q, true) ?: break
                        val csz = vint(a, q + cid.len, false) ?: break
                        val cs = q + cid.len + csz.len
                        val ce = (cs + csz.value).toInt().coerceIn(cs, de)
                        if (cid.value == 0x85L && title.isEmpty()) title = String(a, cs, ce - cs, Charsets.UTF_8).trim('\u0000', ' ')
                        q = ce
                    }
                }
                0xB6L -> nested += intArrayOf(ds, de)
            }
            p = de
        }
        if (start >= 0 && !hidden && enabled) out += Chapter(start, title)
        nested.forEach { atom(a, it[0], it[1], out) }
    }

    // ---------- MP4 (Nero chpl) ----------

    private fun findBox(ch: FileChannel, from: Long, to: Long, type: String): LongArray? {
        var pos = from
        while (pos + 8 <= to) {
            val h = ch.readAt(pos, 16) ?: return null
            if (h.size < 8) return null
            var size = ByteBuffer.wrap(h, 0, 4).int.toLong() and 0xFFFFFFFFL
            val t = String(h, 4, 4, Charsets.ISO_8859_1)
            var hdr = 8
            if (size == 1L && h.size >= 16) { size = ByteBuffer.wrap(h, 8, 8).long; hdr = 16 }
            if (size == 0L) size = to - pos
            if (size < hdr) return null
            if (t == type) return longArrayOf(pos + hdr, (pos + size).coerceAtMost(to))
            pos += size
        }
        return null
    }

    private fun mp4(ch: FileChannel): List<Chapter> {
        val moov = findBox(ch, 0, ch.size(), "moov") ?: return emptyList()
        val udta = findBox(ch, moov[0], moov[1], "udta") ?: return emptyList()
        val chpl = findBox(ch, udta[0], udta[1], "chpl") ?: return emptyList()
        val n = (chpl[1] - chpl[0]).coerceAtMost(1_000_000).toInt()
        val a = ch.readAt(chpl[0], n) ?: return emptyList()
        var p = 4
        val version = a[0].toInt()
        if (version == 1) p += 4
        if (p >= a.size) return emptyList()
        val count = a[p++].toInt() and 0xFF
        val out = ArrayList<Chapter>()
        repeat(count) {
            if (p + 9 > a.size) return@repeat
            val t = ByteBuffer.wrap(a, p, 8).long
            p += 8
            val len = a[p++].toInt() and 0xFF
            val end = (p + len).coerceAtMost(a.size)
            out += Chapter(t / 10_000, String(a, p, end - p, Charsets.UTF_8).trim())
            p = end
        }
        return out
    }
}
