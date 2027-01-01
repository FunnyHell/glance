package com.funnyhell.glance.data

import android.content.Context
import android.net.Uri

/** Кнопки, которые можно показывать рядом с кнопкой разблокировки, пока интерфейс заблокирован. */
enum class LockAction(val key: String, val title: String) {
    PLAY_PAUSE("play", "Пауза / воспроизведение"),
    SEEK_BACK("back", "Назад на 10 с"),
    SEEK_FORWARD("fwd", "Вперёд на 10 с"),
    PREV("prev", "Предыдущее видео"),
    NEXT("next", "Следующее видео"),
    CHAPTER_PREV("chprev", "Предыдущая метка"),
    CHAPTER_NEXT("chnext", "Следующая метка"),
    ROTATE("rot", "Поворот экрана"),
}

/** Настройки плеера и позиции возобновления. */
class Prefs(context: Context) {
    private val sp = context.getSharedPreferences("glance", Context.MODE_PRIVATE)

    var aspect: Int
        get() = sp.getInt("aspect", 0)
        set(v) = sp.edit().putInt("aspect", v).apply()

    var subtitleScale: Float
        get() = sp.getFloat("sub_scale", 1f)
        set(v) = sp.edit().putFloat("sub_scale", v).apply()

    /** Автоподбор файлов субтитров рядом с видео. */
    var autoSubs: Boolean
        get() = sp.getBoolean("auto_subs", false)
        set(v) = sp.edit().putBoolean("auto_subs", v).apply()

    var lockActions: Set<LockAction>
        get() {
            val keys = sp.getStringSet("lock_actions", null) ?: return setOf(LockAction.PLAY_PAUSE, LockAction.SEEK_BACK, LockAction.SEEK_FORWARD)
            return LockAction.entries.filter { it.key in keys }.toSet()
        }
        set(v) = sp.edit().putStringSet("lock_actions", v.map { it.key }.toHashSet()).apply()

    fun position(uri: Uri): Long = sp.getLong("pos_$uri", 0L)

    fun savePosition(uri: Uri, ms: Long, durationMs: Long) {
        val e = sp.edit()
        if (ms < 5_000 || (durationMs > 0 && ms > durationMs - 5_000)) e.remove("pos_$uri") else e.putLong("pos_$uri", ms)
        e.apply()
    }
}
