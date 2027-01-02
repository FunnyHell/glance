package com.funnyhell.glance.ui

import android.view.LayoutInflater
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.AspectRatio
import androidx.compose.material.icons.rounded.Audiotrack
import androidx.compose.material.icons.rounded.BrightnessMedium
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.LockOpen
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PictureInPictureAlt
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.ScreenRotation
import androidx.compose.material.icons.rounded.SkipNext
import androidx.compose.material.icons.rounded.SkipPrevious
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material.icons.rounded.Subtitles
import androidx.compose.material.icons.rounded.VolumeUp
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Bookmarks
import androidx.compose.material.icons.rounded.Forward10
import androidx.compose.material.icons.rounded.KeyboardDoubleArrowLeft
import androidx.compose.material.icons.rounded.KeyboardDoubleArrowRight
import androidx.compose.material.icons.rounded.Replay10
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.ui.geometry.Size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.util.UnstableApi
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import androidx.media3.ui.SubtitleView
import com.funnyhell.glance.R
import com.funnyhell.glance.data.LockAction
import com.funnyhell.glance.data.Prefs
import com.funnyhell.glance.data.formatTime
import com.funnyhell.glance.player.PlayerController
import com.funnyhell.glance.player.TrackOption
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

enum class AspectMode(val title: String, val hint: String) {
    FIT("По размеру экрана", "Вписать целиком, с полосами"),
    CROP("Обрезать по экрану", "Заполнить экран, края обрезаются"),
    STRETCH("Растянуть", "Заполнить экран, картинка деформируется"),
    ORIGINAL("Оригинальный размер", "1 пиксель видео = 1 пиксель экрана"),
    ORIGINAL_FIT("Оригинал, вписать в экран", "Как оригинал, но большое уменьшается до экрана"),
}

/** Всё, что плееру нужно от системы: яркость, громкость, ориентация, окно-картинка. */
interface SystemControls {
    var brightness: Float
    val volumeMax: Int
    var volume: Int
    fun toggleOrientation()
    fun enterPip()
}

private sealed interface Hud {
    data class Bright(val v: Float) : Hud
    data class Vol(val v: Float) : Hud
    data class Seek(val target: Long, val delta: Long, val start: Long, val duration: Long) : Hud
    data object Fast : Hud
    data class Skip(val forward: Boolean) : Hud
}

private enum class Panel { NONE, AUDIO, SUBS, SPEED, ASPECT, CHAPTERS }

@androidx.annotation.OptIn(UnstableApi::class)
@Composable
fun PlayerScreen(
    controller: PlayerController,
    prefs: Prefs,
    system: SystemControls,
    title: String,
    hasPrev: Boolean,
    hasNext: Boolean,
    inPip: Boolean,
    onPrev: () -> Unit,
    onNext: () -> Unit,
    onBack: () -> Unit,
    needsFilesAccess: Boolean,
    onRequestFilesAccess: () -> Unit,
    onPickSubtitle: () -> Unit,
    onPickAudio: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var aspect by remember { mutableStateOf(AspectMode.entries[prefs.aspect.coerceIn(0, AspectMode.entries.size - 1)]) }
    var subScale by remember { mutableFloatStateOf(prefs.subtitleScale) }
    var userZoom by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    var controlsVisible by remember { mutableStateOf(true) }
    var locked by remember { mutableStateOf(false) }
    var unlockVisible by remember { mutableStateOf(false) }
    var panel by remember { mutableStateOf(Panel.NONE) }
    var hud by remember { mutableStateOf<Hud?>(null) }
    var scrubbing by remember { mutableStateOf<Float?>(null) }
    var interaction by remember { mutableIntStateOf(0) }
    var accessDismissed by remember { mutableStateOf(false) }
    val lockActions = remember(locked) { prefs.lockActions }

    var brightness by remember { mutableFloatStateOf(system.brightness) }
    var volumeF by remember { mutableFloatStateOf(system.volume.toFloat() / system.volumeMax) }
    var seekStart by remember { mutableStateOf(0L) }
    var seekTarget by remember { mutableStateOf(0L) }
    var savedSpeed by remember { mutableFloatStateOf(1f) }
    var hudJob by remember { mutableStateOf<Job?>(null) }
    var tapJob by remember { mutableStateOf<Job?>(null) }
    var lastTap by remember { mutableStateOf(0L to Offset.Zero) }

    fun touch() { interaction++ }
    fun flashHud(h: Hud, ms: Long = 900) {
        hud = h
        hudJob?.cancel()
        hudJob = scope.launch { delay(ms); hud = null }
    }

    // Позиция.
    LaunchedEffect(controller) {
        while (true) {
            controller.refreshPosition()
            delay(250)
        }
    }
    // Автоскрытие интерфейса.
    LaunchedEffect(interaction, controlsVisible, controller.isPlaying, panel, scrubbing) {
        if (controlsVisible && controller.isPlaying && panel == Panel.NONE && scrubbing == null) {
            delay(4000)
            controlsVisible = false
        }
    }
    LaunchedEffect(controller.resumedFrom) {
        if (controller.resumedFrom != null) { delay(8000); controller.resumedFrom = null }
    }
    LaunchedEffect(unlockVisible, interaction) {
        if (unlockVisible) { delay(2500); unlockVisible = false }
    }

    BackHandler(enabled = locked || panel != Panel.NONE) {
        if (locked) { unlockVisible = true } else panel = Panel.NONE
    }

    val handler = remember {
        object : PlayerGestureHandler {
            override val locked: Boolean get() = locked

            override fun onTap(pos: Offset) {
                if (locked) { unlockVisible = !unlockVisible; touch(); return }
                if (panel != Panel.NONE) { panel = Panel.NONE; return }
                val now = System.currentTimeMillis()
                val (t, p) = lastTap
                if (now - t < 300 && abs(pos.x - p.x) < 120) {
                    tapJob?.cancel()
                    lastTap = 0L to Offset.Zero
                    doubleTap(pos)
                } else {
                    lastTap = now to pos
                    tapJob?.cancel()
                    tapJob = scope.launch {
                        delay(300)
                        controlsVisible = !controlsVisible
                        touch()
                    }
                }
            }

            fun doubleTap(pos: Offset) {
                val third = containerWidth / 3f
                when {
                    pos.x < third -> { controller.seekBy(-10_000); flashHud(Hud.Skip(false)) }
                    pos.x > 2 * third -> { controller.seekBy(10_000); flashHud(Hud.Skip(true)) }
                    else -> controller.togglePlay()
                }
            }

            override fun onLongPressStart() {
                savedSpeed = controller.speed
                controller.changeSpeed(2f)
                hudJob?.cancel()
                hud = Hud.Fast
            }

            override fun onLongPressEnd() {
                controller.changeSpeed(savedSpeed)
                hud = null
            }

            override fun onSeekStart() {
                seekStart = controller.player.currentPosition
                seekTarget = seekStart
                tapJob?.cancel()
            }

            override fun onSeekDrag(totalDx: Float) {
                val dur = controller.durationMs
                if (dur <= 0) return
                val span = min(dur, 150_000L).toFloat()
                seekTarget = (seekStart + totalDx / containerWidth * span).toLong().coerceIn(0, dur)
                hudJob?.cancel()
                hud = Hud.Seek(seekTarget, seekTarget - seekStart, seekStart, dur)
            }

            override fun onSeekEnd() {
                controller.seekTo(seekTarget)
                hudJob?.cancel()
                hudJob = scope.launch { delay(600); hud = null }
            }

            override fun onBrightness(deltaFraction: Float) {
                if (hud !is Hud.Bright) brightness = system.brightness
                brightness = (brightness + deltaFraction).coerceIn(0f, 1f)
                system.brightness = brightness
                hudJob?.cancel()
                hud = Hud.Bright(brightness)
            }

            override fun onVolume(deltaFraction: Float) {
                if (hud !is Hud.Vol) volumeF = system.volume.toFloat() / system.volumeMax
                volumeF = (volumeF + deltaFraction).coerceIn(0f, 1f)
                system.volume = (volumeF * system.volumeMax).roundToInt()
                hudJob?.cancel()
                hud = Hud.Vol(volumeF)
            }

            override fun onAdjustEnd() {
                hudJob?.cancel()
                hudJob = scope.launch { delay(700); hud = null }
            }

            override fun onTransform(zoom: Float, pan0: Offset) {
                userZoom = (userZoom * zoom).coerceIn(1f, 8f)
                pan = if (userZoom <= 1.001f) Offset.Zero else pan + pan0
                hudJob?.cancel()
                hud = null
            }
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black)) {
        val cw = constraints.maxWidth.toFloat()
        val ch = constraints.maxHeight.toFloat()
        containerWidth = cw

        // Геометрия видео.
        val vw = controller.videoWidth
        val vh = controller.videoHeight
        val fit = if (vw > 0 && vh > 0) min(cw / vw, ch / vh) else 1f
        val origFactor = when (aspect) {
            AspectMode.ORIGINAL -> 1f / fit
            AspectMode.ORIGINAL_FIT -> if (fit >= 1f) 1f / fit else 1f
            else -> 1f
        }
        val s = origFactor * userZoom
        val contentW = if (aspect == AspectMode.CROP || aspect == AspectMode.STRETCH) cw else vw * fit
        val contentH = if (aspect == AspectMode.CROP || aspect == AspectMode.STRETCH) ch else vh * fit
        val maxPanX = max(0f, (contentW * s - cw) / 2)
        val maxPanY = max(0f, (contentH * s - ch) / 2)
        val panX = pan.x.coerceIn(-maxPanX, maxPanX)
        val panY = pan.y.coerceIn(-maxPanY, maxPanY)

        val ctx = LocalContext.current
        AndroidView(
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer {
                    scaleX = s
                    scaleY = s
                    translationX = panX
                    translationY = panY
                },
            factory = {
                (LayoutInflater.from(ctx).inflate(R.layout.video_surface, null) as PlayerView).also {
                    it.player = controller.player
                }
            },
            update = { v ->
                v.resizeMode = when (aspect) {
                    AspectMode.CROP -> AspectRatioFrameLayout.RESIZE_MODE_ZOOM
                    AspectMode.STRETCH -> AspectRatioFrameLayout.RESIZE_MODE_FILL
                    else -> AspectRatioFrameLayout.RESIZE_MODE_FIT
                }
                v.subtitleView?.apply {
                    setFractionalTextSize(SubtitleView.DEFAULT_TEXT_SIZE_FRACTION * subScale)
                    setBottomPaddingFraction(if (controlsVisible && !locked) 0.16f else SubtitleView.DEFAULT_BOTTOM_PADDING_FRACTION)
                }
            },
        )

        // Слой жестов.
        Box(Modifier.fillMaxSize().pointerInput(Unit) { detectPlayerGestures(handler) })

        if (controller.buffering && controller.error == null) {
            CircularProgressIndicator(Modifier.align(Alignment.Center).size(48.dp), color = Color.White)
        }

        controller.error?.let { e ->
            Column(
                Modifier.align(Alignment.Center).padding(32.dp).clip(RoundedCornerShape(16.dp))
                    .background(Color(0xCC000000)).padding(20.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text("Не удалось воспроизвести", color = Color.White, fontWeight = FontWeight.SemiBold)
                Spacer(Modifier.height(6.dp))
                Text(e, color = Color(0xFFBBBBBB), fontSize = 12.sp, maxLines = 4, overflow = TextOverflow.Ellipsis)
            }
        }

        HudOverlay(hud, Modifier.align(Alignment.Center))

        if (!inPip) {
            // Кнопка разблокировки.
            AnimatedVisibility(
                visible = locked && unlockVisible,
                modifier = Modifier.align(Alignment.CenterStart).safeDrawingPadding().padding(12.dp),
                enter = fadeIn(), exit = fadeOut(),
            ) {
                RoundButton(Icons.Rounded.Lock, "Разблокировать") { locked = false; controlsVisible = true; touch() }
            }
            AnimatedVisibility(
                visible = locked && unlockVisible,
                modifier = Modifier.align(Alignment.BottomCenter).safeDrawingPadding().padding(bottom = 24.dp),
                enter = fadeIn(), exit = fadeOut(),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                    lockActions.forEach { a ->
                        val hasCh = controller.chapters.isNotEmpty()
                        when (a) {
                            LockAction.PLAY_PAUSE -> RoundButton(if (controller.isPlaying) Icons.Rounded.Pause else Icons.Rounded.PlayArrow, a.title) { controller.togglePlay(); touch() }
                            LockAction.SEEK_BACK -> RoundButton(Icons.Rounded.Replay10, a.title) { controller.seekBy(-10_000); touch() }
                            LockAction.SEEK_FORWARD -> RoundButton(Icons.Rounded.Forward10, a.title) { controller.seekBy(10_000); touch() }
                            LockAction.PREV -> if (hasPrev) RoundButton(Icons.Rounded.SkipPrevious, a.title) { onPrev() }
                            LockAction.NEXT -> if (hasNext) RoundButton(Icons.Rounded.SkipNext, a.title) { onNext() }
                            LockAction.CHAPTER_PREV -> if (hasCh) RoundButton(Icons.Rounded.KeyboardDoubleArrowLeft, a.title) { controller.prevChapter(); touch() }
                            LockAction.CHAPTER_NEXT -> if (hasCh) RoundButton(Icons.Rounded.KeyboardDoubleArrowRight, a.title) { controller.nextChapter(); touch() }
                            LockAction.ROTATE -> RoundButton(Icons.Rounded.ScreenRotation, a.title) { system.toggleOrientation(); touch() }
                        }
                    }
                }
            }

            // Плашки: продолжение просмотра и запрос доступа к файлам для автоподбора субтитров.
            Column(Modifier.align(Alignment.TopCenter).safeDrawingPadding().padding(top = 56.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                controller.resumedFrom?.let { from ->
                    Banner("Продолжено с ${formatTime(from)}") {
                        BannerAction("С начала") { controller.seekTo(0); controller.resumedFrom = null }
                        BannerAction("−30 с") { controller.seekBy(-30_000); controller.resumedFrom = null }
                        BannerAction("−2 мин") { controller.seekBy(-120_000); controller.resumedFrom = null }
                    }
                }
                if (needsFilesAccess && !accessDismissed) {
                    Banner("Для автоподбора субтитров нужен доступ к файлам") {
                        BannerAction("Разрешить") { onRequestFilesAccess() }
                        BannerAction("Позже") { accessDismissed = true }
                    }
                }
            }

            AnimatedVisibility(visible = controlsVisible && !locked, enter = fadeIn(), exit = fadeOut()) {
                Box(Modifier.fillMaxSize().safeDrawingPadding()) {
                    TopBar(
                        title = title,
                        onBack = onBack,
                        onPip = system::enterPip,
                        onRotate = system::toggleOrientation,
                        modifier = Modifier.align(Alignment.TopCenter),
                    )
                    BottomBar(
                        controller = controller,
                        scrubbing = scrubbing,
                        onScrub = { scrubbing = it; touch() },
                        onScrubDone = {
                            scrubbing?.let { controller.seekTo((it * controller.durationMs).toLong()) }
                            scrubbing = null
                        },
                        hasPrev = hasPrev, hasNext = hasNext,
                        onPrev = onPrev, onNext = onNext,
                        aspect = aspect,
                        onAspect = { panel = Panel.ASPECT },
                        onAudio = { panel = Panel.AUDIO },
                        onSubs = { panel = Panel.SUBS },
                        onSpeed = { panel = Panel.SPEED },
                        onChapters = { panel = Panel.CHAPTERS },
                        modifier = Modifier.align(Alignment.BottomCenter),
                    )
                    // Блокировка — сбоку, на месте кнопки разблокировки, чтобы не сдвигать ряд управления.
                    Box(Modifier.align(Alignment.CenterStart).padding(start = 12.dp)) {
                        RoundButton(Icons.Rounded.LockOpen, "Заблокировать") {
                            locked = true; controlsVisible = false; unlockVisible = true; touch()
                        }
                    }
                }
            }

            Box(Modifier.fillMaxSize().safeDrawingPadding()) {
                when (panel) {
                    Panel.NONE -> {}
                    Panel.ASPECT -> SidePanel("Масштаб видео", { panel = Panel.NONE }) {
                        AspectMode.entries.forEach { m ->
                            ChoiceRow(m.title, m.hint, aspect == m) {
                                aspect = m; prefs.aspect = m.ordinal; userZoom = 1f; pan = Offset.Zero
                            }
                        }
                        if (userZoom > 1f) {
                            TextButton(onClick = { userZoom = 1f; pan = Offset.Zero }) { Text("Сбросить щипок (×%.1f)".format(userZoom)) }
                        }
                    }
                    Panel.SPEED -> SidePanel("Скорость", { panel = Panel.NONE }) {
                        listOf(0.25f, 0.5f, 0.75f, 1f, 1.25f, 1.5f, 1.75f, 2f, 3f).forEach { sp ->
                            ChoiceRow("×$sp".replace(".0", ""), null, abs(controller.speed - sp) < 0.01f) { controller.changeSpeed(sp) }
                        }
                    }
                    Panel.CHAPTERS -> SidePanel("Метки", { panel = Panel.NONE }) {
                        val cur = controller.chapterIndex(controller.positionMs)
                        controller.chapters.forEachIndexed { i, c ->
                            ChoiceRow(c.title, formatTime(c.startMs), i == cur) { controller.seekTo(c.startMs) }
                        }
                    }
                    Panel.AUDIO -> SidePanel("Звуковая дорожка", { panel = Panel.NONE }) {
                        if (controller.audioTracks.isEmpty()) Text("Дорожек нет", color = Color.Gray, modifier = Modifier.padding(12.dp))
                        controller.audioTracks.forEach { t -> TrackRow(t) { controller.selectTrack(t) } }
                        TextButton(onClick = onPickAudio) {
                            Icon(Icons.Rounded.Add, null); Spacer(Modifier.width(6.dp)); Text("Добавить звук из файла…")
                        }
                    }
                    Panel.SUBS -> SidePanel("Субтитры", { panel = Panel.NONE }) {
                        ChoiceRow("Выключены", null, !controller.textEnabled) { controller.disableSubtitles() }
                        controller.textTracks.forEach { t -> TrackRow(t) { controller.selectTrack(t) } }
                        TextButton(onClick = onPickSubtitle) {
                            Icon(Icons.Rounded.Add, null); Spacer(Modifier.width(6.dp)); Text("Открыть файл субтитров…")
                        }
                        Text(
                            "Задержка: %+.1f с".format(controller.subDelayMs / 1000f),
                            color = if (controller.hasExternalSubs) Color.White else Color.Gray,
                            modifier = Modifier.padding(start = 12.dp, top = 8.dp),
                        )
                        Row(Modifier.padding(horizontal = 4.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                            val on = controller.hasExternalSubs
                            TextButton(onClick = { controller.shiftSubtitles(-500) }, enabled = on) { Text("−0.5") }
                            TextButton(onClick = { controller.shiftSubtitles(-100) }, enabled = on) { Text("−0.1") }
                            TextButton(onClick = { controller.shiftSubtitles(100) }, enabled = on) { Text("+0.1") }
                            TextButton(onClick = { controller.shiftSubtitles(500) }, enabled = on) { Text("+0.5") }
                            TextButton(onClick = { controller.shiftSubtitles(0, reset = true) }, enabled = on && controller.subDelayMs != 0L) { Text("0") }
                        }
                        Text("Сдвиг работает для файлов субтитров, встроенные дорожки не сдвигаются.", color = Color(0xFF999999), fontSize = 11.sp, modifier = Modifier.padding(horizontal = 12.dp))
                        Text("Размер текста: ${(subScale * 100).roundToInt()}%", color = Color.White, modifier = Modifier.padding(start = 12.dp, top = 8.dp))
                        Slider(
                            value = subScale,
                            onValueChange = { subScale = it; prefs.subtitleScale = it },
                            valueRange = 0.5f..2.5f,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                        Text("Поддерживаются SRT, VTT, ASS/SSA, TTML. Кодировка (в т.ч. windows-1251) определяется автоматически.",
                            color = Color(0xFF999999), fontSize = 11.sp, modifier = Modifier.padding(12.dp))
                    }
                }
            }
        }
    }
}

// Ширина контейнера нужна обработчику жестов, который создаётся один раз.
private var containerWidth: Float = 1f

@Composable
private fun TopBar(title: String, onBack: () -> Unit, onPip: () -> Unit, onRotate: () -> Unit, modifier: Modifier) {
    Row(
        modifier.fillMaxWidth()
            .background(Brush.verticalGradient(listOf(Color(0xCC000000), Color.Transparent)))
            .padding(horizontal = 8.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Назад", tint = Color.White) }
        Text(title, color = Color.White, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        IconButton(onClick = onRotate) { Icon(Icons.Rounded.ScreenRotation, "Повернуть", tint = Color.White) }
        IconButton(onClick = onPip) { Icon(Icons.Rounded.PictureInPictureAlt, "Картинка в картинке", tint = Color.White) }
    }
}

@androidx.annotation.OptIn(UnstableApi::class)
@Composable
private fun BottomBar(
    controller: PlayerController,
    scrubbing: Float?,
    onScrub: (Float) -> Unit,
    onScrubDone: () -> Unit,
    hasPrev: Boolean, hasNext: Boolean,
    onPrev: () -> Unit, onNext: () -> Unit,
    aspect: AspectMode,
    onAspect: () -> Unit, onAudio: () -> Unit, onSubs: () -> Unit,
    onSpeed: () -> Unit, onChapters: () -> Unit,
    modifier: Modifier,
) {
    val dur = controller.durationMs
    val frac = scrubbing ?: if (dur > 0) (controller.positionMs.toFloat() / dur).coerceIn(0f, 1f) else 0f
    Column(
        modifier.fillMaxWidth()
            .background(Brush.verticalGradient(listOf(Color.Transparent, Color(0xD9000000))))
            .padding(horizontal = 12.dp).padding(top = 16.dp, bottom = 4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(formatTime(if (scrubbing != null) (scrubbing * dur).toLong() else controller.positionMs), color = Color.White, fontSize = 12.sp)
            Box(Modifier.weight(1f).padding(horizontal = 8.dp)) {
                Slider(
                    value = frac,
                    onValueChange = onScrub,
                    onValueChangeFinished = onScrubDone,
                    enabled = dur > 0,
                    modifier = Modifier.fillMaxWidth(),
                    colors = SliderDefaults.colors(thumbColor = Color.White, activeTrackColor = MaterialTheme.colorScheme.primary),
                )
                if (dur > 0 && controller.chapters.isNotEmpty()) {
                    Canvas(Modifier.matchParentSize().padding(horizontal = 10.dp)) {
                        controller.chapters.forEach { c ->
                            if (c.startMs <= 0) return@forEach
                            val x = size.width * (c.startMs.toFloat() / dur)
                            drawRect(Color(0xFFFFD54F), androidx.compose.ui.geometry.Offset(x - 1.5f, size.height / 2 - 7f), Size(3f, 14f))
                        }
                    }
                }
            }
            Text(formatTime(dur), color = Color.White, fontSize = 12.sp)
        }
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val hasCh = controller.chapters.isNotEmpty()
            IconButton(onClick = onPrev, enabled = hasPrev, modifier = Modifier.size(44.dp)) {
                Icon(Icons.Rounded.SkipPrevious, "Предыдущее видео", tint = if (hasPrev) Color.White else Color(0x55FFFFFF))
            }
            if (hasCh) IconButton(onClick = controller::prevChapter, modifier = Modifier.size(44.dp)) {
                Icon(Icons.Rounded.KeyboardDoubleArrowLeft, "Предыдущая метка", tint = Color(0xFFFFD54F))
            }
            RoundButton(if (controller.isPlaying) Icons.Rounded.Pause else Icons.Rounded.PlayArrow, "Пауза / воспроизведение", 56) {
                controller.togglePlay()
            }
            if (hasCh) IconButton(onClick = controller::nextChapter, modifier = Modifier.size(44.dp)) {
                Icon(Icons.Rounded.KeyboardDoubleArrowRight, "Следующая метка", tint = Color(0xFFFFD54F))
            }
            IconButton(onClick = onNext, enabled = hasNext, modifier = Modifier.size(44.dp)) {
                Icon(Icons.Rounded.SkipNext, "Следующее видео", tint = if (hasNext) Color.White else Color(0x55FFFFFF))
            }
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
            ChipButton(Icons.Rounded.AspectRatio, aspect.title.substringBefore(',').take(18), onAspect)
            ChipButton(Icons.Rounded.Audiotrack, "Звук", onAudio)
            ChipButton(Icons.Rounded.Subtitles, "Субтитры", onSubs)
            if (controller.chapters.isNotEmpty()) ChipButton(Icons.Rounded.Bookmarks, "Метки", onChapters)
            ChipButton(Icons.Rounded.Speed, "×" + "%.2f".format(controller.speed).trimEnd('0').trimEnd('.'), onSpeed)
        }
    }
}

@Composable
private fun ChipButton(icon: ImageVector, label: String, onClick: () -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(50)).clickable(onClick = onClick).padding(horizontal = 10.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = Color.White, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(6.dp))
        Text(label, color = Color.White, fontSize = 12.sp, maxLines = 1)
    }
}

@Composable
private fun RoundButton(icon: ImageVector, desc: String, size: Int = 48, onClick: () -> Unit) {
    Box(
        Modifier.size(size.dp).clip(CircleShape).background(Color(0x66FFFFFF)).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, desc, tint = Color.White, modifier = Modifier.size((size * 0.55f).dp)) }
}

@Composable
private fun HudOverlay(hud: Hud?, modifier: Modifier) {
    val h = hud ?: return
    Column(
        modifier.clip(RoundedCornerShape(16.dp)).background(Color(0xB3000000)).padding(horizontal = 22.dp, vertical = 14.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        when (h) {
            is Hud.Bright -> Meter(Icons.Rounded.BrightnessMedium, h.v)
            is Hud.Vol -> Meter(Icons.Rounded.VolumeUp, h.v)
            is Hud.Seek -> {
                Text(formatTime(h.target), color = Color.White, fontSize = 26.sp, fontWeight = FontWeight.SemiBold)
                val sign = if (h.delta >= 0) "+" else "−"
                Text("$sign${formatTime(abs(h.delta))}", color = Color(0xFFBBBBBB), fontSize = 14.sp)
                if (h.duration > 0) {
                    Spacer(Modifier.height(10.dp))
                    // Полоса дорожки: заливка до новой позиции, белая риска — откуда начали.
                    Box(Modifier.width(220.dp).height(6.dp).clip(CircleShape).background(Color(0x44FFFFFF))) {
                        Box(Modifier.fillMaxHeight().fillMaxWidth((h.target.toFloat() / h.duration).coerceIn(0f, 1f)).background(MaterialTheme.colorScheme.primary))
                        Box(
                            Modifier.fillMaxHeight().width(2.dp)
                                .align(Alignment.CenterStart)
                                .graphicsLayer { translationX = 220.dp.toPx() * (h.start.toFloat() / h.duration).coerceIn(0f, 1f) }
                                .background(Color.White),
                        )
                    }
                    Spacer(Modifier.height(4.dp))
                    Row(Modifier.width(220.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                        Text("00:00", color = Color(0x99FFFFFF), fontSize = 10.sp)
                        Text(formatTime(h.duration), color = Color(0x99FFFFFF), fontSize = 10.sp)
                    }
                }
            }
            Hud.Fast -> Text("×2  ⏩", color = Color.White, fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
            is Hud.Skip -> Text(if (h.forward) "+10 с  ⏩" else "⏪  −10 с", color = Color.White, fontSize = 20.sp)
        }
    }
}

@Composable
private fun Meter(icon: ImageVector, value: Float) {
    Icon(icon, null, tint = Color.White, modifier = Modifier.size(28.dp))
    Spacer(Modifier.height(8.dp))
    Box(Modifier.width(120.dp).height(6.dp).clip(CircleShape).background(Color(0x44FFFFFF))) {
        Box(Modifier.fillMaxHeight().fillMaxWidth(value.coerceIn(0f, 1f)).background(Color.White))
    }
    Spacer(Modifier.height(6.dp))
    Text("${(value * 100).roundToInt()}%", color = Color.White, fontSize = 14.sp)
}

@Composable
private fun SidePanel(title: String, onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    Box(Modifier.fillMaxSize().background(Color(0x66000000)).clickable(onClick = onDismiss)) {
        Column(
            Modifier.align(Alignment.CenterEnd).fillMaxHeight().width(340.dp)
                .background(Color(0xF2151820)).clickable(enabled = false) {}
                .verticalScroll(rememberScrollState()).padding(vertical = 8.dp),
        ) {
            Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(title, color = Color.White, fontSize = 18.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                IconButton(onClick = onDismiss) { Icon(Icons.Rounded.Close, "Закрыть", tint = Color.White) }
            }
            content()
        }
    }
}

@Composable
private fun ChoiceRow(title: String, hint: String?, selected: Boolean, enabled: Boolean = true, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled = enabled, onClick = onClick).padding(horizontal = 8.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(selected = selected, onClick = onClick, enabled = enabled)
        Column(Modifier.weight(1f)) {
            Text(title, color = if (enabled) Color.White else Color.Gray, fontSize = 15.sp)
            if (hint != null) Text(hint, color = Color(0xFF9AA0AA), fontSize = 12.sp)
        }
    }
}

@Composable
private fun TrackRow(t: TrackOption, onClick: () -> Unit) {
    ChoiceRow(t.label, if (t.supported) null else "Не поддерживается устройством", t.selected, t.supported, onClick)
}

@Composable
private fun Banner(text: String, actions: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(14.dp)).background(Color(0xE6151820)).padding(start = 14.dp, end = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, color = Color.White, fontSize = 13.sp, modifier = Modifier.padding(end = 8.dp))
        actions()
    }
}

@Composable
private fun BannerAction(text: String, onClick: () -> Unit) {
    TextButton(onClick = onClick) { Text(text, color = Color(0xFF8FB4FF), fontSize = 13.sp) }
}
