package dev.featheryone.mobile.designsystem

import android.app.Activity
import android.os.Build
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.core.view.WindowCompat

data class PcPalette(val colours: Map<String, String>, val dark: Boolean)

@Composable
fun FeatheryTheme(palette: PcPalette?, content: @Composable () -> Unit) {
    val dark = palette?.dark ?: isSystemInDarkTheme()
    val context = LocalContext.current
    val fallback = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ->
            if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        dark -> darkColorScheme()
        else -> lightColorScheme()
    }
    val target = palette?.let { fallback.withPalette(it.colours) } ?: fallback
    val view = LocalView.current
    if (!view.isInEditMode) {
        
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            WindowCompat.getInsetsController(window, view).apply {
                isAppearanceLightStatusBars = !dark
                isAppearanceLightNavigationBars = !dark
            }
        }
    }
    MaterialTheme(
        colorScheme = target.animated(),
        typography = FeatheryTypography,
        shapes = FeatheryShapes,
        content = content,
    )
}

@Composable
private fun ColorScheme.animated(): ColorScheme {
    val spec = tween<Color>(durationMillis = 600, easing = Motion.EaseInOut)
    @Composable fun ease(color: Color) = animateColorAsState(color, spec, label = "theme color").value
    return copy(
        primary = ease(primary), onPrimary = ease(onPrimary),
        primaryContainer = ease(primaryContainer), onPrimaryContainer = ease(onPrimaryContainer),
        inversePrimary = ease(inversePrimary),
        secondary = ease(secondary), onSecondary = ease(onSecondary),
        secondaryContainer = ease(secondaryContainer), onSecondaryContainer = ease(onSecondaryContainer),
        tertiary = ease(tertiary), onTertiary = ease(onTertiary),
        tertiaryContainer = ease(tertiaryContainer), onTertiaryContainer = ease(onTertiaryContainer),
        background = ease(background), onBackground = ease(onBackground),
        surface = ease(surface), onSurface = ease(onSurface),
        surfaceVariant = ease(surfaceVariant), onSurfaceVariant = ease(onSurfaceVariant),
        surfaceTint = ease(surfaceTint), inverseSurface = ease(inverseSurface), inverseOnSurface = ease(inverseOnSurface),
        error = ease(error), onError = ease(onError), errorContainer = ease(errorContainer), onErrorContainer = ease(onErrorContainer),
        outline = ease(outline), outlineVariant = ease(outlineVariant), scrim = ease(scrim),
        surfaceBright = ease(surfaceBright), surfaceDim = ease(surfaceDim),
        surfaceContainer = ease(surfaceContainer), surfaceContainerHigh = ease(surfaceContainerHigh),
        surfaceContainerHighest = ease(surfaceContainerHighest), surfaceContainerLow = ease(surfaceContainerLow),
        surfaceContainerLowest = ease(surfaceContainerLowest),
    )
}

private fun ColorScheme.withPalette(colours: Map<String, String>): ColorScheme {
    fun pick(name: String, current: Color): Color = colours[name]?.let(::parseHex) ?: current
    return copy(
        primary = pick("primary", primary),
        onPrimary = pick("onPrimary", onPrimary),
        primaryContainer = pick("primaryContainer", primaryContainer),
        onPrimaryContainer = pick("onPrimaryContainer", onPrimaryContainer),
        inversePrimary = pick("inversePrimary", inversePrimary),
        secondary = pick("secondary", secondary),
        onSecondary = pick("onSecondary", onSecondary),
        secondaryContainer = pick("secondaryContainer", secondaryContainer),
        onSecondaryContainer = pick("onSecondaryContainer", onSecondaryContainer),
        tertiary = pick("tertiary", tertiary),
        onTertiary = pick("onTertiary", onTertiary),
        tertiaryContainer = pick("tertiaryContainer", tertiaryContainer),
        onTertiaryContainer = pick("onTertiaryContainer", onTertiaryContainer),
        background = pick("background", background),
        onBackground = pick("onBackground", onBackground),
        surface = pick("surface", surface),
        onSurface = pick("onSurface", onSurface),
        surfaceVariant = pick("surfaceVariant", surfaceVariant),
        onSurfaceVariant = pick("onSurfaceVariant", onSurfaceVariant),
        surfaceTint = pick("surfaceTint", surfaceTint),
        inverseSurface = pick("inverseSurface", inverseSurface),
        inverseOnSurface = pick("inverseOnSurface", inverseOnSurface),
        error = pick("error", error),
        onError = pick("onError", onError),
        errorContainer = pick("errorContainer", errorContainer),
        onErrorContainer = pick("onErrorContainer", onErrorContainer),
        outline = pick("outline", outline),
        outlineVariant = pick("outlineVariant", outlineVariant),
        scrim = pick("scrim", scrim),
        surfaceBright = pick("surfaceBright", surfaceBright),
        surfaceDim = pick("surfaceDim", surfaceDim),
        surfaceContainer = pick("surfaceContainer", surfaceContainer),
        surfaceContainerHigh = pick("surfaceContainerHigh", surfaceContainerHigh),
        surfaceContainerHighest = pick("surfaceContainerHighest", surfaceContainerHighest),
        surfaceContainerLow = pick("surfaceContainerLow", surfaceContainerLow),
        surfaceContainerLowest = pick("surfaceContainerLowest", surfaceContainerLowest),
    )
}

internal fun parseHex(value: String): Color? {
    val hex = value.removePrefix("#")
    if (hex.length != 6 || hex.any { it !in '0'..'9' && it.lowercaseChar() !in 'a'..'f' }) return null
    return Color(0xFF000000 or hex.toLong(16))
}
