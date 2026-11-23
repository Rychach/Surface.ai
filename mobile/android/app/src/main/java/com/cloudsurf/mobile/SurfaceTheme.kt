package com.cloudsurf.mobile

import androidx.compose.material3.darkColorScheme
import androidx.compose.ui.graphics.Color

/** Matches the iOS `SurfaceTheme` palette so both platforms feel identical. */
object SurfaceTheme {
    val background = Color(0xFF09090C)
    val panel = Color(0xFF181819)
    val elevated = Color(0xFF25242B)
    val accent = Color(0xFFEB0E14)
    val accentPressed = Color(0xFFAE0607)
    val information = Color(0xFF3DA8F5)
    val success = Color(0xFF40D17A)
    val warning = Color(0xFFFFA626)
    val muted = Color(0x9EFFFFFF)

    val colorScheme = darkColorScheme(
        background = background,
        surface = panel,
        primary = accent,
        secondary = information,
        error = accent
    )
}

fun Int.surfaceYear(): String = "%04d".format(this)
