package com.funnyhell.glance

import android.Manifest
import android.content.ComponentName
import android.content.pm.PackageManager
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import com.funnyhell.glance.data.FilesAccess
import com.funnyhell.glance.data.LockAction
import com.funnyhell.glance.data.Prefs
import com.funnyhell.glance.ui.GlanceTheme

class SettingsActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent { GlanceTheme { SettingsScreen { finish() } } }
    }
}

private fun aliasEnabled(ctx: android.content.Context, name: String): Boolean =
    ctx.packageManager.getComponentEnabledSetting(ComponentName(ctx, name)) .let {
        it == PackageManager.COMPONENT_ENABLED_STATE_ENABLED ||
            (it == PackageManager.COMPONENT_ENABLED_STATE_DEFAULT && name.endsWith("VideoViewAlias"))
    }

private fun setAlias(ctx: android.content.Context, name: String, on: Boolean) {
    ctx.packageManager.setComponentEnabledSetting(
        ComponentName(ctx, name),
        if (on) PackageManager.COMPONENT_ENABLED_STATE_ENABLED else PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
        PackageManager.DONT_KILL_APP,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingsScreen(onBack: () -> Unit) {
    val ctx = LocalContext.current
    val prefs = remember { Prefs(ctx) }
    var lock by remember { mutableStateOf(prefs.lockActions) }
    var auto by remember { mutableStateOf(prefs.autoSubs) }
    var access by remember { mutableStateOf(FilesAccess.has(ctx)) }
    var video by remember { mutableStateOf(aliasEnabled(ctx, "com.funnyhell.glance.VideoViewAlias")) }
    var photo by remember { mutableStateOf(aliasEnabled(ctx, "com.funnyhell.glance.PhotoViewAlias")) }

    val permLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { access = it }

    // Возврат с системного экрана «Доступ ко всем файлам».
    val owner = LocalLifecycleOwner.current
    DisposableEffect(owner) {
        val obs = LifecycleEventObserver { _, e ->
            if (e == Lifecycle.Event.ON_RESUME) {
                access = FilesAccess.has(ctx)
                if (auto && !access) { auto = false; prefs.autoSubs = false }
            }
        }
        owner.lifecycle.addObserver(obs)
        onDispose { owner.lifecycle.removeObserver(obs) }
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                title = { Text("Настройки") },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Назад") } },
            )
        },
    ) { pad ->
        Column(Modifier.padding(pad).fillMaxSize().verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
            Header("Интеграция")
            SwitchRow("Открывать видео из других приложений", "Glance появится в списке «Открыть с помощью» для видео", video) {
                video = it; setAlias(ctx, "com.funnyhell.glance.VideoViewAlias", it)
            }
            SwitchRow("Открывать фото из других приложений", "Выключено — фото остаются за галереей телефона", photo) {
                photo = it; setAlias(ctx, "com.funnyhell.glance.PhotoViewAlias", it)
            }

            Header("Субтитры")
            SwitchRow(
                "Автоподбор субтитров",
                if (access) "Ищет рядом с видео файлы с тем же именем (и в папках Subs, Subtitles)"
                else "Нужен доступ к файлам: при включении откроется системный запрос",
                auto,
            ) { on ->
                if (!on) { auto = false; prefs.autoSubs = false; return@SwitchRow }
                if (FilesAccess.has(ctx)) {
                    auto = true; prefs.autoSubs = true
                } else {
                    auto = true; prefs.autoSubs = true
                    val intent = FilesAccess.settingsIntent(ctx)
                    if (intent != null) ctx.startActivity(intent) else permLauncher.launch(Manifest.permission.READ_EXTERNAL_STORAGE)
                }
            }

            Header("Кнопки при блокировке")
            Text(
                "Показываются рядом с кнопкой разблокировки, когда интерфейс заблокирован и вы коснулись экрана.",
                color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.6f), fontSize = 12.sp,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
            LockAction.entries.forEach { a ->
                Row(
                    Modifier.fillMaxWidth().clickable {
                        lock = if (a in lock) lock - a else lock + a
                        prefs.lockActions = lock
                    }.padding(horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Checkbox(checked = a in lock, onCheckedChange = null, modifier = Modifier.padding(12.dp))
                    Text(a.title, color = MaterialTheme.colorScheme.onSurface)
                }
            }
        }
    }
}

@Composable
private fun Header(text: String) {
    Text(text, color = MaterialTheme.colorScheme.primary, fontSize = 13.sp, modifier = Modifier.padding(start = 16.dp, top = 20.dp, bottom = 4.dp))
}

@Composable
private fun SwitchRow(title: String, hint: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable { onChange(!checked) }.padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, color = MaterialTheme.colorScheme.onSurface, fontSize = 15.sp)
            Text(hint, color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.6f), fontSize = 12.sp)
        }
        Switch(checked = checked, onCheckedChange = onChange)
    }
}
