@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)

package dev.featheryone.mobile.clips

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import coil3.compose.AsyncImage
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.Figures
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.media.VideoSurface
import dev.featheryone.mobile.media.rememberPlaybackState
import dev.featheryone.mobile.media.rememberVideoPlayer
import dev.featheryone.mobile.media.selectAudioTrack
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import okhttp3.OkHttpClient

@Composable
fun ClipEditorScreen(
    viewModel: ClipEditorViewModel,
    mediaClient: OkHttpClient,
    snackbar: SnackbarHostState,
    onBack: () -> Unit,
    onOpen: (String) -> Unit,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.events.collect { snackbar.showSnackbar(it) } }
    LaunchedEffect(viewModel) { viewModel.done.collect(onOpen) }

    val player = rememberVideoPlayer(mediaClient)
    val playback = rememberPlaybackState(player)
    LaunchedEffect(viewModel.streamUrl) {
        val url = viewModel.streamUrl ?: return@LaunchedEffect
        player.setMediaItem(MediaItem.fromUri(url))
        player.repeatMode = Player.REPEAT_MODE_OFF
        player.prepare()
        player.playWhenReady = true
    }
    LaunchedEffect(playback.audioTracks, state.listening) {
        if (playback.audioTracks > state.listening) player.selectAudioTrack(state.listening)
    }
    val draft = state.draft
    
    val range by rememberUpdatedState(draft?.let { (it.start * 1000).toLong() to (it.end * 1000).toLong() })
    LaunchedEffect(playback.playing) {
        while (playback.playing) {
            range?.let { (start, end) ->
                val at = player.currentPosition
                if (at >= end || at < start - 300) player.seekTo(start)
            }
            delay(40)
        }
    }

    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            navigationIcon = { IconButton(onClick = onBack) { Symbol(Symbols.back, stringResource(R.string.player_back)) } },
            title = {
                Column {
                    Text(stringResource(R.string.editor_title))
                    state.meta?.let {
                        Text(it.name, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            },
        )
        Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).background(Color.Black), contentAlignment = Alignment.Center) {
            if (draft != null) {
                Box(Modifier.aspectRatio(draft.width.toFloat() / draft.height)) {
                    VideoSurface(player, Modifier.fillMaxSize())
                    if (draft.shape != CropShape.NONE) {
                        CropOverlay(draft, enabled = !state.working, onChange = viewModel::setCrop, modifier = Modifier.fillMaxSize())
                    }
                }
            }
            playback.error?.let { Text(it, color = Color.White, modifier = Modifier.padding(24.dp)) }
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).navigationBarsPadding().padding(16.dp)) {
            state.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (draft != null && state.error == null) {
                TrimSection(draft, viewModel.framesUrl, playback.position / 1000.0, playback.playing, !state.working,
                    onRange = viewModel::setRange,
                    onSeek = { player.seekTo((it * 1000).toLong()) },
                    onPlay = { if (playback.playing) player.pause() else player.play() },
                    onStartHere = { viewModel.startAt(player.currentPosition / 1000.0) },
                    onEndHere = { viewModel.endAt(player.currentPosition / 1000.0) })
                Spacer(Modifier.height(24.dp))
                CropSection(draft, !state.working, viewModel::setShape)
                Spacer(Modifier.height(24.dp))
                AudioSection(draft, state.listening, !state.working, viewModel)
                Spacer(Modifier.height(24.dp))
                SaveSection(state, draft, viewModel)
            }
        }
    }
}

@Composable
private fun SectionTitle(text: String, trailing: String? = null) {
    Row(Modifier.fillMaxWidth().padding(bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(text, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
        trailing?.let { Text(it, style = Figures.small, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    }
}

@Composable
private fun TrimSection(
    draft: EditDraft,
    framesUrl: String?,
    position: Double,
    playing: Boolean,
    enabled: Boolean,
    onRange: (Double, Double) -> Unit,
    onSeek: (Double) -> Unit,
    onPlay: () -> Unit,
    onStartHere: () -> Unit,
    onEndHere: () -> Unit,
) {
    SectionTitle(stringResource(R.string.editor_trim), "${cutClock(draft.start)} – ${cutClock(draft.end)} · ${cutClock(draft.length)}")
    Filmstrip(draft, framesUrl, position, enabled, onRange, onSeek)
    Row(Modifier.fillMaxWidth().padding(top = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically) {
        FilledTonalIconButton(onClick = onPlay) {
            Symbol(if (playing) Symbols.pause else Symbols.play, stringResource(if (playing) R.string.editor_pause else R.string.editor_play))
        }
        OutlinedButton(onClick = onStartHere, enabled = enabled, modifier = Modifier.weight(1f)) { Text(stringResource(R.string.editor_start_here)) }
        OutlinedButton(onClick = onEndHere, enabled = enabled, modifier = Modifier.weight(1f)) { Text(stringResource(R.string.editor_end_here)) }
    }
    Text(stringResource(R.string.editor_trim_hint, cutClock(position)), style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp))
}

private enum class Handle { START, END, NONE }

@Composable
private fun Filmstrip(
    draft: EditDraft,
    framesUrl: String?,
    position: Double,
    enabled: Boolean,
    onRange: (Double, Double) -> Unit,
    onSeek: (Double) -> Unit,
) {
    val scheme = MaterialTheme.colorScheme
    val current by rememberUpdatedState(draft)
    val handleReach = with(LocalDensity.current) { 32.dp.toPx() }
    val description = stringResource(R.string.editor_filmstrip, cutClock(draft.start), cutClock(draft.end))
    BoxWithConstraints(
        Modifier.fillMaxWidth().height(64.dp).clip(Corners.medium).background(scheme.surfaceContainerHigh)
            .semantics { contentDescription = description },
    ) {
        AsyncImage(model = framesUrl, contentDescription = null, contentScale = ContentScale.FillBounds, modifier = Modifier.fillMaxSize())
        val widthPx = constraints.maxWidth.toFloat()
        Canvas(
            Modifier.fillMaxSize()
                .pointerInput(enabled, widthPx) {
                    if (!enabled) return@pointerInput
                    detectTapGestures { offset -> onSeek(offset.x / widthPx * current.duration) }
                }
                .pointerInput(enabled, widthPx) {
                    if (!enabled) return@pointerInput
                    var handle = Handle.NONE
                    var x = 0f
                    detectDragGestures(
                        onDragStart = { offset ->
                            x = offset.x
                            val startX = (current.start / current.duration).toFloat() * widthPx
                            val endX = (current.end / current.duration).toFloat() * widthPx
                            handle = when {
                                abs(x - startX) <= handleReach && abs(x - startX) <= abs(x - endX) -> Handle.START
                                abs(x - endX) <= handleReach -> Handle.END
                                else -> Handle.NONE
                            }
                        },
                        onDrag = { change, _ ->
                            change.consume()
                            
                            x = change.position.x.coerceIn(0f, widthPx)
                            val seconds = x / widthPx * current.duration
                            when (handle) {
                                Handle.START -> onRange(seconds, current.end)
                                Handle.END -> onRange(current.start, seconds)
                                Handle.NONE -> onSeek(seconds)
                            }
                        },
                        onDragEnd = {
                            when (handle) {
                                Handle.START -> onSeek(current.start)
                                Handle.END -> onSeek((current.end - 1.5).coerceAtLeast(current.start))
                                Handle.NONE -> Unit
                            }
                        },
                    )
                },
        ) {
            val startX = (draft.start / draft.duration).toFloat() * size.width
            val endX = (draft.end / draft.duration).toFloat() * size.width
            val dim = scheme.scrim.copy(alpha = 0.6f)
            drawRect(dim, Offset.Zero, Size(startX, size.height))
            drawRect(dim, Offset(endX, 0f), Size(size.width - endX, size.height))
            val stroke = 3.dp.toPx()
            drawRoundRect(scheme.primary, Offset(startX + stroke / 2, stroke / 2), Size(endX - startX - stroke, size.height - stroke),
                CornerRadius(10.dp.toPx()), style = Stroke(stroke))
            val grip = 10.dp.toPx()
            drawRoundRect(scheme.primary, Offset(startX, 0f), Size(grip, size.height), CornerRadius(8.dp.toPx()))
            drawRoundRect(scheme.primary, Offset(endX - grip, 0f), Size(grip, size.height), CornerRadius(8.dp.toPx()))
            val lineY = size.height * 0.3f
            listOf(startX + grip / 2, endX - grip / 2).forEach { cx ->
                drawLine(scheme.onPrimary, Offset(cx, lineY), Offset(cx, size.height - lineY), 2.dp.toPx())
            }
            val playX = (position / draft.duration).toFloat().coerceIn(0f, 1f) * size.width
            drawLine(Color.White, Offset(playX, 0f), Offset(playX, size.height), 2.dp.toPx())
        }
    }
}

@Composable
private fun CropSection(draft: EditDraft, enabled: Boolean, onShape: (CropShape) -> Unit) {
    val pixels = draft.cropPixels()
    SectionTitle(stringResource(R.string.editor_crop), pixels?.let { "${it.width}×${it.height}" } ?: "${draft.width}×${draft.height}")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        CropShape.entries.forEach { shape ->
            FilterChip(
                selected = draft.shape == shape,
                onClick = { onShape(shape) },
                enabled = enabled,
                label = { Text(stringResource(shapeLabel(shape))) },
                leadingIcon = if (draft.shape == shape && shape != CropShape.NONE) ({ Symbol(Symbols.crop, null, Modifier.size(18.dp)) }) else null,
            )
        }
    }
    if (draft.shape != CropShape.NONE) {
        Text(stringResource(R.string.editor_crop_hint), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp))
    }
}

private fun shapeLabel(shape: CropShape) = when (shape) {
    CropShape.NONE -> R.string.editor_crop_none
    CropShape.FREE -> R.string.editor_crop_free
    CropShape.WIDE -> R.string.editor_crop_wide
    CropShape.TALL -> R.string.editor_crop_tall
    CropShape.SQUARE -> R.string.editor_crop_square
    CropShape.CLASSIC -> R.string.editor_crop_classic
}

@Composable
private fun CropOverlay(draft: EditDraft, enabled: Boolean, onChange: (CropBox) -> Unit, modifier: Modifier = Modifier) {
    val current by rememberUpdatedState(draft)
    val reach = with(LocalDensity.current) { 28.dp.toPx() }
    Canvas(
        modifier.pointerInput(enabled) {
            if (!enabled) return@pointerInput
            var corner: Corner? = null
            var moving = false
            detectDragGestures(
                onDragStart = { o ->
                    val box = current.crop
                    val w = size.width.toFloat()
                    val h = size.height.toFloat()
                    val corners = mapOf(
                        Corner.TOP_LEFT to Offset(box.left * w, box.top * h),
                        Corner.TOP_RIGHT to Offset(box.right * w, box.top * h),
                        Corner.BOTTOM_LEFT to Offset(box.left * w, box.bottom * h),
                        Corner.BOTTOM_RIGHT to Offset(box.right * w, box.bottom * h),
                    )
                    corner = corners.minByOrNull { (o - it.value).getDistance() }?.takeIf { (o - it.value).getDistance() <= reach }?.key
                    moving = corner == null && o.x / w in box.left..box.right && o.y / h in box.top..box.bottom
                },
                onDrag = { change, amount ->
                    change.consume()
                    val d = current
                    val dx = amount.x / size.width
                    val dy = amount.y / size.height
                    val target = corner
                    when {
                        target != null -> onChange(CropMath.resize(d.crop, target, dx, dy, d.shape.ratio, d.width, d.height,
                            EditDraft.MIN_CROP.toFloat() / d.width, EditDraft.MIN_CROP.toFloat() / d.height))
                        moving -> onChange(CropMath.move(d.crop, dx, dy))
                    }
                },
            )
        },
    ) {
        val box = draft.crop
        val l = box.left * size.width
        val t = box.top * size.height
        val r = box.right * size.width
        val b = box.bottom * size.height
        val dim = Color.Black.copy(alpha = 0.55f)
        drawRect(dim, Offset.Zero, Size(size.width, t))
        drawRect(dim, Offset(0f, b), Size(size.width, size.height - b))
        drawRect(dim, Offset(0f, t), Size(l, b - t))
        drawRect(dim, Offset(r, t), Size(size.width - r, b - t))
        drawRect(Color.White, Offset(l, t), Size(r - l, b - t), style = Stroke(1.5.dp.toPx()))
        val thin = Color.White.copy(alpha = 0.35f)
        for (i in 1..2) {
            val x = l + (r - l) * i / 3f
            val y = t + (b - t) * i / 3f
            drawLine(thin, Offset(x, t), Offset(x, b), 1.dp.toPx())
            drawLine(thin, Offset(l, y), Offset(r, y), 1.dp.toPx())
        }
        val arm = 18.dp.toPx()
        val width = 4.dp.toPx()
        listOf(Offset(l, t) to Offset(1f, 1f), Offset(r, t) to Offset(-1f, 1f), Offset(l, b) to Offset(1f, -1f), Offset(r, b) to Offset(-1f, -1f))
            .forEach { (p, dir) ->
                drawLine(Color.White, p, Offset(p.x + arm * dir.x, p.y), width)
                drawLine(Color.White, p, Offset(p.x, p.y + arm * dir.y), width)
            }
    }
}

@Composable
private fun AudioSection(draft: EditDraft, listening: Int, enabled: Boolean, viewModel: ClipEditorViewModel) {
    if (draft.tracks.isEmpty()) {
        SectionTitle(stringResource(R.string.editor_audio))
        Text(stringResource(R.string.editor_no_audio), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    SectionTitle(stringResource(R.string.editor_audio))
    draft.tracks.forEachIndexed { position, track ->
        Column(Modifier.padding(bottom = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Switch(checked = track.enabled, onCheckedChange = { viewModel.setTrack(track.index, it) }, enabled = enabled)
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(track.label, style = MaterialTheme.typography.titleSmall)
                    Text(if (track.kept) "${track.volume}%" else stringResource(R.string.editor_track_out),
                        style = Figures.small, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                val selected = listening == position
                IconButton(onClick = { viewModel.listen(position) },
                    colors = if (selected) IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.primary)
                    else IconButtonDefaults.iconButtonColors()) {
                    Symbol(if (selected) Symbols.volume else Symbols.audioTrack, stringResource(R.string.editor_listen, track.label))
                }
            }
            Slider(value = track.volume.toFloat(), onValueChange = { viewModel.setVolume(track.index, (it / 5).roundToInt() * 5) },
                valueRange = 0f..200f, enabled = enabled && track.enabled)
        }
    }
    Text(stringResource(R.string.editor_listen_hint), style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant)
    val canMix = draft.kept.size > 1
    Row(Modifier.fillMaxWidth().padding(top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.editor_mix), style = MaterialTheme.typography.titleSmall)
            Text(stringResource(R.string.editor_mix_hint), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Spacer(Modifier.width(12.dp))
        Switch(checked = draft.mix && canMix, onCheckedChange = viewModel::setMix, enabled = enabled && canMix)
    }
}

@Composable
private fun SaveSection(state: EditorUiState, draft: EditDraft, viewModel: ClipEditorViewModel) {
    val pixels = draft.cropPixels()
    val audio = when {
        draft.kept.isEmpty() -> stringResource(R.string.editor_summary_silent)
        draft.mixes -> pluralStringResource(R.plurals.editor_summary_mixed, draft.kept.size, draft.kept.size)
        else -> pluralStringResource(R.plurals.editor_summary_tracks, draft.kept.size, draft.kept.size)
    }
    val summary = listOfNotNull(
        stringResource(R.string.editor_summary_length, cutClock(draft.length)),
        pixels?.let { stringResource(R.string.editor_summary_crop, it.width, it.height) },
        audio,
    ).joinToString(" · ")
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = Corners.extraLarge, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(20.dp)) {
            Text(summary, style = MaterialTheme.typography.titleSmall)
            Text(stringResource(if (draft.recodesVideo) R.string.editor_recode_hint else R.string.editor_copy_hint),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 4.dp))
            Text(stringResource(if (state.meta?.source == "medal") R.string.editor_medal_hint else R.string.editor_original_hint),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            val job = state.job
            if (state.working) {
                val progress = (job?.progress ?: 0.0).toFloat()
                LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth().padding(top = 16.dp))
                Row(Modifier.fillMaxWidth().padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.editor_working, (progress * 100).roundToInt()), style = Figures.small, modifier = Modifier.weight(1f))
                    TextButton(onClick = viewModel::cancel, enabled = job?.running == true) { Text(stringResource(R.string.editor_cancel)) }
                }
            } else {
                Button(onClick = viewModel::save, enabled = draft.problem == null, modifier = Modifier.fillMaxWidth().padding(top = 16.dp)) {
                    Symbol(Symbols.cut, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.editor_save))
                }
                draft.problem?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(top = 6.dp))
                }
            }
        }
    }
}
