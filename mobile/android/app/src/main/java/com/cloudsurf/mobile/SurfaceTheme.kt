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

    /**
     * A lighter red for small text on the dark background. The brand red [accent] is
     * only about 4:1 against [background], below the 4.5:1 that small text needs.
     */
    val accentText = Color(0xFFFF5A5F)

    val colorScheme = darkColorScheme(
        background = background,
        surface = panel,
        primary = accent,
        // Text and icons on red buttons. Without this Material uses a dark purple,
        // which is hard to read on red.
        onPrimary = Color.White,
        secondary = information,
        onSecondary = Color.White,
        // The selected tab in the Sign in / Create account switch: a dark red tint
        // instead of Material's default purple-grey.
        secondaryContainer = Color(0xFF4A1417),
        onSecondaryContainer = Color.White,
        onBackground = Color.White,
        onSurface = Color.White,
        error = accentText
    )
}

fun Int.surfaceYear(): String = "%04d".format(this)
