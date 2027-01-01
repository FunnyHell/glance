package com.funnyhell.glance

import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.PhotoLibrary
import androidx.compose.material.icons.rounded.VideoLibrary
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.core.net.toUri
import coil.ImageLoader
import coil.compose.AsyncImage
import coil.decode.VideoFrameDecoder
import com.funnyhell.glance.data.MediaEntry
import com.funnyhell.glance.data.MediaRepo
import com.funnyhell.glance.data.Queue
import com.funnyhell.glance.data.formatTime
import com.funnyhell.glance.ui.GlanceTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent { GlanceTheme { GalleryScreen() } }
    }

    fun openMedia(list: List<MediaEntry>, entry: MediaEntry) {
        Queue.set(list.map { Queue.Item(it.uri, it.name) })
        val cls = if (entry.isVideo) PlayerActivity::class.java else ImageActivity::class.java
        startActivity(Intent(this, cls).setData(entry.uri))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GalleryScreen() {
    val ctx = LocalContext.current as MainActivity
    var tab by remember { mutableStateOf(0) }
    var folder by remember { mutableStateOf<String?>(null) }
    var granted by remember { mutableStateOf(MediaRepo.permissions().all { ContextCompat.checkSelfPermission(ctx, it) == PackageManager.PERMISSION_GRANTED }) }
    var items by remember { mutableStateOf<List<MediaEntry>>(emptyList()) }
    var askUrl by remember { mutableStateOf(false) }

    val permLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { res ->
        granted = res.values.any { it }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let {
            val type = ctx.contentResolver.getType(it).orEmpty()
            val video = !type.startsWith("image/")
            ctx.openMedia(emptyList(), MediaEntry(it, it.lastPathSegment ?: "", "", video, 0, 0, 0))
        }
    }
    val loader = remember { ImageLoader.Builder(ctx).components { add(VideoFrameDecoder.Factory()) }.build() }

    LaunchedEffect(granted) { if (!granted) permLauncher.launch(MediaRepo.permissions()) }
    LaunchedEffect(granted, tab) {
        folder = null
        if (granted) items = withContext(Dispatchers.IO) { MediaRepo.load(ctx, tab == 0) }
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                title = { Text("Glance") },
                actions = {
                    IconButton(onClick = { ctx.startActivity(Intent(ctx, SettingsActivity::class.java)) }) { Icon(Icons.Rounded.Settings, "Настройки") }
                    IconButton(onClick = { askUrl = true }) { Icon(Icons.Rounded.Link, "Открыть ссылку") }
                    IconButton(onClick = { picker.launch(arrayOf("video/*", "image/*")) }) { Icon(Icons.Rounded.FolderOpen, "Открыть файл") }
                },
            )
        },
        bottomBar = {
            NavigationBar {
                NavigationBarItem(tab == 0, { tab = 0 }, { Icon(Icons.Rounded.VideoLibrary, null) }, label = { Text("Видео") })
                NavigationBarItem(tab == 1, { tab = 1 }, { Icon(Icons.Rounded.PhotoLibrary, null) }, label = { Text("Фото") })
            }
        },
    ) { pad ->
        Column(Modifier.padding(pad).fillMaxSize()) {
            if (!granted) {
                Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
                    Text("Нужен доступ к фото и видео на устройстве", color = MaterialTheme.colorScheme.onSurface)
                    Button(onClick = { permLauncher.launch(MediaRepo.permissions()) }, modifier = Modifier.padding(top = 12.dp)) { Text("Разрешить") }
                }
                return@Column
            }
            val folders = remember(items) { items.map { it.folder }.distinct().sorted() }
            LazyRow(contentPadding = PaddingValues(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                item { FilterChip(folder == null, { folder = null }, { Text("Все") }) }
                items(folders) { f -> FilterChip(folder == f, { folder = f }, { Text(f.ifBlank { "—" }) }) }
            }
            val shown = remember(items, folder) { if (folder == null) items else items.filter { it.folder == folder } }
            if (shown.isEmpty()) {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Text("Ничего не найдено", color = Color.Gray) }
            }
            LazyVerticalGrid(
                columns = GridCells.Adaptive(if (tab == 0) 160.dp else 110.dp),
                contentPadding = PaddingValues(8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                items(shown, key = { it.uri.toString() }) { e -> Tile(e, loader) { ctx.openMedia(shown, e) } }
            }
        }
    }

    if (askUrl) UrlDialog(onDismiss = { askUrl = false }) { url ->
        askUrl = false
        ctx.openMedia(emptyList(), MediaEntry(url.toUri(), url, "", true, 0, 0, 0))
    }
}

@Composable
private fun Tile(e: MediaEntry, loader: ImageLoader, onClick: () -> Unit) {
    Box(
        Modifier.aspectRatio(if (e.isVideo) 16f / 10f else 1f).clip(RoundedCornerShape(10.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant).clickable(onClick = onClick),
    ) {
        AsyncImage(model = e.uri, imageLoader = loader, contentDescription = e.name, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
        if (e.isVideo) {
            Column(
                Modifier.align(Alignment.BottomStart).fillMaxWidth()
                    .background(androidx.compose.ui.graphics.Brush.verticalGradient(listOf(Color.Transparent, Color(0xCC000000))))
                    .padding(6.dp),
            ) {
                Text(e.name, color = Color.White, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Row { Text(formatTime(e.durationMs), color = Color(0xFFDDDDDD), fontSize = 10.sp) }
            }
        }
    }
}

@Composable
private fun UrlDialog(onDismiss: () -> Unit, onOpen: (String) -> Unit) {
    var text by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Открыть ссылку") },
        text = { OutlinedTextField(text, { text = it }, singleLine = true, placeholder = { Text("https://…/video.mp4 или .m3u8") }) },
        confirmButton = { TextButton(onClick = { if (text.isNotBlank()) onOpen(text.trim()) }) { Text("Открыть") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Отмена") } },
    )
}
