package com.funnyhell.glance.player

import android.content.Context
import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import android.os.Handler
import android.os.Looper
import com.funnyhell.glance.data.Chapter
import com.funnyhell.glance.data.Prefs
import com.funnyhell.glance.data.Subtitles
import com.funnyhell.glance.data.SubtitleFile
import java.util.Locale

/** Вариант дорожки для списка выбора (звук или субтитры). */
data class TrackOption(
    val group: Tracks.Group,
    val index: Int,
    val label: String,
    val selected: Boolean,
    val supported: Boolean,
)

/** Обёртка над ExoPlayer: состояние для Compose, дорожки, внешние субтитры и звук. */
@UnstableApi
class PlayerController(private val context: Context, private val prefs: Prefs) {
    val player: ExoPlayer = ExoPlayer.Builder(
        context,
        DefaultRenderersFactory(context)
            .setEnableDecoderFallback(true)
            .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_ON),
    )
        .setAudioAttributes(
            AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MOVIE).build(),
            true,
        )
        .setHandleAudioBecomingNoisy(true)
        .setSeekBackIncrementMs(10_000)
        .setSeekForwardIncrementMs(10_000)
        .build()

    private val mediaFactory = DefaultMediaSourceFactory(context)
    private val dataFactory = DefaultDataSource.Factory(context)

    var uri: Uri? = null
        private set
    var isPlaying by mutableStateOf(false)
        private set
    var buffering by mutableStateOf(false)
        private set
    var ended by mutableStateOf(false)
        private set
    var positionMs by mutableLongStateOf(0L)
    var bufferedMs by mutableLongStateOf(0L)
    var durationMs by mutableLongStateOf(0L)
        private set
    var speed by mutableFloatStateOf(1f)
        private set
    var videoWidth by mutableStateOf(0f)
        private set
    var videoHeight by mutableStateOf(0f)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var audioTracks by mutableStateOf<List<TrackOption>>(emptyList())
        private set
    var textTracks by mutableStateOf<List<TrackOption>>(emptyList())
        private set
    var textEnabled by mutableStateOf(false)
        private set
    var hasVideo by mutableStateOf(true)
        private set

    var chapters by mutableStateOf<List<Chapter>>(emptyList())
        private set
    /** Сдвиг внешних субтитров, мс (положительный — субтитры позже). */
    var subDelayMs by mutableLongStateOf(0L)
        private set
    /** Позиция, с которой продолжили просмотр; интерфейс показывает плашку и обнуляет значение. */
    var resumedFrom by mutableStateOf<Long?>(null)

    private val handler = Handler(Looper.getMainLooper())
    private var subDefault = -1
    private val externalSubs = mutableListOf<SubtitleFile>()
    private var externalAudio: Uri? = null
    private var selectExternalAudio = false

    private val listener = object : Player.Listener {
        override fun onIsPlayingChanged(isPlaying: Boolean) { this@PlayerController.isPlaying = isPlaying }

        override fun onPlaybackStateChanged(state: Int) {
            buffering = state == Player.STATE_BUFFERING
            ended = state == Player.STATE_ENDED
            if (state == Player.STATE_READY) durationMs = player.duration.coerceAtLeast(0)
        }

        override fun onVideoSizeChanged(size: VideoSize) {
            videoWidth = size.width * size.pixelWidthHeightRatio
            videoHeight = size.height.toFloat()
        }

        override fun onTracksChanged(tracks: Tracks) { updateTracks(tracks) }

        override fun onPlayerError(e: PlaybackException) {
            error = "${e.errorCodeName}: ${e.message ?: "не удалось воспроизвести"}"
        }
    }

    init { player.addListener(listener) }

    /** Открывает видео; [startMs] < 0 — продолжить с сохранённой позиции. */
    fun open(
        target: Uri,
        startMs: Long = -1,
        subs: List<SubtitleFile> = emptyList(),
        defaultSub: Int = -1,
        chapterList: List<Chapter> = emptyList(),
    ) {
        saveProgress()
        uri = target
        externalSubs.clear()
        externalSubs += subs
        subDefault = defaultSub
        subDelayMs = 0
        handler.removeCallbacksAndMessages(null)
        chapters = chapterList
        externalAudio = null
        error = null
        ended = false
        durationMs = 0
        val start = if (startMs >= 0) startMs else prefs.position(target)
        resumedFrom = if (startMs < 0 && start > 0) start else null
        player.setMediaSource(buildSource(), start)
        player.prepare()
        player.playWhenReady = true
    }

    private fun buildSource(): MediaSource {
        val selected = if (subDefault in externalSubs.indices) subDefault else externalSubs.lastIndex
        val subs = externalSubs.mapIndexed { i, base ->
            val s = Subtitles.shifted(context, base, subDelayMs)
            MediaItem.SubtitleConfiguration.Builder(s.uri)
                .setMimeType(s.mime)
                .setLabel(s.label)
                .setSelectionFlags(if (i == selected) C.SELECTION_FLAG_DEFAULT else 0)
                .build()
        }
        val item = MediaItem.Builder().setUri(uri).setSubtitleConfigurations(subs).build()
        val video = mediaFactory.createMediaSource(item)
        val audio = externalAudio ?: return video
        val audioSource = ProgressiveMediaSource.Factory(dataFactory).createMediaSource(MediaItem.fromUri(audio))
        return MergingMediaSource(video, audioSource)
    }

    /** Пересобирает источник (новые субтитры или звук) и возвращается на ту же позицию. */
    private fun reload() {
        val pos = player.currentPosition
        val play = player.playWhenReady
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .clearOverridesOfType(C.TRACK_TYPE_TEXT)
            .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, false)
            .build()
        player.setMediaSource(buildSource(), pos)
        player.prepare()
        player.playWhenReady = play
    }

    fun addSubtitle(file: SubtitleFile) {
        externalSubs += file
        subDefault = externalSubs.lastIndex
        reload()
    }

    val hasExternalSubs: Boolean get() = externalSubs.isNotEmpty()

    /** Меняет задержку субтитров; источник пересобирается через 0.6 с после последнего нажатия. */
    fun shiftSubtitles(deltaMs: Long, reset: Boolean = false) {
        if (externalSubs.isEmpty()) return
        subDelayMs = if (reset) 0 else (subDelayMs + deltaMs).coerceIn(-600_000, 600_000)
        handler.removeCallbacksAndMessages(null)
        handler.postDelayed({ reload() }, 600)
    }

    /** Индекс текущей метки или -1. */
    fun chapterIndex(pos: Long = player.currentPosition): Int = chapters.indexOfLast { it.startMs <= pos + 300 }

    fun nextChapter() {
        chapters.firstOrNull { it.startMs > player.currentPosition + 500 }?.let { seekTo(it.startMs) }
    }

    fun prevChapter() {
        val pos = player.currentPosition
        val i = chapterIndex(pos)
        if (i < 0) return
        seekTo(if (pos - chapters[i].startMs > 3000 || i == 0) chapters[i].startMs else chapters[i - 1].startMs)
    }

    fun setExternalAudio(audio: Uri) {
        externalAudio = audio
        selectExternalAudio = true
        reload()
    }

    private fun updateTracks(tracks: Tracks) {
        hasVideo = tracks.groups.any { it.type == C.TRACK_TYPE_VIDEO } || videoWidth > 0
        if (selectExternalAudio) {
            val last = tracks.groups.lastOrNull { it.type == C.TRACK_TYPE_AUDIO && it.length > 0 }
            if (last != null) {
                selectExternalAudio = false
                player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                    .setOverrideForType(TrackSelectionOverride(last.mediaTrackGroup, 0))
                    .build()
                return
            }
        }
        audioTracks = options(tracks, C.TRACK_TYPE_AUDIO)
        textTracks = options(tracks, C.TRACK_TYPE_TEXT)
        textEnabled = !player.trackSelectionParameters.disabledTrackTypes.contains(C.TRACK_TYPE_TEXT) &&
            textTracks.any { it.selected }
    }

    private fun options(tracks: Tracks, type: Int): List<TrackOption> {
        val out = ArrayList<TrackOption>()
        var n = 0
        for (g in tracks.groups) {
            if (g.type != type) continue
            for (i in 0 until g.length) {
                n++
                out += TrackOption(g, i, describe(g.getTrackFormat(i), n, type), g.isTrackSelected(i), g.isTrackSupported(i))
            }
        }
        return out
    }

    private fun describe(f: androidx.media3.common.Format, n: Int, type: Int): String {
        val parts = ArrayList<String>()
        f.label?.takeIf { it.isNotBlank() }?.let { parts += it }
        f.language?.takeIf { it != "und" }?.let { code ->
            val name = Locale.forLanguageTag(code).getDisplayLanguage(Locale.getDefault())
                .replaceFirstChar { it.uppercase() }
            if (name.isNotBlank() && parts.none { p -> p.contains(name, true) }) parts += name
        }
        if (type == C.TRACK_TYPE_AUDIO) {
            if (f.channelCount > 0) {
                parts += when (f.channelCount) { 1 -> "моно"; 2 -> "стерео"; 6 -> "5.1"; 8 -> "7.1"; else -> "${f.channelCount} кан." }
            }
            f.sampleMimeType?.substringAfter('/')?.uppercase()?.let { parts += it.removePrefix("X-") }
        }
        return if (parts.isEmpty()) "Дорожка $n" else parts.joinToString(" · ")
    }

    fun selectTrack(option: TrackOption) {
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .setTrackTypeDisabled(option.group.type, false)
            .setOverrideForType(TrackSelectionOverride(option.group.mediaTrackGroup, option.index))
            .build()
    }

    fun disableSubtitles() {
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true)
            .build()
        textEnabled = false
    }

    fun togglePlay() {
        if (player.playbackState == Player.STATE_ENDED) player.seekTo(0)
        if (player.isPlaying) player.pause() else player.play()
    }

    fun seekTo(ms: Long) {
        player.seekTo(ms.coerceIn(0, durationMs.takeIf { it > 0 } ?: Long.MAX_VALUE))
        positionMs = player.currentPosition
    }

    fun seekBy(deltaMs: Long) = seekTo(player.currentPosition + deltaMs)

    fun changeSpeed(value: Float) {
        speed = value
        player.playbackParameters = PlaybackParameters(value)
    }

    fun refreshPosition() {
        positionMs = player.currentPosition
        bufferedMs = player.bufferedPosition
    }

    fun saveProgress() {
        val u = uri ?: return
        prefs.savePosition(u, player.currentPosition, player.duration.coerceAtLeast(0))
    }

    fun release() {
        saveProgress()
        handler.removeCallbacksAndMessages(null)
        player.removeListener(listener)
        player.release()
    }
}
