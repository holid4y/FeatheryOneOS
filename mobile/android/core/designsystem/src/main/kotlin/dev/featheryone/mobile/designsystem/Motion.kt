package dev.featheryone.mobile.designsystem

import android.provider.Settings
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp

object Motion {
    val EaseOut = CubicBezierEasing(0.23f, 1f, 0.32f, 1f)
    val EaseInOut = CubicBezierEasing(0.77f, 0f, 0.175f, 1f)
    val Ease = CubicBezierEasing(0.25f, 0.1f, 0.25f, 1f)

    const val PRESS_MS = 160
    const val COLOR_MS = 200
    const val ENTER_MS = 260
    const val EXIT_MS = 180

    fun <T> press() = tween<T>(PRESS_MS, easing = EaseOut)
    fun <T> color() = tween<T>(COLOR_MS, easing = Ease)
    fun <T> enter(delay: Int = 0) = tween<T>(ENTER_MS, delayMillis = delay, easing = EaseOut)
    fun <T> exit() = tween<T>(EXIT_MS, easing = EaseOut)
    fun <T> resize() = spring<T>(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = Spring.StiffnessMediumLow)

    
    fun staggerDelay(index: Int): Int = STAGGER.getOrElse(index) { STAGGER.last() + (index - STAGGER.lastIndex) * 10 }

    private val STAGGER = intArrayOf(0, 40, 70, 95, 115, 130, 145, 155, 165, 175)
}

val LocalReducedMotion = compositionLocalOf { false }

@Composable
fun rememberReducedMotion(): Boolean {
    val resolver = LocalContext.current.contentResolver
    return remember(resolver) {
        Settings.Global.getFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f
    }
}

@Composable
fun Modifier.pressScale(interaction: InteractionSource, pressedScale: Float = 0.97f): Modifier {
    val pressed by interaction.collectIsPressedAsState()
    val reduced = LocalReducedMotion.current
    val scale by animateFloatAsState(if (pressed && !reduced) pressedScale else 1f, Motion.press(), label = "press")
    return graphicsLayer { scaleX = scale; scaleY = scale }
}

@Composable
fun Modifier.entrance(index: Int, play: Boolean): Modifier {
    val reduced = LocalReducedMotion.current
    val progress = remember { Animatable(if (play) 0f else 1f) }
    LaunchedEffect(play) {
        if (play) progress.animateTo(1f, Motion.enter(Motion.staggerDelay(index)))
    }
    return graphicsLayer {
        alpha = progress.value
        if (!reduced) {
            translationY = (1f - progress.value) * 8.dp.toPx()
            val s = 0.97f + 0.03f * progress.value
            scaleX = s
            scaleY = s
        }
    }
}

@Composable
fun RollingText(text: String, style: TextStyle, modifier: Modifier = Modifier, color: Color = Color.Unspecified) {
    val reduced = LocalReducedMotion.current
    Row(modifier.clearAndSetSemantics { contentDescription = text }) {
        text.forEachIndexed { index, char ->
            key(text.length - index) {
                AnimatedContent(
                    targetState = char,
                    transitionSpec = {
                        if (reduced) fadeIn(Motion.color()) togetherWith fadeOut(Motion.color())
                        else (slideInVertically(Motion.enter()) { it } + fadeIn(Motion.enter())) togetherWith
                            (slideOutVertically(Motion.exit()) { -it } + fadeOut(Motion.exit())) using
                            SizeTransform(clip = true)
                    },
                    label = "digit",
                ) { shown -> Text(shown.toString(), style = style, color = color) }
            }
        }
    }
}
