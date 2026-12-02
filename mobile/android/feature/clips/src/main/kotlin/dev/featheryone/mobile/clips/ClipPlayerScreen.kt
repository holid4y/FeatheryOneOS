@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)

package dev.featheryone.mobile.clips

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.media3.common.MediaItem
import dev.featheryone.mobile.designsystem.Formats
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.media.VideoPlayer
import dev.featheryone.mobile.media.rememberPlaybackState
import dev.featheryone.mobile.media.rememberVideoPlayer
import dev.featheryone.mobile.media.selectAudioTrack
import dev.featheryone.mobile.transfers.TransferInfo
import okhttp3.OkHttpClient

@Composable
fun ClipPlayerScreen(
    viewModel: ClipPlayerViewModel,
    mediaClient: OkHttpClient,
    snackbar: SnackbarHostState,
    onBack: () -> Unit,
    onGone: () -> Unit,
    onEdit: () -> Unit = {},
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    LaunchedEffect(viewModel) { viewModel.events.collect { snackbar.showSnackbar(it) } }
    LaunchedEffect(state.gone) { if (state.gone) onGone() }

    
    val transfers by viewModel.transferList.collectAsStateWithLifecycle(initialValue = emptyList())
    LaunchedEffect(state.sharing, transfers) {
        val sharing = state.sharing ?: return@LaunchedEffect
        val transfer = transfers.firstOrNull { it.id == sharing } ?: return@LaunchedEffect
        if (transfer.state == TransferInfo.State.DONE && transfer.uri != null) {
            viewModel.shared()
            val send = Intent(Intent.ACTION_SEND).setType("video/mp4").putExtra(Intent.EXTRA_STREAM, Uri.parse(transfer.uri))
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            context.startActivity(Intent.createChooser(send, null))
        } else if (transfer.state == TransferInfo.State.FAILED || transfer.state == TransferInfo.State.CANCELLED) {
            viewModel.shared()
        }
    }

    val player = rememberVideoPlayer(mediaClient)
    val playback = rememberPlaybackState(player)
    LaunchedEffect(viewModel.streamUrl) {
        val url = viewModel.streamUrl ?: return@LaunchedEffect
        player.setMediaItem(MediaItem.fromUri(url))
        player.prepare()
        player.playWhenReady = true
    }
    LaunchedEffect(playback.audioTracks, state.track) {
        if (playback.audioTracks > state.track) player.selectAudioTrack(state.track)
    }

    var mixSheet by remember { mutableStateOf<Boolean?>(null) }   
    var askTrash by remember { mutableStateOf(false) }
    val meta = state.meta

    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            navigationIcon = { IconButton(onClick = onBack) { Symbol(Symbols.back, stringResource(R.string.player_back)) } },
            title = {
                Column {
                    Text(shortGame(meta?.game) ?: stringResource(R.string.clips_title), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    meta?.let { Text(Formats.day(it.time), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                }
            },
        )
        VideoPlayer(player, playback, Modifier.fillMaxWidth().aspectRatio(16f / 9f))
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(16.dp)) {
            state.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (meta != null) {
                if (meta.tracks.isEmpty()) {
                    Text(stringResource(R.string.player_no_audio), style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    Text(stringResource(R.string.player_listen), style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 4.dp)) {
                    meta.tracks.forEachIndexed { index, track ->
                        FilterChip(
                            selected = state.track == index,
                            onClick = { viewModel.selectTrack(index) },
                            label = { Text(track.label) },
                            leadingIcon = if (state.track == index) ({ Symbol(Symbols.audioTrack, null, Modifier.size(18.dp)) }) else null,
                        )
                    }
                }
                Text(
                    listOfNotNull(
                        if (meta.width != null && meta.height != null) "${meta.width}×${meta.height}" else null,
                        meta.fps?.let { "${it.toInt()} fps" },
                        meta.codec?.uppercase(),
                        Formats.bytes(meta.size),
                        Formats.duration(meta.duration),
                    ).joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 8.dp),
                )
                if (meta.editable && meta.duration != null) {
                    FilledTonalButton(onClick = onEdit, modifier = Modifier.fillMaxWidth().padding(top = 16.dp)) {
                        Symbol(Symbols.edit, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.player_edit))
                    }
                }
                Spacer(Modifier.height(20.dp))
                Text(stringResource(R.string.player_save), style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 4.dp)) {
                    FilledTonalButton(onClick = viewModel::saveOriginal, modifier = Modifier.weight(1f)) {
                        Symbol(Symbols.download, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.player_save_original))
                    }
                    FilledTonalButton(onClick = { mixSheet = false }, enabled = meta.tracks.size > 1, modifier = Modifier.weight(1f)) {
                        Symbol(Symbols.audioTrack, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.player_save_mix))
                    }
                }
                if (meta.tracks.isNotEmpty()) Text(pluralStringResource(R.plurals.player_original_hint, meta.tracks.size, meta.tracks.size), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
                
                Button(onClick = { if (meta.tracks.size > 1) mixSheet = true else viewModel.saveMix(share = true) },
                    enabled = state.sharing == null, modifier = Modifier.fillMaxWidth().padding(top = 12.dp)) {
                    Symbol(Symbols.share, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.player_share))
                }
                if (!meta.deletable) {
                    Text(stringResource(R.string.player_medal_readonly), style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 20.dp))
                } else Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 20.dp)) {
                    OutlinedButton(onClick = { askTrash = true }, enabled = "trash" !in state.busy, modifier = Modifier.weight(1f)) {
                        Symbol(Symbols.trash, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.player_trash))
                    }
                    TextButton(onClick = viewModel::prepareDelete, enabled = "delete" !in state.busy, modifier = Modifier.weight(1f)) {
                        Text(stringResource(R.string.player_delete), color = MaterialTheme.colorScheme.error)
                    }
                }
            }
        }
    }

    mixSheet?.let { share ->
        ModalBottomSheet(onDismissRequest = { mixSheet = null }) {
            Text(stringResource(R.string.player_mix_title), style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp))
            Text(stringResource(R.string.player_mix_hint), style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 24.dp))
            meta?.tracks?.forEach { track ->
                ListItem(
                    headlineContent = { Text(track.label) },
                    leadingContent = { Checkbox(checked = track.index in state.mix, onCheckedChange = { viewModel.toggleMix(track.index) }) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.padding(horizontal = 8.dp),
                )
            }
            Button(onClick = { viewModel.saveMix(share); mixSheet = null },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 16.dp)) {
                Text(stringResource(if (share) R.string.player_mix_share else R.string.player_mix_save))
            }
        }
    }

    if (askTrash) {
        AlertDialog(
            onDismissRequest = { askTrash = false },
            icon = { Symbol(Symbols.trash, null) },
            title = { Text(stringResource(R.string.player_trash_question)) },
            text = { Text(stringResource(R.string.player_trash_detail)) },
            confirmButton = { TextButton(onClick = { askTrash = false; viewModel.trash() }) { Text(stringResource(R.string.player_trash)) } },
            dismissButton = { TextButton(onClick = { askTrash = false }) { Text(stringResource(R.string.player_cancel)) } },
        )
    }
    state.confirmDelete?.let { prepared ->
        AlertDialog(
            onDismissRequest = viewModel::dismissDelete,
            icon = { Symbol(Symbols.deleteForever, null) },
            title = { Text(stringResource(R.string.player_delete_question)) },
            text = { Column(verticalArrangement = Arrangement.spacedBy(6.dp)) { prepared.summary.forEach { Text(it) } } },
            confirmButton = {
                TextButton(onClick = viewModel::confirmDelete) {
                    Text(stringResource(R.string.player_delete), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = viewModel::dismissDelete) { Text(stringResource(R.string.player_cancel)) } },
        )
    }
}
