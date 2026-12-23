// Picture in picture: the video keeps playing in a small window over other
// apps. The player has a button for it, and leaving the app (Home, or
// switching apps) while a video plays goes there too. The window's play and
// pause buttons come from the player's media session.

package app.watchip.ui

import android.app.PictureInPictureParams
import android.content.pm.PackageManager
import android.graphics.Rect
import android.os.Build
import android.util.Rational
import androidx.activity.ComponentActivity
import androidx.annotation.RequiresApi
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.core.app.PictureInPictureModeChangedInfo
import androidx.core.util.Consumer
import app.watchip.player.Playback
import kotlin.math.roundToInt

/** The widest and tallest windows Android allows (2.39:1 either way), just inside. */
private const val WIDEST = 2.38f
private const val TALLEST = 1 / 2.38f

class PictureInPicture internal constructor(private val activity: ComponentActivity) {
    /** Showing in the small window. */
    var active by mutableStateOf(activity.isInPictureInPictureMode)
        internal set

    /** Where the video view is in the window, so the system can animate from it. */
    var videoBounds by mutableStateOf<Rect?>(null)

    fun enter(playback: Playback) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            runCatching { activity.enterPictureInPictureMode(params(playback.isPlaying, playback.aspectRatio)) }
        }
    }

    /** Keeps the window's shape current, and (Android 12 and newer) entering on leaving while playing. */
    internal fun update(playing: Boolean, ratio: Float?) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            runCatching { activity.setPictureInPictureParams(params(playing, ratio)) }
        }
    }

    @RequiresApi(Build.VERSION_CODES.O)
    private fun params(playing: Boolean, ratio: Float?): PictureInPictureParams {
        val aspect = (ratio ?: (16f / 9f)).coerceIn(TALLEST, WIDEST)
        val builder = PictureInPictureParams.Builder()
            .setAspectRatio(Rational((aspect * 10_000).roundToInt(), 10_000))
        videoBounds?.let { builder.setSourceRectHint(picture(it, aspect)) }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setAutoEnterEnabled(playing).setSeamlessResizeEnabled(true)
        }
        return builder.build()
    }
}

/** The part of [view] the picture fills, letterboxed to [aspect]. */
internal fun picture(view: Rect, aspect: Float): Rect {
    val (left, top, right, bottom) = letterbox(view.left, view.top, view.right, view.bottom, aspect)
    return Rect(left, top, right, bottom)
}

/** Left, top, right and bottom of a picture of [aspect] centred in the given box. */
internal fun letterbox(left: Int, top: Int, right: Int, bottom: Int, aspect: Float): List<Int> {
    val width = right - left
    val height = bottom - top
    if (width <= 0 || height <= 0) return listOf(left, top, right, bottom)
    return if (width.toFloat() / height > aspect) {
        val shown = (height * aspect).roundToInt()
        val x = left + (width - shown) / 2
        listOf(x, top, x + shown, bottom)
    } else {
        val shown = (width / aspect).roundToInt()
        val y = top + (height - shown) / 2
        listOf(left, y, right, y + shown)
    }
}

/** Picture in picture for [playback], or null where the device has none (most TVs, Android 7). */
@Composable
fun rememberPictureInPicture(playback: Playback): PictureInPicture? {
    val activity = LocalContext.current.findActivity() as? ComponentActivity ?: return null
    val supported = remember(activity) {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)
    }
    if (!supported) return null
    val pip = remember(activity) { PictureInPicture(activity) }
    DisposableEffect(pip, playback) {
        val modeChanged = Consumer<PictureInPictureModeChangedInfo> { pip.active = it.isInPictureInPictureMode }
        // Android 8 to 11 can't enter by themselves: go in when the user leaves the app.
        val leaving = Runnable {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S && playback.player.isPlaying) pip.enter(playback)
        }
        activity.addOnPictureInPictureModeChangedListener(modeChanged)
        activity.addOnUserLeaveHintListener(leaving)
        onDispose {
            activity.removeOnPictureInPictureModeChangedListener(modeChanged)
            activity.removeOnUserLeaveHintListener(leaving)
            // Leaving the app from anywhere but the player shouldn't make a window.
            pip.update(playing = false, ratio = null)
        }
    }
    LaunchedEffect(pip, playback.isPlaying, playback.aspectRatio, pip.videoBounds) {
        pip.update(playback.isPlaying, playback.aspectRatio)
    }
    return pip
}
