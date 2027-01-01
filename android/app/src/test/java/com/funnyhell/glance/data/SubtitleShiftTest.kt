package com.funnyhell.glance.data

import androidx.media3.common.MimeTypes
import org.junit.Assert.assertEquals
import org.junit.Test

class SubtitleShiftTest {
    @Test fun srtForwardAndBackward() {
        val src = "1\n00:00:01,000 --> 00:00:03,500\nПривет 00:00:09,000\n\n2\n01:00:00,250 --> 01:00:02,000\nX\n"
        val fwd = Subtitles.shiftText(src, MimeTypes.APPLICATION_SUBRIP, 1500)
        assertEquals("1\n00:00:02,500 --> 00:00:05,000\nПривет 00:00:09,000\n\n2\n01:00:01,750 --> 01:00:03,500\nX\n", fwd)
        val back = Subtitles.shiftText(src, MimeTypes.APPLICATION_SUBRIP, -2000)
        assertEquals("1\n00:00:00,000 --> 00:00:01,500\nПривет 00:00:09,000\n\n2\n00:59:58,250 --> 01:00:00,000\nX\n", back)
    }

    @Test fun vttWithAndWithoutHours() {
        val src = "WEBVTT\n\n00:01.000 --> 00:03.500\nA\n\n01:00:00.000 --> 01:00:01.000\nB\n"
        val out = Subtitles.shiftText(src, MimeTypes.TEXT_VTT, 500)
        assertEquals("WEBVTT\n\n00:00:01.500 --> 00:00:04.000\nA\n\n01:00:00.500 --> 01:00:01.500\nB\n", out)
    }

    @Test fun assDialogueOnly() {
        val src = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n" +
            "Dialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,Привет, мир 0:00:09.00\n"
        val out = Subtitles.shiftText(src, MimeTypes.TEXT_SSA, 1000)
        assertEquals(src.replace("0:00:01.00,0:00:02.50", "0:00:02.00,0:00:03.50"), out)
    }

    @Test fun decodeDetectsCp1251() {
        val bytes = "Привет".toByteArray(charset("windows-1251"))
        assertEquals("Привет", Subtitles.decode(bytes))
        assertEquals("Привет", Subtitles.decode("Привет".toByteArray(Charsets.UTF_8)))
    }
}
