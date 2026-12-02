package dev.featheryone.mobile.home

import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.Figures
import dev.featheryone.mobile.designsystem.LocalReducedMotion
import dev.featheryone.mobile.designsystem.Motion
import dev.featheryone.mobile.designsystem.RollingText
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.pressScale

@Composable
internal fun Tile(
    container: Color,
    content: Color,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    enabled: Boolean = true,
    role: Role = Role.Button,
    centered: Boolean = false,
    body: @Composable ColumnScope.() -> Unit,
) {
    val background by animateColorAsState(container, Motion.color(), label = "tile background")
    val foreground by animateColorAsState(content, Motion.color(), label = "tile text")
    
    val inner = @Composable {
        Column(
            if (centered) Modifier.fillMaxHeight().padding(16.dp) else Modifier.padding(16.dp),
            verticalArrangement = if (centered) Arrangement.Center else Arrangement.Top,
            content = body,
        )
    }
    if (onClick == null) {
        Surface(modifier, shape = Corners.extraLarge, color = background, contentColor = foreground) { inner() }
    } else {
        val interaction = remember { MutableInteractionSource() }
        Surface(
            onClick = onClick,
            modifier = modifier.pressScale(interaction).semantics { this.role = role },
            enabled = enabled,
            shape = Corners.extraLarge,
            color = background,
            contentColor = foreground,
            interactionSource = interaction,
        ) { inner() }
    }
}

@Composable
internal fun ValueTile(
    label: String,
    reading: Reading?,
    expanded: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val scheme = MaterialTheme.colorScheme
    val (container, content) = when {
        reading?.warn == true -> scheme.tertiaryContainer to scheme.onTertiaryContainer
        expanded -> scheme.secondaryContainer to scheme.onSecondaryContainer
        else -> scheme.surfaceContainerHigh to scheme.onSurface
    }
    Tile(container, content, modifier, onClick = onClick) {
        Text(label, style = MaterialTheme.typography.labelLarge, color = LocalContentColor.current.copy(alpha = 0.8f))
        Spacer(Modifier.height(6.dp))
        if (reading == null) {
            SkeletonBar(Modifier.width(88.dp).height(32.dp))
            Spacer(Modifier.height(6.dp))
            SkeletonBar(Modifier.width(64.dp).height(14.dp))
        } else {
            RollingText(reading.figure, Figures.large)
            Spacer(Modifier.height(2.dp))
            
            Text(reading.detail, style = MaterialTheme.typography.bodySmall, maxLines = 2)
        }
    }
}

@Composable
internal fun DetailPanel(visible: Boolean, rows: List<Pair<String, String>>) {
    AnimatedVisibility(
        visible = visible,
        enter = expandVertically(Motion.resize()) + fadeIn(Motion.enter()),
        exit = shrinkVertically(Motion.resize()) + fadeOut(Motion.exit()),
    ) {
        Surface(
            modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
            shape = Corners.extraLarge,
            color = MaterialTheme.colorScheme.secondaryContainer,
            contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
        ) {
            Column(Modifier.padding(horizontal = 20.dp, vertical = 12.dp)) {
                rows.forEach { (name, value) ->
                    Row(Modifier.fillMaxWidth().heightIn(min = 40.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(name, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
                        RollingText(value, Figures.small)
                    }
                }
            }
        }
    }
}

@Composable
internal fun ActionTile(
    @DrawableRes icon: Int,
    label: String,
    status: String,
    modifier: Modifier = Modifier,
    active: Boolean = false,
    enabled: Boolean = true,
    busy: Boolean = false,
    record: String? = null,
    onClick: () -> Unit,
) {
    val scheme = MaterialTheme.colorScheme
    val (container, content) = when {
        !enabled -> scheme.surfaceContainer to scheme.onSurfaceVariant
        active -> scheme.secondaryContainer to scheme.onSecondaryContainer
        else -> scheme.surfaceContainerHigh to scheme.onSurface
    }
    val pulse = remember { Animatable(1f) }
    val reduced = LocalReducedMotion.current
    LaunchedEffect(record) {
        if (record != null && !reduced) {
            pulse.animateTo(1.04f, tween(120, easing = Motion.EaseOut))
            pulse.animateTo(1f, spring(dampingRatio = 0.45f, stiffness = Spring.StiffnessMedium))
        }
    }
    Tile(
        container, content,
        modifier.heightIn(min = 76.dp).graphicsLayer { scaleX = pulse.value; scaleY = pulse.value }
            .semantics { stateDescription = record ?: status },
        onClick = onClick,
        enabled = enabled && !busy,
        centered = true,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
                AnimatedContent(
                    targetState = if (busy) 0 else icon,
                    transitionSpec = {
                        (fadeIn(Motion.enter()) + scaleIn(Motion.enter(), initialScale = 0.8f)) togetherWith
                            (fadeOut(Motion.exit()) + scaleOut(Motion.exit(), targetScale = 0.8f))
                    },
                    label = "tile icon",
                ) { shown ->
                    if (shown == 0) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = LocalContentColor.current)
                    else Symbol(shown, contentDescription = null)
                }
            }
            Column(Modifier.weight(1f)) {
                Text(label, style = MaterialTheme.typography.titleSmall, maxLines = 2)
                AnimatedContent(
                    targetState = record ?: status,
                    transitionSpec = {
                        if (reduced) fadeIn(Motion.color()) togetherWith fadeOut(Motion.color())
                        else (slideInVertically(Motion.enter()) { it / 2 } + fadeIn(Motion.enter())) togetherWith
                            (slideOutVertically(Motion.exit()) { -it / 2 } + fadeOut(Motion.exit()))
                    },
                    label = "tile state",
                ) { text -> Text(text, style = MaterialTheme.typography.bodySmall, maxLines = 2) }
            }
        }
    }
}

@Composable
internal fun WallpaperTile(
    label: String,
    status: String,
    previousLabel: String,
    nextLabel: String,
    @DrawableRes previousIcon: Int,
    @DrawableRes nextIcon: Int,
    busy: Boolean,
    onPrevious: () -> Unit,
    onNext: () -> Unit,
    modifier: Modifier = Modifier,
    onOpen: (() -> Unit)? = null,
) {
    val scheme = MaterialTheme.colorScheme
    
    Tile(scheme.surfaceContainerHigh, scheme.onSurface, modifier.heightIn(min = 76.dp), onClick = onOpen, centered = true) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.weight(1f)) {
                Text(label, style = MaterialTheme.typography.titleSmall)
                Text(status, style = MaterialTheme.typography.bodySmall, maxLines = 1)
            }
            listOf(Triple(previousIcon, previousLabel, onPrevious), Triple(nextIcon, nextLabel, onNext)).forEach { (icon, name, action) ->
                val interaction = remember { MutableInteractionSource() }
                FilledTonalIconButton(onClick = action, enabled = !busy, interactionSource = interaction,
                    modifier = Modifier.size(48.dp).pressScale(interaction, 0.92f)) {
                    Symbol(icon, contentDescription = name)
                }
            }
        }
    }
}

@Composable
internal fun VolumeTile(
    title: String,
    volume: Int?,
    muted: Boolean?,
    @DrawableRes volumeIcon: Int,
    @DrawableRes mutedIcon: Int,
    @DrawableRes outputsIcon: Int,
    muteLabel: String,
    unmuteLabel: String,
    outputsLabel: String,
    onVolume: (Int) -> Unit,
    onToggleMute: () -> Unit,
    onOutputs: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val scheme = MaterialTheme.colorScheme
    var dragging by remember { mutableStateOf(false) }
    var position by remember { mutableFloatStateOf((volume ?: 0).toFloat()) }
    if (!dragging && volume != null) position = volume.toFloat()
    Tile(scheme.surfaceContainerHigh, scheme.onSurface, modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onToggleMute, enabled = muted != null) {
                AnimatedContent(targetState = muted == true, label = "volume icon") { isMuted ->
                    Symbol(if (isMuted) mutedIcon else volumeIcon, contentDescription = if (isMuted) unmuteLabel else muteLabel)
                }
            }
            Column(Modifier.weight(1f).padding(horizontal = 4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(title, style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
                    RollingText(if (volume == null) "—" else "${position.toInt()}%", Figures.small)
                }
                Slider(
                    value = position,
                    onValueChange = { dragging = true; position = it },
                    onValueChangeFinished = { dragging = false; onVolume(position.toInt()) },
                    valueRange = 0f..100f,
                    enabled = volume != null,
                )
            }
            IconButton(onClick = onOutputs) { Symbol(outputsIcon, contentDescription = outputsLabel) }
        }
    }
}

internal data class PowerButton(@DrawableRes val icon: Int, val label: String, val onClick: () -> Unit)

@Composable
internal fun PowerRow(buttons: List<PowerButton>, busy: Boolean, modifier: Modifier = Modifier) {
    val stacked = buttons.size > 2
    Row(modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        buttons.forEach { button ->
            val interaction = remember { MutableInteractionSource() }
            FilledTonalButton(
                onClick = button.onClick,
                enabled = !busy,
                interactionSource = interaction,
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = if (stacked) 10.dp else 8.dp),
                modifier = Modifier.weight(1f).fillMaxHeight().heightIn(min = 56.dp).pressScale(interaction),
            ) {
                if (stacked) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Symbol(button.icon, contentDescription = null, modifier = Modifier.size(20.dp))
                        Spacer(Modifier.height(4.dp))
                        Text(button.label, textAlign = TextAlign.Center, maxLines = 1)
                    }
                } else {
                    Symbol(button.icon, contentDescription = null, modifier = Modifier.size(20.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(button.label, textAlign = TextAlign.Center, maxLines = 1)
                }
            }
        }
    }
}

@Composable
internal fun SkeletonBar(modifier: Modifier) {
    Box(modifier.background(LocalContentColor.current.copy(alpha = 0.12f), Corners.small))
}
