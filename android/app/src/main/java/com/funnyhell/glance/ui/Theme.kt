package com.funnyhell.glance.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val scheme = darkColorScheme(
    primary = Color(0xFF6FA0FF),
    onPrimary = Color(0xFF00205A),
    secondary = Color(0xFF8FB4FF),
    background = Color(0xFF0E1014),
    surface = Color(0xFF171A21),
    onSurface = Color(0xFFE6E8EC),
    surfaceVariant = Color(0xFF232733),
)

@Composable
fun GlanceTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = scheme, content = content)
}
