package app.watchip.ui

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** The web client's colours (web/src/styles.css). */
object Palette {
    val Background = Color(0xFF0E1014)
    val Raised = Color(0xFF171A21)
    val Hover = Color(0xFF222632)
    val Line = Color(0xFF2A2F3A)
    val Text = Color(0xFFECEEF2)
    val Muted = Color(0xFF9AA1AD)
    val Accent = Color(0xFF2ED3B7)
    val AccentInk = Color(0xFF062A24)
    val Danger = Color(0xFFFF6B6B)
}

/** Sizes that differ between a TV across the room and a phone in the hand. */
data class Layout(
    val tv: Boolean,
    /** Space at the screen's sides; TVs keep clear of overscan. */
    val pageX: Dp,
    val pageY: Dp,
    val posterWidth: Dp,
    val wideWidth: Dp,
) {
    val page get() = PaddingValues(horizontal = pageX, vertical = pageY)
}

val LocalLayout = staticCompositionLocalOf {
    Layout(tv = false, pageX = 16.dp, pageY = 12.dp, posterWidth = 112.dp, wideWidth = 240.dp)
}

private val colors = darkColorScheme(
    primary = Palette.Accent,
    onPrimary = Palette.AccentInk,
    secondary = Palette.Accent,
    onSecondary = Palette.AccentInk,
    background = Palette.Background,
    onBackground = Palette.Text,
    surface = Palette.Background,
    onSurface = Palette.Text,
    surfaceVariant = Palette.Raised,
    onSurfaceVariant = Palette.Muted,
    surfaceContainer = Palette.Raised,
    surfaceContainerHigh = Palette.Hover,
    surfaceContainerHighest = Palette.Hover,
    outline = Palette.Line,
    outlineVariant = Palette.Line,
    error = Palette.Danger,
)

@Composable
fun WatchipTheme(tv: Boolean, content: @Composable () -> Unit) {
    val layout = if (tv) {
        Layout(tv = true, pageX = 48.dp, pageY = 27.dp, posterWidth = 136.dp, wideWidth = 260.dp)
    } else {
        Layout(tv = false, pageX = 16.dp, pageY = 12.dp, posterWidth = 112.dp, wideWidth = 240.dp)
    }
    val base = Typography()
    val typography = base.copy(
        headlineMedium = base.headlineMedium.copy(fontWeight = FontWeight.SemiBold),
        titleLarge = base.titleLarge.copy(fontWeight = FontWeight.SemiBold),
        titleMedium = base.titleMedium.copy(fontWeight = FontWeight.SemiBold),
    )
    CompositionLocalProvider(LocalLayout provides layout) {
        MaterialTheme(colorScheme = colors, typography = typography, content = content)
    }
}

val MutedText: TextStyle @Composable get() = MaterialTheme.typography.bodyMedium.copy(color = Palette.Muted)

val SmallLabel = TextStyle(fontSize = 12.sp, color = Palette.Muted)
