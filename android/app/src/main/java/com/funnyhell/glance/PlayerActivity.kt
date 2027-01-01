package com.funnyhell.glance

import android.app.PictureInPictureParams
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.Rational
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.media3.common.util.UnstableApi
import com.funnyhell.glance.data.Chapters
import com.funnyhell.glance.data.FilesAccess
import com.funnyhell.glance.data.Prefs
import com.funnyhell.glance.data.SubtitleFinder
import com.funnyhell.glance.data.Queue
import com.funnyhell.glance.data.Subtitles
import com.funnyhell.glance.data.displayName
import com.funnyhell.glance.player.PlayerController
import com.funnyhell.glance.ui.GlanceTheme
import com.funnyhell.glance.ui.PlayerScreen
import com.funnyhell.glance.ui.SystemControls

@UnstableApi
class PlayerActivity : ComponentActivity(), SystemControls {
    private lateinit var controller: PlayerController
    private lateinit var prefs: Prefs
    private lateinit var audio: AudioManager

    private var title by mutableStateOf("")
    private var index by mutableStateOf(-1)
    private var inPip by mutableStateOf(false)
    private var needsFilesAccess by mutableStateOf(false)
    private var playToken = 0
    private val filesPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        needsFilesAccess = prefs.autoSubs && !FilesAccess.has(this)
    }
    private var landscape = true
    private var orientationChosen = false

    override var brightness: Float
        get() {
            val w = window.attributes.screenBrightness
            if (w >= 0) return w
            return runCatching { Settings.System.getInt(contentResolver, Settings.System.SCREEN_BRIGHTNESS) / 255f }.getOrDefault(0.5f)
        }
        set(v) {
            window.attributes = window.attributes.also { it.screenBrightness = v.coerceIn(0.01f, 1f) }
        }

    override val volumeMax: Int get() = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
    override var volume: Int
        get() = audio.getStreamVolume(AudioManager.STREAM_MUSIC)
        set(v) = audio.setStreamVolume(AudioManager.STREAM_MUSIC, v.coerceIn(0, volumeMax), 0)

    override fun toggleOrientation() {
        landscape = !landscape
        requestedOrientation = if (landscape) ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
    }

    override fun enterPip() {
        if (Build.VERSION.SDK_INT < 26) return
        val w = controller.videoWidth.takeIf { it > 0 } ?: 16f
        val h = controller.videoHeight.takeIf { it > 0 } ?: 9f
        val ratio = Rational(w.toInt().coerceAtLeast(1), h.toInt().coerceAtLeast(1))
        runCatching {
            enterPictureInPictureMode(PictureInPictureParams.Builder().setAspectRatio(clampRatio(ratio)).build())
        }
    }

    private fun clampRatio(r: Rational): Rational {
        val v = r.toDouble()
        return when {
            v > 2.39 -> Rational(239, 100)
            v < 1 / 2.39 -> Rational(100, 239)
            else -> r
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        audio = getSystemService(Context.AUDIO_SERVICE) as AudioManager
        prefs = Prefs(this)
        Subtitles.cleanCache(this)
        controller = PlayerController(this, prefs)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        hideBars()

        setContent {
            GlanceTheme {
                androidx.compose.runtime.LaunchedEffect(controller.videoWidth) {
                    if (!orientationChosen && controller.videoWidth > 0) chooseOrientation()
                }
                val pickSub = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
                    uri?.let { addSubtitle(it) }
                }
                val pickAudio = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
                    uri?.let { controller.setExternalAudio(it) }
                }
                PlayerScreen(
                    controller = controller,
                    prefs = prefs,
                    system = this,
                    title = title,
                    hasPrev = index > 0,
                    hasNext = index in 0 until Queue.items.size - 1,
                    inPip = inPip,
                    onPrev = { step(-1) },
                    onNext = { step(1) },
                    onBack = { finish() },
                    needsFilesAccess = needsFilesAccess,
                    onRequestFilesAccess = ::requestFilesAccess,
                    onPickSubtitle = { pickSub.launch(arrayOf("*/*")) },
                    onPickAudio = { pickAudio.launch(arrayOf("audio/*", "video/*", "*/*")) },
                )
            }
        }
        handleIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    private fun handleIntent(intent: Intent) {
        val uri = intent.data ?: return
        index = Queue.indexOf(uri)
        play(uri)
    }

    private fun play(uri: Uri) {
        orientationChosen = false
        title = Queue.items.getOrNull(index)?.title ?: displayName(this, uri)
        val token = ++playToken
        val auto = prefs.autoSubs && FilesAccess.has(this)
        needsFilesAccess = prefs.autoSubs && !auto
        // Субтитры и метки ищем в фоне, чтобы не тормозить запуск.
        Thread {
            val (subs, pick) = if (auto) SubtitleFinder.find(this, uri) else emptyList<com.funnyhell.glance.data.SubtitleFile>() to -1
            val chapters = Chapters.read(this, uri)
            runOnUiThread { if (token == playToken && !isDestroyed) controller.open(uri, -1, subs, pick, chapters) }
        }.start()
    }

    private fun requestFilesAccess() {
        val intent = FilesAccess.settingsIntent(this)
        if (intent != null) startActivity(intent) else filesPermission.launch(android.Manifest.permission.READ_EXTERNAL_STORAGE)
    }

    override fun onResume() {
        super.onResume()
        val had = needsFilesAccess
        needsFilesAccess = prefs.autoSubs && !FilesAccess.has(this)
        // Разрешение дали в настройках — подхватываем субтитры для текущего видео.
        if (had && !needsFilesAccess) controller.uri?.let { play(it) }
    }

    private fun step(delta: Int) {
        val i = index + delta
        val item = Queue.items.getOrNull(i) ?: return
        index = i
        play(item.uri)
    }

    private fun addSubtitle(uri: Uri) {
        Thread {
            val file = Subtitles.prepare(this, uri)
            runOnUiThread {
                if (file == null) Toast.makeText(this, "Не удалось прочитать файл субтитров", Toast.LENGTH_SHORT).show()
                else controller.addSubtitle(file)
            }
        }.start()
    }

    private fun hideBars() {
        WindowInsetsControllerCompat(window, window.decorView).apply {
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            hide(WindowInsetsCompat.Type.systemBars())
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) hideBars()
    }

    private fun chooseOrientation() {
        orientationChosen = true
        landscape = controller.videoWidth >= controller.videoHeight
        requestedOrientation = if (landscape) ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
    }

    override fun onUserLeaveHint() {
        if (controller.isPlaying && controller.hasVideo && Build.VERSION.SDK_INT in 26..30) enterPip()
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        inPip = isInPictureInPictureMode
    }

    override fun onStop() {
        super.onStop()
        controller.saveProgress()
        controller.player.pause()
    }

    override fun onDestroy() {
        controller.release()
        super.onDestroy()
    }
}
