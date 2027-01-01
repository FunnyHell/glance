package com.funnyhell.glance.data

import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.RandomAccessFile

class ChaptersTest {
    private fun el(id: Long, body: ByteArray): ByteArray {
        val idBytes = id.toString(16).let { if (it.length % 2 == 1) "0$it" else it }.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        val size = body.size
        val sz = if (size < 127) byteArrayOf((0x80 or size).toByte()) else byteArrayOf((0x40 or (size shr 8)).toByte(), size.toByte())
        return idBytes + sz + body
    }

    private fun uint(v: Long): ByteArray = v.toString(16).padStart(16, '0').chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    private fun atom(startMs: Long, title: String): ByteArray =
        el(0xB6, el(0x91, uint(startMs * 1_000_000)) + el(0x80, el(0x85, title.toByteArray())))

    private fun tmp(bytes: ByteArray): RandomAccessFile {
        val f = File.createTempFile("chap", ".bin").also { it.deleteOnExit(); it.writeBytes(bytes) }
        return RandomAccessFile(f, "r")
    }

    @Test fun mkvChaptersBeforeClusters() {
        val chapters = el(0x1043A770, el(0x45B9, atom(0, "Начало") + atom(90_000, "Вторая") + atom(600_000, "")))
        val segBody = chapters + el(0x1F43B675, ByteArray(10))
        val file = el(0x1A45DFA3, ByteArray(4)) + el(0x18538067, segBody)
        val r = tmp(file)
        val list = Chapters.parse(r.channel)
        assertEquals(listOf(Chapter(0, "Начало"), Chapter(90_000, "Вторая"), Chapter(600_000, "Глава 3")), list)
    }

    @Test fun mkvChaptersFoundThroughSeekHead() {
        val filler = el(0xEC, ByteArray(40)) // Void
        val chapters = el(0x1043A770, el(0x45B9, atom(5_000, "A")))
        // SeekHead указывает на Chapters: позиция после SeekHead + filler, относительно данных Segment.
        fun seekHead(pos: Int) = el(0x114D9B74, el(0x4DBB, el(0x53AB, byteArrayOf(0x10, 0x43, 0xA7.toByte(), 0x70)) + el(0x53AC, byteArrayOf(pos.toByte()))))
        val sh = seekHead(0)
        val pos = sh.size + filler.size
        val segBody = seekHead(pos) + filler + chapters + el(0x1F43B675, ByteArray(4))
        val file = el(0x1A45DFA3, ByteArray(4)) + el(0x18538067, segBody)
        assertEquals(listOf(Chapter(5_000, "A")), Chapters.parse(tmp(file).channel))
    }

    @Test fun mp4Chpl() {
        val out = ByteArrayOutputStream()
        fun box(type: String, body: ByteArray): ByteArray {
            val n = body.size + 8
            return byteArrayOf((n shr 24).toByte(), (n shr 16).toByte(), (n shr 8).toByte(), n.toByte()) + type.toByteArray() + body
        }
        val entries = ByteArrayOutputStream()
        fun entry(t100ns: Long, title: String) {
            entries.write(t100ns.toString(16).padStart(16, '0').chunked(2).map { it.toInt(16).toByte() }.toByteArray())
            entries.write(title.toByteArray().size); entries.write(title.toByteArray())
        }
        entry(0, "Intro"); entry(3_000_000_000L, "Main") // 300 c
        val chpl = byteArrayOf(1, 0, 0, 0, 0, 0, 0, 0, 2) + entries.toByteArray()
        val moov = box("moov", box("udta", box("chpl", chpl)))
        out.write(box("ftyp", "isom0000".toByteArray())); out.write(moov)
        assertEquals(listOf(Chapter(0, "Intro"), Chapter(300_000, "Main")), Chapters.parse(tmp(out.toByteArray()).channel))
    }
}
