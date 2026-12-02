@file:OptIn(ExperimentalMaterial3Api::class)

package dev.featheryone.mobile.clips

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.compose.AsyncImage
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.Figures
import dev.featheryone.mobile.designsystem.Formats
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.designsystem.entrance
import dev.featheryone.mobile.designsystem.pressScale
import dev.featheryone.mobile.model.ClipItem
import kotlin.math.roundToInt

@Composable
fun ClipsScreen(
    viewModel: ClipsViewModel,
    onOpen: (ClipItem) -> Unit,
    onTransfers: () -> Unit,
    onSettings: () -> Unit,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val scroll = TopAppBarDefaults.pinnedScrollBehavior()
    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            title = {
                Column {
                    Text(stringResource(R.string.clips_title), style = MaterialTheme.typography.titleLarge)
                    if (state.total > 0) {
                        Text(pluralStringResource(R.plurals.clips_count, state.total, state.total), style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            },
            actions = {
                IconButton(onClick = onTransfers) { Symbol(Symbols.transfers, stringResource(R.string.clips_transfers)) }
                IconButton(onClick = onSettings) { Symbol(Symbols.settings, stringResource(R.string.clips_settings)) }
            },
            colors = TopAppBarDefaults.topAppBarColors(
                containerColor = MaterialTheme.colorScheme.surface,
                scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer,
            ),
            scrollBehavior = scroll,
        )
        Filters(state, viewModel)
        state.editing?.let { job ->
            val progress = job.progress.toFloat()
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)) {
                Text(stringResource(R.string.clips_editing, job.name, (progress * 100).roundToInt()),
                    style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth().padding(top = 4.dp))
            }
        }
        PullToRefreshBox(isRefreshing = state.refreshing, onRefresh = viewModel::refresh,
            modifier = Modifier.weight(1f).nestedScroll(scroll.nestedScrollConnection)) {
            when {
                state.loading -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                state.items.isEmpty() -> Message(
                    state.error ?: stringResource(if (state.game != null || state.period != Period.ALL) R.string.clips_empty_filter
                    else R.string.clips_empty),
                    retry = if (state.error != null) viewModel::refresh else null,
                )
                else -> Grid(state, viewModel, onOpen)
            }
        }
    }
}

@Composable
private fun Filters(state: ClipsUiState, viewModel: ClipsViewModel) {
    var periods by remember { mutableStateOf(false) }
    LazyRow(contentPadding = PaddingValues(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.padding(bottom = 8.dp)) {
        item {
            Box {
                FilterChip(
                    selected = state.period != Period.ALL,
                    onClick = { periods = true },
                    label = { Text(stringResource(periodLabel(state.period))) },
                    leadingIcon = { Symbol(Symbols.filter, contentDescription = null) },
                )
                DropdownMenu(expanded = periods, onDismissRequest = { periods = false }, shape = Corners.large) {
                    Period.entries.forEach { period ->
                        DropdownMenuItem(
                            text = { Text(stringResource(periodLabel(period))) },
                            trailingIcon = if (period == state.period) ({ Symbol(Symbols.check, contentDescription = null) }) else null,
                            onClick = { periods = false; viewModel.selectPeriod(period) },
                        )
                    }
                }
            }
        }
        item {
            FilterChip(selected = state.game == null, onClick = { viewModel.selectGame(null) },
                label = { Text(stringResource(R.string.clips_all)) })
        }
        items(state.games, key = { it.game ?: "" }) { game ->
            FilterChip(
                selected = state.game == game.game,
                onClick = { viewModel.selectGame(game.game) },
                label = { Text("${shortGame(game.game) ?: stringResource(R.string.clips_no_game)} · ${game.count}") },
            )
        }
    }
}

@Composable
private fun Grid(state: ClipsUiState, viewModel: ClipsViewModel, onOpen: (ClipItem) -> Unit) {
    val grid = rememberLazyGridState()
    
    val nearEnd by remember { derivedStateOf { (grid.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0) >= state.items.size - 8 } }
    LaunchedEffect(nearEnd, state.cursor) { if (nearEnd) viewModel.loadMore() }
    
    var revealed by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        kotlinx.coroutines.delay(700)
        revealed = true
    }
    LazyVerticalGrid(
        state = grid,
        columns = GridCells.Adaptive(168.dp),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxSize().navigationBarsPadding(),
    ) {
        itemsIndexed(state.items, key = { _, clip -> clip.id }) { index, clip ->
            ClipCard(clip, viewModel.thumb(clip.id), onClick = { onOpen(clip) },
                modifier = Modifier.animateItem().entrance(index, play = !revealed && index < 12))
        }
        if (state.loadingMore) {
            item(span = { GridItemSpan(maxLineSpan) }) {
                Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
    }
}

@Composable
private fun ClipCard(clip: ClipItem, thumb: String?, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val interaction = remember { androidx.compose.foundation.interaction.MutableInteractionSource() }
    Surface(onClick = onClick, interactionSource = interaction, color = MaterialTheme.colorScheme.surface,
        modifier = modifier.pressScale(interaction)) {
        Column {
            Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).clip(Corners.extraLarge)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh)) {
                
                
                AsyncImage(model = thumb, contentDescription = null, contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize().graphicsLayer { scaleX = 1.14f; scaleY = 1.14f })
                clip.duration?.let {
                    Surface(color = MaterialTheme.colorScheme.scrim.copy(alpha = 0.6f), contentColor = MaterialTheme.colorScheme.inverseOnSurface,
                        shape = Corners.small, modifier = Modifier.align(Alignment.BottomEnd).padding(8.dp)) {
                        Text(Formats.duration(it), style = Figures.small, modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp))
                    }
                }
            }
            Text(shortGame(clip.game) ?: stringResource(R.string.clips_no_game), style = MaterialTheme.typography.titleSmall,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 4.dp, top = 8.dp))
            val day = Formats.day(clip.time)
            Text(if (clip.source == "medal") "$day · ${stringResource(R.string.clips_medal)}" else day,
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = 4.dp))
        }
    }
}

@Composable
private fun Message(text: String, retry: (() -> Unit)?) {
    Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally) {
        Symbol(Symbols.clips, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(text, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(top = 12.dp))
        if (retry != null) TextButton(onClick = retry) { Text(stringResource(R.string.clips_retry)) }
    }
}

private fun periodLabel(period: Period) = when (period) {
    Period.ALL -> R.string.clips_period_all
    Period.TODAY -> R.string.clips_period_today
    Period.WEEK -> R.string.clips_period_week
    Period.MONTH -> R.string.clips_period_month
}

internal fun shortGame(game: String?): String? = game?.substringBefore(" - ")?.trim()?.ifEmpty { game }
