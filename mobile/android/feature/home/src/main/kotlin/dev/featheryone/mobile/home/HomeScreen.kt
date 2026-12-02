@file:OptIn(ExperimentalMaterial3Api::class)

package dev.featheryone.mobile.home

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.RadioButton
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.featheryone.mobile.data.QuickControl
import dev.featheryone.mobile.data.Switching
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.LocalReducedMotion
import dev.featheryone.mobile.designsystem.Motion
import dev.featheryone.mobile.designsystem.RollingText
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.designsystem.entrance
import dev.featheryone.mobile.model.LightDark
import dev.featheryone.mobile.model.PaletteMode
import dev.featheryone.mobile.model.PcOs
import dev.featheryone.mobile.model.PcStatus
import dev.featheryone.mobile.model.PowerAction
import dev.featheryone.mobile.model.WindowsSession
import java.time.LocalDateTime

@Composable
fun HomeScreen(
    viewModel: HomeViewModel,
    snackbar: SnackbarHostState,
    onSettings: () -> Unit,
    modifier: Modifier = Modifier,
    onAppearance: () -> Unit = {},
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.events.collect { snackbar.showSnackbar(it) } }
    
    val scroll = TopAppBarDefaults.pinnedScrollBehavior()

    Column(modifier.fillMaxSize()) {
        TopAppBar(
            title = {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Symbol(Symbols.logo, contentDescription = null, modifier = Modifier.size(28.dp),
                        tint = MaterialTheme.colorScheme.primary)
                    Spacer(Modifier.width(12.dp))
                    Text(state.pcName.ifEmpty { "PC" }, style = MaterialTheme.typography.titleLarge,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            },
            actions = {
                ConnectionChip(state)
                IconButton(onClick = onSettings) { Symbol(Symbols.settings, stringResource(R.string.home_settings)) }
            },
            colors = TopAppBarDefaults.topAppBarColors(
                containerColor = MaterialTheme.colorScheme.surface,
                scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer,
            ),
            scrollBehavior = scroll,
        )
        PullToRefreshBox(
            isRefreshing = state.local.refreshing,
            onRefresh = viewModel::refresh,
            modifier = Modifier.weight(1f).nestedScroll(scroll.nestedScrollConnection),
        ) {
            HomeContent(state, viewModel, onAppearance)
        }
    }
    state.local.dialog?.let { dialog -> PowerConfirm(dialog, viewModel::confirmPower, viewModel::dismissPower) }
    state.local.outputs?.let { outputs ->
        ModalBottomSheet(onDismissRequest = viewModel::closeOutputs) {
            Text(stringResource(R.string.outputs_title), style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp))
            outputs.forEach { output ->
                ListItem(
                    headlineContent = { Text(output.description) },
                    supportingContent = { Text(output.volume?.let { "$it%" } ?: "—") },
                    leadingContent = { RadioButton(selected = output.default, onClick = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable { viewModel.selectOutput(output.name) },
                )
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
private fun HomeContent(state: HomeUiState, viewModel: HomeViewModel, onAppearance: () -> Unit) {
    val status = state.status
    val local = state.local
    var order = 0
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .navigationBarsPadding()
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        val switching = state.link.switching
        val step = state.switchStep
        if (switching != null && step != null) {
            SwitchCard(switching, step, state.nowMs, Modifier.entrance(order++, play = true))
        } else {
            VerdictCard(state, onRetry = viewModel::refresh, modifier = Modifier.entrance(order++, play = true))
        }

        val actions = actionTiles(state)
        val playing = status?.game != null && ActionKind.REPLAY in actions
        
        
        if (playing) {
            ActionTileFor(ActionKind.REPLAY, state, viewModel, Modifier.fillMaxWidth().entrance(order++, play = true), wide = true)
        }

        
        
        ValueRow(listOf("cpu", "gpu"), state, viewModel, Modifier.entrance(order++, play = true))
        ValueRow(listOf("memory", "disk"), state, viewModel, Modifier.entrance(order++, play = true))

        actions.filter { it != ActionKind.WALLPAPER && !(playing && it == ActionKind.REPLAY) }.chunked(2).forEach { pair ->
            Row(Modifier.height(IntrinsicSize.Min).entrance(order++, play = true), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                pair.forEach { tile -> ActionTileFor(tile, state, viewModel, Modifier.weight(1f).fillMaxHeight(), onAppearance = onAppearance) }
            }
        }
        if (ActionKind.WALLPAPER in actions) {
            ActionTileFor(ActionKind.WALLPAPER, state, viewModel, Modifier.fillMaxWidth().entrance(order++, play = true),
                onAppearance = onAppearance)
        }

        if (QuickControl.VOLUME in state.controls) {
            VolumeTile(
                title = stringResource(R.string.volume_title),
                volume = state.volume,
                muted = state.muted,
                volumeIcon = Symbols.volume,
                mutedIcon = Symbols.volumeOff,
                outputsIcon = Symbols.speaker,
                muteLabel = stringResource(R.string.volume_mute),
                unmuteLabel = stringResource(R.string.volume_unmute),
                outputsLabel = stringResource(R.string.volume_outputs),
                onVolume = viewModel::setVolume,
                onToggleMute = viewModel::toggleMute,
                onOutputs = viewModel::openOutputs,
                modifier = Modifier.fillMaxWidth().entrance(order++, play = true),
            )
        }

        
        if (!state.onWindows) {
            ValueRow(listOf("backup", "desktop"), state, viewModel, Modifier.entrance(order++, play = true))
        }

        if (QuickControl.POWER in state.controls) {
            PowerRow(
                buttons = listOfNotNull(
                    PowerButton(Symbols.powerOff, stringResource(R.string.power_off)) { viewModel.preparePower(PowerAction.POWER_OFF) },
                    PowerButton(Symbols.reboot, stringResource(R.string.power_reboot)) { viewModel.preparePower(PowerAction.REBOOT) },
                    when {
                        state.onWindows -> PowerButton(Symbols.windows, stringResource(R.string.power_linux)) { viewModel.preparePower(PowerAction.LINUX) }
                        status?.windows?.available == true ->
                            PowerButton(Symbols.windows, stringResource(R.string.power_windows)) { viewModel.preparePower(PowerAction.WINDOWS) }
                        else -> null
                    },
                ),
                busy = "power" in local.busy || status == null,
                modifier = Modifier.padding(top = 8.dp).entrance(order++, play = true),
            )
        }
    }
}

@Composable
private fun ValueRow(ids: List<String>, state: HomeUiState, viewModel: HomeViewModel, modifier: Modifier = Modifier) {
    val status = state.status
    val expanded = state.local.expanded
    Column(modifier) {
        Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ids.forEach { id ->
                ValueTile(
                    label = stringResource(tileLabel(id)),
                    reading = status?.let { reading(id, it) },
                    expanded = expanded == id,
                    onClick = { viewModel.toggleExpanded(id) },
                    modifier = Modifier.weight(1f).fillMaxHeight(),
                )
            }
        }
        val open = expanded?.takeIf { it in ids }
        DetailPanel(visible = open != null && status != null, rows = status?.let { detailRows(open, it) }.orEmpty())
    }
}

private enum class ActionKind { REPLAY, MIC, LOCK, THEME, WALLPAPER }

private fun actionTiles(state: HomeUiState): List<ActionKind> = buildList {
    val windows = state.onWindows
    val nobodyIn = state.status?.session == WindowsSession.LOGIN
    if (QuickControl.REPLAY in state.controls && !windows) add(ActionKind.REPLAY)
    if (QuickControl.MIC in state.controls) add(ActionKind.MIC)
    if (QuickControl.LOCK in state.controls && !nobodyIn) add(ActionKind.LOCK)
    if (QuickControl.THEME in state.controls && !windows) add(ActionKind.THEME)
    if (QuickControl.WALLPAPER in state.controls && !windows) add(ActionKind.WALLPAPER)
}

@Composable
private fun ActionTileFor(
    kind: ActionKind,
    state: HomeUiState,
    viewModel: HomeViewModel,
    modifier: Modifier = Modifier,
    wide: Boolean = false,
    onAppearance: () -> Unit = {},
) {
    val status = state.status
    val local = state.local
    when (kind) {
        ActionKind.REPLAY -> {
            val active = status?.replay?.active == true
            val game = status?.game?.title
            val seconds = status?.replay?.seconds
            ActionTile(
                icon = if (wide) Symbols.game else Symbols.replay,
                label = if (wide && game != null) game else stringResource(R.string.tile_replay),
                status = when {
                    wide && active && seconds != null -> stringResource(R.string.tile_game_hint, seconds)
                    !active -> stringResource(R.string.tile_replay_off)
                    game != null && seconds != null -> stringResource(R.string.tile_replay_seconds, seconds, game)
                    else -> game ?: ""
                },
                modifier = modifier,
                active = active,
                enabled = active,
                busy = "replay" in local.busy,
                record = local.records["replay"],
                onClick = viewModel::saveReplay,
            )
        }
        ActionKind.MIC -> {
            val muted = state.micMuted
            ActionTile(
                icon = if (muted == true) Symbols.micOff else Symbols.mic,
                label = stringResource(R.string.tile_mic),
                modifier = modifier,
                status = stringResource(when (muted) {
                    null -> R.string.tile_mic_none
                    true -> R.string.tile_mic_muted
                    false -> R.string.tile_mic_open
                }),
                active = muted == false,
                enabled = muted != null,
                busy = "mic" in local.busy,
                onClick = viewModel::toggleMic,
            )
        }
        ActionKind.LOCK -> {
            val locked = status?.desktop?.locked == true
            ActionTile(
                icon = Symbols.lock,
                label = stringResource(R.string.tile_lock),
                modifier = modifier,
                status = stringResource(if (locked) R.string.tile_lock_locked else R.string.tile_lock_open),
                enabled = status != null && !locked,
                busy = "lock" in local.busy,
                record = local.records["lock"],
                onClick = viewModel::lock,
            )
        }
        ActionKind.THEME -> {
            var menu by remember { mutableStateOf(false) }
            Box(modifier) {
                ActionTile(
                    icon = when (local.lightDark) {
                        LightDark.LIGHT -> Symbols.lightMode
                        LightDark.DARK -> Symbols.darkMode
                        else -> Symbols.autoMode
                    },
                    label = stringResource(R.string.tile_theme),
                    modifier = Modifier.fillMaxHeight(),
                    status = stringResource(themeLabel(local.lightDark)),
                    enabled = status != null,
                    busy = "theme" in local.busy,
                    onClick = { menu = true },
                )
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }, shape = Corners.large) {
                    LightDark.entries.forEach { option ->
                        DropdownMenuItem(
                            text = { Text(stringResource(themeLabel(option))) },
                            leadingIcon = { Symbol(themeIcon(option), contentDescription = null) },
                            trailingIcon = if (option == local.lightDark) ({ Symbol(Symbols.ok, contentDescription = null) }) else null,
                            onClick = { menu = false; viewModel.setLightDark(option) },
                        )
                    }
                    HorizontalDivider()
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.theme_more)) },
                        leadingIcon = { Symbol(Symbols.image, contentDescription = null) },
                        onClick = { menu = false; onAppearance() },
                    )
                    val following = local.paletteMode != PaletteMode.FIXED
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.theme_follow_wallpaper)) },
                        leadingIcon = { Symbol(Symbols.palette, contentDescription = null) },
                        trailingIcon = if (following) ({ Symbol(Symbols.ok, contentDescription = null) }) else null,
                        onClick = {
                            menu = false
                            viewModel.setPaletteMode(if (following) PaletteMode.FIXED else PaletteMode.DYNAMIC)
                        },
                    )
                }
            }
        }
        ActionKind.WALLPAPER -> WallpaperTile(
            label = stringResource(R.string.tile_wallpaper),
            status = local.records["wallpaper"] ?: stringResource(R.string.tile_wallpaper_hint),
            previousLabel = stringResource(R.string.wallpaper_previous),
            nextLabel = stringResource(R.string.wallpaper_next),
            previousIcon = Symbols.previous,
            nextIcon = Symbols.next,
            busy = "wallpaper" in local.busy || status == null,
            onPrevious = { viewModel.wallpaper(next = false) },
            onNext = { viewModel.wallpaper(next = true) },
            modifier = modifier,
            onOpen = onAppearance,
        )
    }
}

private fun themeLabel(value: LightDark?) = when (value) {
    LightDark.LIGHT -> R.string.theme_light
    LightDark.DARK -> R.string.theme_dark
    else -> R.string.theme_auto
}

private fun themeIcon(value: LightDark) = when (value) {
    LightDark.LIGHT -> Symbols.lightMode
    LightDark.DARK -> Symbols.darkMode
    LightDark.AUTO -> Symbols.autoMode
}

private fun tileLabel(id: String) = when (id) {
    "cpu" -> R.string.tile_cpu
    "gpu" -> R.string.tile_gpu
    "memory" -> R.string.tile_memory
    "backup" -> R.string.tile_backup
    "desktop" -> R.string.tile_desktop
    else -> R.string.tile_disk
}

@Composable
private fun reading(id: String, status: PcStatus): Reading = when (id) {
    "cpu" -> Readings.cpu(status)
    "gpu" -> Readings.gpu(status)
    "memory" -> Readings.memory(status)
    "backup" -> Readings.backup(status, LocalDateTime.now()) ?: Reading("—", stringResource(R.string.tile_backup_none))
    "desktop" -> Readings.desktop(status)
    else -> Readings.disk(status)
}

@Composable
private fun detailRows(id: String?, status: PcStatus): List<Pair<String, String>> = when (id) {
    "cpu" -> listOf(
        stringResource(R.string.detail_cpu_usage) to Readings.percent(status.cpu.usage),
        stringResource(R.string.detail_cpu_temp) to (status.cpu.temp?.let(Readings::celsius) ?: "—"),
    )
    "gpu" -> status.gpu.firstOrNull()?.let { gpu ->
        listOfNotNull(
            stringResource(R.string.detail_gpu_edge) to (gpu.temp?.let(Readings::celsius) ?: "—"),
            stringResource(R.string.detail_gpu_junction) to (gpu.junction?.let(Readings::celsius) ?: "—"),
            stringResource(R.string.detail_gpu_power) to (gpu.powerW?.let(Readings::watts) ?: "—"),
            stringResource(R.string.detail_gpu_vram) to
                "${Readings.gib(gpu.vramUsedMb * 1024L * 1024L)} of ${Readings.gib(gpu.vramTotalMb * 1024L * 1024L)}",
        )
    }.orEmpty()
    "memory" -> listOf(
        stringResource(R.string.detail_memory_used) to Readings.gib(status.memory.used),
        stringResource(R.string.detail_memory_available) to Readings.gib(status.memory.available),
    )
    "backup" -> status.backup?.items.orEmpty().map { item ->
        val lastOk = item.lastOk
        val error = item.error
        (if (item.optional) stringResource(R.string.detail_backup_optional, item.name) else item.name) to when {
            error != null -> stringResource(R.string.detail_backup_error, error)
            lastOk != null -> stringResource(R.string.detail_backup_ago, Readings.age(lastOk, LocalDateTime.now()))
            else -> "—"
        }
    }
    "desktop" -> {
        val d = status.desktop
        val connection = status.connection
        listOfNotNull(
            stringResource(R.string.detail_hyprland) to (d.hyprland ?: stringResource(R.string.state_no_answer)),
            stringResource(R.string.detail_caelestia) to stringResource(when {
                d.shell != true -> R.string.state_no_answer
                d.locked == true -> R.string.state_locked
                else -> R.string.state_responding
            }),
            stringResource(R.string.detail_waywallen) to
                stringResource(if (d.wallpaperDaemon == true) R.string.state_running else R.string.state_stopped),
            stringResource(R.string.detail_recorder) to
                stringResource(if (status.replay.active == true) R.string.state_recording else R.string.state_stopped),
            connection?.let {
                stringResource(R.string.detail_tailscale) to
                    if (it.direct) stringResource(R.string.state_direct) else stringResource(R.string.state_relay, it.relay ?: "")
            },
        ) + status.updates.filter { it.staged }.mapNotNull { it.title }.map { name ->
            
            name to stringResource(R.string.state_next_boot)
        }
    }
    "disk" -> status.disks.map { disk ->
        val free = disk.free
        val total = disk.total
        disk.label to if (!disk.mounted || free == null || total == null) stringResource(R.string.detail_disk_unmounted)
        else stringResource(R.string.detail_disk_free, Readings.gib(free), Readings.gib(total))
    }
    else -> emptyList()
}

@Composable
private fun ConnectionChip(state: HomeUiState) {
    val connection = state.status?.connection
    val offline = state.verdict is Verdict.Offline
    val label = when {
        offline -> stringResource(R.string.home_connection_offline)
        connection == null -> null
        connection.direct -> stringResource(R.string.home_connection_direct)
        else -> stringResource(R.string.home_connection_relay, connection.relay ?: "")
    }
    val latency = state.snapshot.latencyMs
    val scheme = MaterialTheme.colorScheme
    val container by animateColorAsState(if (offline) scheme.errorContainer else scheme.surfaceContainerHigh, Motion.color(), label = "chip")
    val content by animateColorAsState(if (offline) scheme.onErrorContainer else scheme.onSurfaceVariant, Motion.color(), label = "chip text")
    if (label == null && latency == null) return
    Surface(color = container, contentColor = content, shape = Corners.small, modifier = Modifier.padding(end = 4.dp)) {
        Row(Modifier.padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            val text = when {
                offline || latency == null -> label.orEmpty()
                label == null -> "$latency ms"
                else -> stringResource(R.string.home_latency, label, latency)
            }
            RollingText(text, MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
private fun VerdictCard(state: HomeUiState, onRetry: () -> Unit, modifier: Modifier = Modifier) {
    val verdict = state.verdict
    val scheme = MaterialTheme.colorScheme
    
    
    val quiet = verdict == Verdict.Ok || verdict == Verdict.Connecting || verdict is Verdict.Info
    val (container, content) = when (verdict) {
        is Verdict.Attention -> scheme.tertiaryContainer to scheme.onTertiaryContainer
        is Verdict.Failed -> scheme.errorContainer to scheme.onErrorContainer
        is Verdict.Offline -> scheme.surfaceContainerHighest to scheme.onSurface
        else -> scheme.surfaceContainerLow to scheme.onSurface
    }
    val background by animateColorAsState(container, Motion.color(), label = "verdict")
    val foreground by animateColorAsState(content, Motion.color(), label = "verdict text")
    val outline by animateColorAsState(if (quiet) scheme.outlineVariant else container, Motion.color(), label = "verdict outline")
    val reduced = LocalReducedMotion.current
    Surface(modifier.fillMaxWidth(), shape = Corners.extraLargeIncreased, color = background, contentColor = foreground,
        border = BorderStroke(1.dp, outline)) {
        Column(Modifier.padding(20.dp).animateContentSize(Motion.resize())) {
            AnimatedContent(
                targetState = verdict,
                contentKey = { it::class },
                transitionSpec = {
                    if (reduced) fadeIn(Motion.color()) togetherWith fadeOut(Motion.color())
                    else (slideInVertically(Motion.enter()) { it / 3 } + fadeIn(Motion.enter())) togetherWith
                        (slideOutVertically(Motion.exit()) { -it / 3 } + fadeOut(Motion.exit()))
                },
                label = "verdict headline",
            ) { shown ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    when (shown) {
                        Verdict.Connecting -> CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.5.dp, color = foreground)
                        Verdict.Ok -> Symbol(Symbols.ok, contentDescription = null, tint = scheme.primary)
                        is Verdict.Info -> Symbol(Symbols.info, contentDescription = null, tint = scheme.primary)
                        is Verdict.Attention -> Symbol(Symbols.warning, contentDescription = null)
                        is Verdict.Failed -> Symbol(Symbols.error, contentDescription = null)
                        is Verdict.Offline -> Symbol(Symbols.network, contentDescription = null)
                    }
                    Spacer(Modifier.width(12.dp))
                    Text(headline(shown), style = MaterialTheme.typography.headlineSmall)
                }
            }
            val status = state.status
            val windowsLines = if (status != null && state.onWindows && verdict !is Verdict.Offline) {
                val name = status.system?.name?.ifBlank { null } ?: "Windows"
                val game = status.game?.title
                listOfNotNull(
                    if (game != null) stringResource(R.string.home_on_windows_game, name, game) else stringResource(R.string.home_on_windows, name),
                    if (status.session == WindowsSession.LOGIN) stringResource(R.string.home_windows_login) else null,
                )
            } else emptyList()
            val lines = windowsLines + when (verdict) {
                is Verdict.Attention -> verdict.reasons
                is Verdict.Failed -> verdict.reasons
                is Verdict.Offline -> listOf(stringResource(if (verdict.notTailnet) R.string.verdict_not_tailnet else R.string.verdict_offline_detail))
                Verdict.Ok -> if (windowsLines.isEmpty()) listOf(stringResource(R.string.verdict_ok_detail)) else emptyList()
                is Verdict.Info, Verdict.Connecting -> emptyList()
            }
            
            val notices = when (verdict) {
                is Verdict.Info -> verdict.notices
                is Verdict.Attention -> verdict.notices
                is Verdict.Failed -> verdict.notices
                else -> emptyList()
            }
            lines.forEach { line ->
                Spacer(Modifier.height(6.dp))
                Text(line, style = MaterialTheme.typography.bodyMedium)
            }
            notices.forEach { line ->
                Spacer(Modifier.height(6.dp))
                Text(line, style = MaterialTheme.typography.bodyMedium, color = foreground.copy(alpha = 0.8f))
            }
            freshness(state.snapshot.updatedAtMs, state.nowMs)?.let {
                Spacer(Modifier.height(8.dp))
                Text(it, style = MaterialTheme.typography.bodySmall, color = foreground.copy(alpha = 0.8f))
            }
            if (verdict is Verdict.Offline) {
                TextButton(onClick = onRetry, modifier = Modifier.padding(top = 4.dp)) { Text(stringResource(R.string.verdict_retry)) }
            }
        }
    }
}

@Composable
private fun SwitchCard(switching: Switching, step: SwitchStep, nowMs: Long, modifier: Modifier = Modifier) {
    val scheme = MaterialTheme.colorScheme
    val title = when {
        switching.target == switching.from -> R.string.switch_reboot
        switching.target == PcOs.WINDOWS -> R.string.switch_to_windows
        else -> R.string.switch_to_linux
    }
    val steps = listOf(
        stringResource(if (switching.from == PcOs.WINDOWS) R.string.switch_leaving_windows else R.string.switch_leaving_linux),
        stringResource(R.string.switch_restarting),
        stringResource(when {
            step == SwitchStep.LOGIN -> R.string.switch_login_step
            switching.target == PcOs.WINDOWS -> R.string.switch_waiting_windows
            else -> R.string.switch_waiting_linux
        }),
    )
    val current = step.ordinal
    Surface(modifier.fillMaxWidth(), shape = Corners.extraLargeIncreased, color = scheme.secondaryContainer,
        contentColor = scheme.onSecondaryContainer) {
        Column(Modifier.padding(20.dp).animateContentSize(Motion.resize())) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Symbol(Symbols.windows, contentDescription = null)
                Spacer(Modifier.width(12.dp))
                Text(stringResource(title), style = MaterialTheme.typography.headlineSmall)
            }
            Spacer(Modifier.height(16.dp))
            steps.forEachIndexed { index, label ->
                Row(Modifier.padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) {
                        when {
                            index < current -> Symbol(Symbols.check, contentDescription = null, modifier = Modifier.size(20.dp))
                            index == current -> CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp,
                                color = scheme.onSecondaryContainer)
                            else -> Box(Modifier.size(10.dp).background(scheme.onSecondaryContainer.copy(alpha = 0.35f), CircleShape))
                        }
                    }
                    Spacer(Modifier.width(14.dp))
                    Text(label, style = MaterialTheme.typography.bodyLarge,
                        color = if (index > current) scheme.onSecondaryContainer.copy(alpha = 0.6f) else scheme.onSecondaryContainer)
                }
            }
            if (step == SwitchStep.LOGIN) {
                Spacer(Modifier.height(8.dp))
                Text(stringResource(R.string.switch_login), style = MaterialTheme.typography.bodyMedium)
            }
            Spacer(Modifier.height(12.dp))
            Text(stringResource(R.string.switch_elapsed, elapsed(switching.sinceMs, nowMs)),
                style = MaterialTheme.typography.bodySmall, color = scheme.onSecondaryContainer.copy(alpha = 0.8f))
        }
    }
}

@Composable
private fun headline(verdict: Verdict): String = when (verdict) {
    Verdict.Connecting -> stringResource(R.string.verdict_connecting)
    Verdict.Ok, is Verdict.Info -> stringResource(R.string.verdict_ok)
    is Verdict.Attention -> pluralStringResource(R.plurals.verdict_attention, verdict.reasons.size, verdict.reasons.size)
    is Verdict.Failed -> stringResource(if (verdict.critical) R.string.verdict_critical else R.string.verdict_failed)
    is Verdict.Offline -> stringResource(R.string.verdict_offline)
}

@Composable
private fun PowerConfirm(dialog: PowerDialog, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    val (icon, question, confirm) = when (dialog.action) {
        PowerAction.POWER_OFF -> Triple(Symbols.powerOff, R.string.power_off_question, R.string.power_off)
        PowerAction.REBOOT -> Triple(Symbols.reboot, R.string.power_reboot_question, R.string.power_reboot)
        PowerAction.WINDOWS -> Triple(Symbols.windows, R.string.power_windows_question, R.string.power_windows_confirm)
        PowerAction.LINUX -> Triple(Symbols.windows, R.string.power_linux_question, R.string.power_linux_confirm)
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        icon = { Symbol(icon, contentDescription = null) },
        title = { Text(stringResource(question)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                dialog.summary.forEach { Text(it, style = MaterialTheme.typography.bodyMedium) }
            }
        },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(stringResource(confirm), color = MaterialTheme.colorScheme.error)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.power_cancel)) } },
    )
}
