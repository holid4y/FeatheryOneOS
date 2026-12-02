@file:OptIn(ExperimentalMaterial3Api::class)

package dev.featheryone.mobile.appearance

import androidx.compose.foundation.BorderStroke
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.compose.AsyncImage
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.designsystem.pressScale
import dev.featheryone.mobile.model.LightDark
import dev.featheryone.mobile.model.PaletteMode
import dev.featheryone.mobile.model.WallpaperItem

@Composable
fun AppearanceScreen(viewModel: AppearanceViewModel, snackbar: SnackbarHostState, onBack: () -> Unit) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.events.collect { snackbar.showSnackbar(it) } }
    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            navigationIcon = { IconButton(onClick = onBack) { Symbol(Symbols.back, stringResource(R.string.appearance_back)) } },
            title = { Text(stringResource(R.string.appearance_title)) },
        )
        when {
            state.loading -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            state.error != null && state.items.isEmpty() -> Column(Modifier.fillMaxSize().padding(32.dp),
                horizontalAlignment = Alignment.CenterHorizontally) {
                Text(state.error.orEmpty(), color = MaterialTheme.colorScheme.onSurfaceVariant)
                TextButton(onClick = viewModel::load) { Text(stringResource(R.string.appearance_retry)) }
            }
            else -> Gallery(state, viewModel)
        }
    }
}

@Composable
private fun Gallery(state: AppearanceUiState, viewModel: AppearanceViewModel) {
    val grid = rememberLazyGridState()
    
    var scrolled by remember { mutableStateOf(false) }
    LaunchedEffect(state.items) {
        val index = state.shown.indexOfFirst { it.id == state.current }
        if (!scrolled && index >= 0) {
            scrolled = true
            grid.scrollToItem(index + 2)
        }
    }
    LazyVerticalGrid(
        state = grid,
        columns = GridCells.Adaptive(160.dp),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxSize().navigationBarsPadding(),
    ) {
        item(span = { GridItemSpan(maxLineSpan) }) { ThemeCard(state, viewModel) }
        item(span = { GridItemSpan(maxLineSpan) }) {
            Column {
                Text(stringResource(R.string.appearance_wallpapers), style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.primary, modifier = Modifier.padding(top = 12.dp, bottom = 4.dp, start = 4.dp))
                LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item { FilterChip(selected = state.type == null, onClick = { viewModel.filter(null) },
                        label = { Text(stringResource(R.string.appearance_all)) }) }
                    items(state.types) { type ->
                        FilterChip(selected = state.type == type, onClick = { viewModel.filter(type) }, label = { Text(stringResource(typeLabel(type))) })
                    }
                    if (state.items.any { it.adult }) {
                        item {
                            FilterChip(selected = state.showAdult, onClick = viewModel::toggleAdult,
                                label = { Text(stringResource(R.string.appearance_adult)) },
                                leadingIcon = { Symbol(if (state.showAdult) Symbols.visible else Symbols.hidden, null, Modifier.size(18.dp)) })
                        }
                    }
                }
            }
        }
        items(state.shown, key = { it.id }) { item ->
            val applying = stringResource(R.string.appearance_applying, item.name)
            WallpaperCard(item, viewModel.preview(item), current = item.id == state.current, hide = item.adult && !state.showAdult,
                onClick = { viewModel.apply(item, applying) }, modifier = Modifier.animateItem())
        }
    }
}

@Composable
private fun ThemeCard(state: AppearanceUiState, viewModel: AppearanceViewModel) {
    Surface(shape = Corners.extraLarge, color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(20.dp)) {
            Text(stringResource(R.string.appearance_theme), style = MaterialTheme.typography.titleMedium)
            val options = listOf(LightDark.AUTO to R.string.appearance_auto, LightDark.LIGHT to R.string.appearance_light,
                LightDark.DARK to R.string.appearance_dark)
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth().padding(top = 12.dp)) {
                options.forEachIndexed { index, (value, label) ->
                    SegmentedButton(
                        selected = state.lightDark == value,
                        onClick = { viewModel.setLightDark(value) },
                        shape = SegmentedButtonDefaults.itemShape(index, options.size),
                    ) { Text(stringResource(label)) }
                }
            }
            Row(Modifier.fillMaxWidth().padding(top = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.appearance_follow), style = MaterialTheme.typography.bodyLarge)
                    Text(stringResource(R.string.appearance_follow_detail), style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Switch(checked = state.paletteMode != PaletteMode.FIXED, onCheckedChange = viewModel::setPaletteMode)
            }
        }
    }
}

@Composable
private fun WallpaperCard(item: WallpaperItem, preview: String?, current: Boolean, hide: Boolean, onClick: () -> Unit,
                          modifier: Modifier = Modifier) {
    val interaction = remember { androidx.compose.foundation.interaction.MutableInteractionSource() }
    Surface(onClick = onClick, interactionSource = interaction, color = MaterialTheme.colorScheme.surface,
        modifier = modifier.pressScale(interaction)) {
        Column {
            Surface(shape = Corners.extraLarge, color = MaterialTheme.colorScheme.surfaceContainerHigh,
                border = if (current) BorderStroke(3.dp, MaterialTheme.colorScheme.primary) else null,
                modifier = Modifier.fillMaxWidth().aspectRatio(16f / 9f)) {
                Box(Modifier.clip(Corners.extraLarge)) {
                    if (preview != null) {
                        
                        val zoom = if (item.type == "video") 1.14f else 1f
                        AsyncImage(model = preview, contentDescription = null, contentScale = ContentScale.Crop,
                            modifier = Modifier.fillMaxSize().graphicsLayer { scaleX = zoom; scaleY = zoom }
                                .then(if (hide) Modifier.blur(28.dp) else Modifier))
                    }
                    if (hide) {
                        
                        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.45f)), contentAlignment = Alignment.Center) {
                            Text(stringResource(R.string.appearance_adult_label), color = Color.White, style = MaterialTheme.typography.labelLarge)
                        }
                    }
                    if (current) {
                        Surface(color = MaterialTheme.colorScheme.primary, contentColor = MaterialTheme.colorScheme.onPrimary,
                            shape = Corners.small, modifier = Modifier.align(Alignment.TopEnd).padding(8.dp)) {
                            Row(Modifier.padding(horizontal = 8.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                                Symbol(Symbols.check, null, Modifier.size(14.dp))
                                Text(stringResource(R.string.appearance_current), style = MaterialTheme.typography.labelSmall,
                                    modifier = Modifier.padding(start = 4.dp))
                            }
                        }
                    }
                }
            }
            
            Text(if (hide) stringResource(R.string.appearance_hidden_name) else item.name, style = MaterialTheme.typography.titleSmall,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 4.dp, top = 8.dp))
            Text(stringResource(typeLabel(item.type)), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(start = 4.dp))
        }
    }
}

private fun typeLabel(type: String) = when (type) {
    "scene" -> R.string.appearance_scenes
    "video" -> R.string.appearance_videos
    "image" -> R.string.appearance_images
    else -> R.string.appearance_pages
}
