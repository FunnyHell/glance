package com.funnyhell.glance.ui

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.positionChange
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.math.abs

/** Что делает жест; реализация лежит в PlayerScreen. */
interface PlayerGestureHandler {
    val locked: Boolean
    fun onTap(pos: Offset)
    fun onLongPressStart()
    fun onLongPressEnd()
    fun onSeekStart()
    fun onSeekDrag(totalDx: Float)
    fun onSeekEnd()
    fun onBrightness(deltaFraction: Float)
    fun onVolume(deltaFraction: Float)
    fun onAdjustEnd()
    fun onTransform(zoom: Float, pan: Offset)
}

private enum class G { NONE, SEEK, BRIGHTNESS, VOLUME, ZOOM, LONG, IGNORE }

/**
 * Один обработчик вместо нескольких конфликтующих: касание, долгое нажатие (2×), горизонтальная перемотка,
 * вертикальные яркость (слева) и громкость (справа), щипок для масштаба. Когда интерфейс заблокирован,
 * работает только касание.
 */
suspend fun PointerInputScope.detectPlayerGestures(h: PlayerGestureHandler) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        val slop = viewConfiguration.touchSlop
        val longMs = viewConfiguration.longPressTimeoutMillis
        val startedAt = System.currentTimeMillis()
        val w = size.width.toFloat()
        val ht = size.height.toFloat()
        // Жесты у самых краёв отдаём системе (навигация жестами).
        val edge = down.position.x < 24f || down.position.x > w - 24f
        var mode = if (edge) G.IGNORE else G.NONE
        var accX = 0f
        var accY = 0f
        var last = down.position

        while (true) {
            val ev = if (mode == G.NONE && !h.locked) {
                withTimeoutOrNull((longMs - (System.currentTimeMillis() - startedAt)).coerceAtLeast(1)) {
                    awaitPointerEvent()
                }
            } else {
                awaitPointerEvent()
            }
            if (ev == null) {
                mode = G.LONG
                h.onLongPressStart()
                continue
            }
            val pressed = ev.changes.filter { it.pressed }
            if (pressed.isEmpty()) {
                when (mode) {
                    G.NONE -> h.onTap(down.position)
                    G.SEEK -> h.onSeekEnd()
                    G.BRIGHTNESS, G.VOLUME -> h.onAdjustEnd()
                    G.LONG -> h.onLongPressEnd()
                    else -> {}
                }
                ev.changes.forEach { it.consume() }
                break
            }
            if (h.locked || mode == G.IGNORE) continue

            if (pressed.size >= 2 && mode != G.ZOOM) {
                when (mode) {
                    G.SEEK -> h.onSeekEnd()
                    G.BRIGHTNESS, G.VOLUME -> h.onAdjustEnd()
                    G.LONG -> h.onLongPressEnd()
                    else -> {}
                }
                mode = G.ZOOM
            }
            if (mode == G.ZOOM) {
                val z = ev.calculateZoom()
                val p = ev.calculatePan()
                if (z != 1f || p != Offset.Zero) h.onTransform(z, p)
                ev.changes.forEach { it.consume() }
                continue
            }
            if (mode == G.LONG) continue

            val c = ev.changes.firstOrNull { it.id == down.id } ?: continue
            val d = c.position - last
            last = c.position
            accX += d.x
            accY += d.y
            when (mode) {
                G.NONE -> if (abs(accX) > slop || abs(accY) > slop) {
                    mode = when {
                        abs(accX) > abs(accY) -> G.SEEK.also { h.onSeekStart() }
                        down.position.x < w / 2 -> G.BRIGHTNESS
                        else -> G.VOLUME
                    }
                    if (mode == G.SEEK) h.onSeekDrag(accX)
                    if (mode == G.BRIGHTNESS) h.onBrightness(-accY / ht * 1.3f)
                    if (mode == G.VOLUME) h.onVolume(-accY / ht * 1.3f)
                    c.consume()
                }
                G.SEEK -> { h.onSeekDrag(accX); c.consume() }
                G.BRIGHTNESS -> { h.onBrightness(-d.y / ht * 1.3f); c.consume() }
                G.VOLUME -> { h.onVolume(-d.y / ht * 1.3f); c.consume() }
                else -> {}
            }
            if (c.positionChange() != Offset.Zero && mode != G.NONE) c.consume()
        }
    }
}
