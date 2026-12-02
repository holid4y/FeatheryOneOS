@file:OptIn(ExperimentalMaterial3Api::class)

package dev.featheryone.mobile.files

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.Formats
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.transfers.Direction
import dev.featheryone.mobile.transfers.TransferInfo
import dev.featheryone.mobile.transfers.TransferInfo.State
import dev.featheryone.mobile.transfers.TransferQueue

@Composable
fun TransfersScreen(transfers: TransferQueue, onBack: () -> Unit) {
    val list by transfers.all.collectAsStateWithLifecycle(initialValue = emptyList())
    val context = LocalContext.current
    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            navigationIcon = { IconButton(onClick = onBack) { Symbol(Symbols.back, stringResource(R.string.files_back)) } },
            title = { Text(stringResource(R.string.transfers_title)) },
        )
        if (list.isEmpty()) {
            Text(stringResource(R.string.transfers_empty), style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(24.dp))
            return
        }
        LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxSize().navigationBarsPadding()) {
            items(list, key = { it.id }) { transfer ->
                TransferRow(transfer,
                    onCancel = { transfers.cancel(transfer.id) },
                    onRetry = { transfers.retry(transfer.id) },
                    onOpen = { uri -> context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(uri)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)) },
                    onShare = { uri ->
                        val send = Intent(Intent.ACTION_SEND).setType(context.contentResolver.getType(Uri.parse(uri)) ?: "*/*")
                            .putExtra(Intent.EXTRA_STREAM, Uri.parse(uri)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        context.startActivity(Intent.createChooser(send, null))
                    },
                    modifier = Modifier.animateItem())
            }
        }
    }
}

@Composable
private fun TransferRow(
    transfer: TransferInfo,
    onCancel: () -> Unit,
    onRetry: () -> Unit,
    onOpen: (String) -> Unit,
    onShare: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(shape = Corners.extraLarge, color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Symbol(if (transfer.direction == Direction.DOWNLOAD) Symbols.download else Symbols.upload, null,
                    tint = when (transfer.state) {
                        State.FAILED -> MaterialTheme.colorScheme.error
                        State.DONE -> MaterialTheme.colorScheme.primary
                        else -> MaterialTheme.colorScheme.onSurfaceVariant
                    })
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(transfer.name, style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Text(status(transfer), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (transfer.state == State.RUNNING || transfer.state == State.WAITING) {
                val fraction = transfer.fraction
                if (fraction != null) LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth().padding(top = 12.dp))
                else LinearProgressIndicator(modifier = Modifier.fillMaxWidth().padding(top = 12.dp))
            }
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), horizontalArrangement = Arrangement.End) {
                when (transfer.state) {
                    State.RUNNING, State.WAITING -> TextButton(onClick = onCancel) { Text(stringResource(R.string.transfers_cancel)) }
                    State.FAILED, State.CANCELLED -> TextButton(onClick = onRetry) { Text(stringResource(R.string.transfers_retry)) }
                    State.DONE -> transfer.uri?.takeIf { it.startsWith("content:") }?.let { uri ->
                        TextButton(onClick = { onShare(uri) }) { Text(stringResource(R.string.transfers_share)) }
                        TextButton(onClick = { onOpen(uri) }) { Text(stringResource(R.string.transfers_open)) }
                    }
                }
            }
        }
    }
}

@Composable
private fun status(t: TransferInfo): String = when (t.state) {
    State.WAITING -> stringResource(R.string.transfers_waiting)
    State.RUNNING -> stringResource(R.string.transfers_progress, Formats.bytes(t.done), if (t.total > 0) Formats.bytes(t.total) else "?")
    State.DONE -> stringResource(R.string.transfers_done) + if (t.total > 0) " · ${Formats.bytes(t.total)}" else ""
    State.FAILED -> stringResource(R.string.transfers_failed, t.error ?: "no details")
    State.CANCELLED -> stringResource(R.string.transfers_cancelled)
}
