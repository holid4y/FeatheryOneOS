@file:OptIn(ExperimentalMaterial3Api::class)

package dev.featheryone.mobile.system

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.Formats
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.designsystem.entrance
import dev.featheryone.mobile.model.SystemStatus
import dev.featheryone.mobile.model.UpdatePhase
import dev.featheryone.mobile.model.UpdateState
import dev.featheryone.mobile.model.Versions

@Composable
fun SystemScreen(viewModel: SystemViewModel, snackbar: SnackbarHostState, onSettings: () -> Unit) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.events.collect { snackbar.showSnackbar(it) } }
    val scroll = TopAppBarDefaults.pinnedScrollBehavior()
    val started = stringResource(R.string.system_snapshot_started)
    val updating = stringResource(R.string.system_update_started)
    val restarting = stringResource(R.string.system_restart_started)
    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            title = { Text(stringResource(R.string.system_title)) },
            actions = { IconButton(onClick = onSettings) { Symbol(Symbols.settings, stringResource(R.string.system_settings)) } },
            colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.surface,
                scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer),
            scrollBehavior = scroll,
        )
        PullToRefreshBox(isRefreshing = state.refreshing, onRefresh = viewModel::refresh,
            modifier = Modifier.weight(1f).nestedScroll(scroll.nestedScrollConnection)) {
            val status = state.status
            when {
                state.loading -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                status == null -> Column(Modifier.fillMaxSize().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(state.error.orEmpty(), color = MaterialTheme.colorScheme.onSurfaceVariant)
                    TextButton(onClick = viewModel::refresh) { Text(stringResource(R.string.system_retry)) }
                }
                else -> Column(
                    Modifier.fillMaxSize().verticalScroll(rememberScrollState()).navigationBarsPadding()
                        .padding(start = 16.dp, end = 16.dp, bottom = 24.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    
                    val linux = status.os != "windows"
                    if (linux) Backups(status, Modifier.entrance(0, play = true))
                    Maintenance(state, viewModel, linux, Modifier.entrance(1, play = true))
                    if (linux) {
                        Snapshots(status, state.busy, onCreate = viewModel::askSnapshot, modifier = Modifier.entrance(1, play = true))
                        Updates(status, state.update, Modifier.entrance(2, play = true))
                    }
                    state.versions?.let { VersionsCard(it, Modifier.entrance(3, play = true)) }
                    status.git?.let { git ->
                        Card(stringResource(R.string.system_repo), Modifier.entrance(4, play = true)) {
                            Text(stringResource(R.string.system_repo_dirty, git.publicDirty ?: 0, git.privateDirty ?: 0),
                                style = MaterialTheme.typography.bodyMedium)
                            git.publicLast?.let {
                                Text(stringResource(R.string.system_repo_last, Formats.day(it)), style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                    status.warnings.forEach {
                        Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
    state.confirm?.let { pending ->
        val (icon, title) = when (pending) {
            is PendingAction.Snapshot -> Symbols.recent to stringResource(R.string.system_snapshot_question)
            is PendingAction.Update -> Symbols.download to stringResource(R.string.system_update_question)
            is PendingAction.Restart -> Symbols.refresh to stringResource(R.string.system_restart_question, restartLabel(pending.name))
        }
        AlertDialog(
            onDismissRequest = viewModel::dismiss,
            icon = { Symbol(icon, null) },
            title = { Text(title) },
            text = { Column(verticalArrangement = Arrangement.spacedBy(6.dp)) { pending.prepared.summary.forEach { Text(it) } } },
            confirmButton = {
                TextButton(onClick = {
                    viewModel.confirm { when (it) {
                        is PendingAction.Snapshot -> started
                        is PendingAction.Update -> updating
                        is PendingAction.Restart -> restarting
                    } }
                }) {
                    Text(stringResource(when (pending) {
                        is PendingAction.Snapshot -> R.string.system_snapshot_confirm
                        is PendingAction.Update -> R.string.system_update_confirm
                        is PendingAction.Restart -> R.string.system_restart_confirm
                    }))
                }
            },
            dismissButton = { TextButton(onClick = viewModel::dismiss) { Text(stringResource(R.string.system_cancel)) } },
        )
    }
}

@Composable
private fun Card(title: String, modifier: Modifier = Modifier, body: @Composable ColumnScope.() -> Unit) {
    Surface(shape = Corners.extraLarge, color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = modifier.fillMaxWidth()) {
        Column(Modifier.padding(20.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            Spacer(Modifier.size(8.dp))
            body()
        }
    }
}

@Composable
private fun Line(name: String, value: String, warn: Boolean = false, detail: String? = null) {
    Row(Modifier.fillMaxWidth().heightIn(min = 36.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(name, style = MaterialTheme.typography.bodyMedium)
            detail?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        Spacer(Modifier.width(12.dp))
        
        Text(value, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis,
            textAlign = TextAlign.End, modifier = Modifier.widthIn(max = 180.dp),
            color = if (warn) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun Backups(status: SystemStatus, modifier: Modifier) {
    Card(stringResource(R.string.system_backups), modifier) {
        listOf("disco" to R.string.system_mirror_disk, "servidor" to R.string.system_mirror_server).forEach { (key, label) ->
            val dest = status.backup[key]
            BackupLine(stringResource(label), dest?.lastOk, dest?.lastError, dest?.optional == true)
        }
        listOf("disco" to R.string.system_home_disk, "servidor" to R.string.system_home_server).forEach { (key, label) ->
            val dest = status.homeBackup[key]
            BackupLine(stringResource(label), dest?.lastOk, dest?.lastError, dest?.optional == true,
                covered = dest?.coveredBytes?.let { stringResource(R.string.system_protected, Formats.bytes(it)) })
        }
    }
}

@Composable
private fun BackupLine(name: String, lastOk: String?, error: String?, optional: Boolean, covered: String? = null) {
    val never = stringResource(R.string.system_never)
    val value = when {
        error != null && optional -> stringResource(R.string.system_backup_optional_off)
        error != null -> stringResource(R.string.system_backup_failed)
        else -> lastOk?.let(Formats::day) ?: never
    }
    val detail = when {
        error != null -> listOfNotNull(lastOk?.let { stringResource(R.string.system_backup_last_ok, Formats.day(it)) }, error)
            .joinToString(" · ")
        else -> covered
    }
    Line(name, value, warn = error != null && !optional, detail = detail)
}

@Composable
private fun Maintenance(state: SystemUiState, viewModel: SystemViewModel, canUpdate: Boolean, modifier: Modifier) {
    val update = state.update
    val busy = update?.busy == true
    val checkStarted = stringResource(R.string.system_check_started)
    Card(stringResource(R.string.system_maintenance), modifier) {
        if (canUpdate) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                FilledTonalButton(onClick = viewModel::askUpdate, enabled = !state.busy && !busy) {
                    Symbol(Symbols.download, null, Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.system_update), maxLines = 1)
                }
                TextButton(onClick = { viewModel.checkUpdates(checkStarted) }, enabled = !state.busy && !busy) {
                    Text(stringResource(R.string.system_check), maxLines = 1, softWrap = false)
                }
            }
            update?.let { UpdatePhaseLine(it) }
        }
        Text(stringResource(R.string.system_restart), style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 16.dp, bottom = 4.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf("bluetooth", "rede", "tailscale").forEach { name ->
                OutlinedButton(onClick = { viewModel.askRestart(name) }, enabled = !state.busy, modifier = Modifier.weight(1f),
                    contentPadding = PaddingValues(horizontal = 8.dp)) {
                    Text(restartLabel(name), maxLines = 1)
                }
            }
        }
    }
}

@Composable
private fun UpdatePhaseLine(update: UpdateState) {
    val scheme = MaterialTheme.colorScheme
    when (update.phase) {
        UpdatePhase.CHECKING, UpdatePhase.UPDATING -> {
            LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 12.dp))
            val text = if (update.phase == UpdatePhase.CHECKING) stringResource(R.string.system_checking)
                else update.step ?: update.log.lastOrNull() ?: stringResource(R.string.system_update_starting)
            Text(text, style = MaterialTheme.typography.bodySmall, color = scheme.onSurfaceVariant, maxLines = 2,
                overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 6.dp))
        }
        UpdatePhase.DONE -> Outcome(Symbols.ok, scheme.primary, stringResource(R.string.system_update_done))
        UpdatePhase.REBOOT -> Outcome(Symbols.reboot, scheme.primary, stringResource(R.string.system_update_reboot))
        UpdatePhase.FAILED -> Outcome(Symbols.error, scheme.error,
            update.error?.let { stringResource(R.string.system_update_failed, it) } ?: stringResource(R.string.system_update_failed_unknown))
        UpdatePhase.IDLE -> update.system?.text?.let { Outcome(Symbols.info, scheme.onSurfaceVariant, it) }
    }
}

@Composable
private fun Outcome(icon: Int, tint: androidx.compose.ui.graphics.Color, text: String) {
    Row(Modifier.padding(top = 12.dp), verticalAlignment = Alignment.Top) {
        Symbol(icon, null, Modifier.size(18.dp), tint = tint)
        Spacer(Modifier.width(8.dp))
        Text(text, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun restartLabel(name: String) = stringResource(when (name) {
    "bluetooth" -> R.string.system_restart_bluetooth
    "rede" -> R.string.system_restart_network
    else -> R.string.system_restart_tailscale
})

@Composable
private fun Snapshots(status: SystemStatus, busy: Boolean, onCreate: () -> Unit, modifier: Modifier) {
    Card(stringResource(R.string.system_snapshots), modifier) {
        val snaps = status.snapshots
        if (snaps == null) {
            Text(stringResource(R.string.system_snapshot_unknown), color = MaterialTheme.colorScheme.onSurfaceVariant)
        } else {
            Text(stringResource(R.string.system_snapshot_summary, snaps.count, snaps.lastDaily?.let(Formats::day) ?: "—", snaps.preDnf),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            snaps.items.take(5).forEach { item ->
                Column(Modifier.padding(top = 10.dp)) {
                    Text("${Formats.day(item.time)} · ${stringResource(typeLabel(item.type))}", style = MaterialTheme.typography.bodyMedium)
                    if (item.note.isNotBlank()) {
                        Text(item.note.removePrefix("featheryone:"), style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
        FilledTonalButton(onClick = onCreate, enabled = !busy, modifier = Modifier.padding(top = 12.dp)) {
            Symbol(Symbols.recent, null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.system_snapshot_create))
        }
    }
}

@Composable
private fun Updates(status: SystemStatus, update: UpdateState?, modifier: Modifier) {
    Card(stringResource(R.string.system_updates), modifier) {
        val check = update?.check
        val packages = check?.packages ?: 0
        
        val scheduled = update?.available.orEmpty().any { it.kind == "system" && it.staged }
        Line(
            stringResource(R.string.system_packages),
            when {
                check?.checked == null -> stringResource(R.string.system_packages_never)
                packages > 0 && scheduled -> pluralStringResource(R.plurals.system_packages_next_boot, packages, packages)
                packages > 0 -> pluralStringResource(R.plurals.system_packages_count, packages, packages)
                else -> stringResource(R.string.system_packages_none)
            },
            detail = check?.error?.let { stringResource(R.string.system_check_failed, it) }
                ?: check?.checked?.let { stringResource(R.string.system_checked_at, Formats.day(it)) },
        )
        update?.available.orEmpty().filter { it.kind != "system" }.forEach { item ->
            Line(item.title.orEmpty(), when {
                item.kind == "manual" -> stringResource(R.string.system_kind_manual, item.latest.orEmpty())
                item.staged -> stringResource(R.string.system_kind_next_boot)
                item.kind == "desktop" -> stringResource(R.string.system_kind_preparing)
                else -> stringResource(R.string.system_kind_new)
            })
        }
        
        if (update?.available.isNullOrEmpty()) {
            val pending = status.autoUpdate?.pending.orEmpty()
            Text(if (pending.isEmpty()) stringResource(R.string.system_no_updates)
                else stringResource(R.string.system_pending, pending.joinToString(", ")),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(top = 8.dp))
        }
    }
}

@Composable
private fun VersionsCard(v: Versions, modifier: Modifier) {
    Card(stringResource(R.string.system_versions), modifier) {
        listOfNotNull(
            v.system?.let { R.string.system_os to it },
            v.kernel?.let { R.string.system_kernel to it },
            v.hyprland?.let { R.string.system_hyprland to it },
            v.quickshell?.let { R.string.system_quickshell to it },
            v.mesa?.let { R.string.system_mesa to it },
        ).forEach { (label, value) -> Line(stringResource(label), value) }
        v.secureBoot?.let { Line(stringResource(R.string.system_secure_boot), stringResource(if (it) R.string.system_on else R.string.system_off)) }
    }
}

private fun typeLabel(type: String) = when (type) {
    "daily" -> R.string.system_type_daily
    "weekly" -> R.string.system_type_weekly
    "pre-dnf" -> R.string.system_type_pre_dnf
    else -> R.string.system_type_manual
}
