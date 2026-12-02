@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)

package dev.featheryone.mobile.files

import android.provider.OpenableColumns
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.compose.AsyncImage
import dev.featheryone.mobile.designsystem.Corners
import dev.featheryone.mobile.designsystem.Formats
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.designsystem.entrance
import dev.featheryone.mobile.model.FileItem
import dev.featheryone.mobile.model.FileRoot
import dev.featheryone.mobile.model.FileSort
import dev.featheryone.mobile.model.RecentFile
import okhttp3.OkHttpClient

@Composable
fun FilesScreen(
    viewModel: FilesViewModel,
    mediaClient: OkHttpClient,
    snackbar: SnackbarHostState,
    onTransfers: () -> Unit,
    onSettings: () -> Unit,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    LaunchedEffect(viewModel) { viewModel.events.collect { snackbar.showSnackbar(it) } }
    BackHandler(enabled = state.location != null || state.selection.isNotEmpty() || state.query != null) { viewModel.back() }
    var preview by remember { mutableStateOf<FileItem?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        val uploads = uris.mapNotNull { uri ->
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
                if (it.moveToFirst()) Upload(uri, it.getString(0) ?: "file", it.getLong(1)) else null
            }
        }
        if (uploads.isNotEmpty()) viewModel.upload(uploads)
    }
    val scroll = TopAppBarDefaults.pinnedScrollBehavior()

    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            when {
                state.selection.isNotEmpty() -> SelectionBar(state, viewModel)
                state.query != null -> SearchBar(state.query.orEmpty(), viewModel)
                else -> MainBar(state, viewModel, scroll, onTransfers, onSettings, onUpload = { picker.launch(arrayOf("*/*")) })
            }
            
            state.location?.takeIf { it.path.isNotEmpty() && state.query == null }?.let { Breadcrumbs(it, state.roots, viewModel) }
            state.task?.let { task ->
                Column(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                    Text(stringResource(R.string.files_task, stringResource(if (task.kind == "move") R.string.files_task_move
                        else R.string.files_task_copy), Formats.bytes(task.doneBytes), Formats.bytes(task.totalBytes)),
                        style = MaterialTheme.typography.bodySmall)
                    LinearProgressIndicator(progress = { if (task.totalBytes > 0) task.doneBytes.toFloat() / task.totalBytes else 0f },
                        modifier = Modifier.fillMaxWidth().padding(top = 4.dp))
                }
            }
            PullToRefreshBox(isRefreshing = state.refreshing, onRefresh = viewModel::refresh,
                modifier = Modifier.weight(1f).nestedScroll(scroll.nestedScrollConnection)) {
                when {
                    state.loading -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                    state.error != null && state.shown.isEmpty() && state.location != null ->
                        Message(state.error.orEmpty(), retry = viewModel::refresh)
                    state.location == null -> Places(state, viewModel)
                    else -> Listing(state, viewModel, onPreview = { preview = it })
                }
            }
        }
        val canUpload = state.location != null && state.writable && state.selection.isEmpty() && state.clipboard == null &&
            state.query == null
        AnimatedVisibility(visible = canUpload, enter = slideInVertically { it }, exit = slideOutVertically { it },
            modifier = Modifier.align(Alignment.BottomEnd).navigationBarsPadding().padding(16.dp)) {
            ExtendedFloatingActionButton(
                onClick = { picker.launch(arrayOf("*/*")) },
                icon = { Symbol(Symbols.upload, null) },
                text = { Text(stringResource(R.string.files_upload)) },
            )
        }
        state.clipboard?.let { clip ->
            PasteBar(clip, state.writable && state.location != null, viewModel, Modifier.align(Alignment.BottomCenter))
        }
    }
    Dialogs(state, viewModel)
    preview?.let { item ->
        viewModel.refOf(item)?.let { ref ->
            Preview(item, viewModel.contentUrl(ref), mediaClient, onDownload = { viewModel.download(listOf(item)) },
                onClose = { preview = null })
        }
    }
}

@Composable
private fun MainBar(
    state: FilesUiState,
    viewModel: FilesViewModel,
    scroll: androidx.compose.material3.TopAppBarScrollBehavior,
    onTransfers: () -> Unit,
    onSettings: () -> Unit,
    onUpload: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    val location = state.location
    TopAppBar(
        navigationIcon = {
            if (location != null) IconButton(onClick = { viewModel.back() }) { Symbol(Symbols.back, stringResource(R.string.files_back)) }
        },
        title = {
            Text(
                when {
                    location == null -> stringResource(R.string.files_title)
                    location.path.isEmpty() -> state.roots.firstOrNull { it.id == location.root }?.label ?: location.root
                    else -> location.segments.last()
                },
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        },
        actions = {
            if (location != null) {
                IconButton(onClick = viewModel::startSearch) { Symbol(Symbols.search, stringResource(R.string.files_search)) }
            }
            IconButton(onClick = onTransfers) { Symbol(Symbols.transfers, stringResource(R.string.files_transfers)) }
            if (location == null) {
                IconButton(onClick = onSettings) { Symbol(Symbols.settings, stringResource(R.string.files_settings)) }
            } else {
                Box {
                    IconButton(onClick = { menu = true }) { Symbol(Symbols.moreVert, stringResource(R.string.files_more)) }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }, shape = Corners.large) {
                        FileSort.entries.forEach { sort ->
                            DropdownMenuItem(
                                text = { Text(stringResource(sortLabel(sort))) },
                                leadingIcon = { Symbol(Symbols.sort, null) },
                                trailingIcon = if (state.sort == sort) ({ Symbol(if (state.desc) Symbols.up else Symbols.check, null) }) else null,
                                onClick = { menu = false; viewModel.sortBy(sort) },
                            )
                        }
                        HorizontalDivider()
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.files_dirs_first)) },
                            leadingIcon = { Symbol(Symbols.folder, null) },
                            trailingIcon = if (state.dirsFirst) ({ Symbol(Symbols.check, null) }) else null,
                            onClick = { menu = false; viewModel.toggleDirsFirst() },
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.files_show_hidden)) },
                            leadingIcon = { Symbol(if (state.hidden) Symbols.visible else Symbols.hidden, null) },
                            trailingIcon = if (state.hidden) ({ Symbol(Symbols.check, null) }) else null,
                            onClick = { menu = false; viewModel.toggleHidden() },
                        )
                        if (state.writable) {
                            DropdownMenuItem(text = { Text(stringResource(R.string.files_new_folder)) },
                                leadingIcon = { Symbol(Symbols.newFolder, null) },
                                onClick = { menu = false; viewModel.askNewFolder() })
                            DropdownMenuItem(text = { Text(stringResource(R.string.files_upload)) },
                                leadingIcon = { Symbol(Symbols.upload, null) },
                                onClick = { menu = false; onUpload() })
                        }
                    }
                }
            }
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.surface,
            scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer),
        scrollBehavior = scroll,
    )
}

@Composable
private fun SelectionBar(state: FilesUiState, viewModel: FilesViewModel) {
    val count = state.selection.size
    TopAppBar(
        navigationIcon = { IconButton(onClick = viewModel::clearSelection) { Symbol(Symbols.close, stringResource(R.string.files_clear_selection)) } },
        title = { Text(stringResource(R.string.files_selected, count)) },
        actions = {
            IconButton(onClick = { viewModel.download() }) { Symbol(Symbols.download, stringResource(R.string.files_download)) }
            IconButton(onClick = { viewModel.cut(move = false) }) { Symbol(Symbols.copy, stringResource(R.string.files_copy)) }
            if (state.writable) {
                IconButton(onClick = { viewModel.cut(move = true) }) { Symbol(Symbols.move, stringResource(R.string.files_move)) }
                if (count == 1) IconButton(onClick = viewModel::askRename) { Symbol(Symbols.rename, stringResource(R.string.files_rename)) }
                IconButton(onClick = viewModel::askTrash) { Symbol(Symbols.trash, stringResource(R.string.files_trash)) }
            }
            IconButton(onClick = viewModel::selectAll) { Symbol(Symbols.selectAll, stringResource(R.string.files_select_all)) }
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.secondaryContainer,
            titleContentColor = MaterialTheme.colorScheme.onSecondaryContainer),
    )
}

@Composable
private fun SearchBar(query: String, viewModel: FilesViewModel) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    TopAppBar(
        navigationIcon = { IconButton(onClick = viewModel::closeSearch) { Symbol(Symbols.back, stringResource(R.string.files_back)) } },
        title = {
            TextField(
                value = query,
                onValueChange = viewModel::search,
                placeholder = { Text(stringResource(R.string.files_search_hint), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                colors = TextFieldDefaults.colors(focusedContainerColor = Color.Transparent, unfocusedContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
        },
    )
}

@Composable
private fun Breadcrumbs(location: Location, roots: List<FileRoot>, viewModel: FilesViewModel) {
    val parts = listOf(roots.firstOrNull { it.id == location.root }?.label ?: location.root) + location.segments
    val list = rememberLazyListState()
    LaunchedEffect(parts.size) { list.animateScrollToItem(parts.lastIndex.coerceAtLeast(0)) }
    LazyRow(state = list, contentPadding = PaddingValues(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        itemsIndexed(parts) { index, name ->
            val last = index == parts.lastIndex
            TextButton(onClick = { if (!last) viewModel.open(Location(location.root, location.segments.take(index).joinToString("/"))) },
                enabled = !last) {
                Text(name, maxLines = 1, style = MaterialTheme.typography.labelLarge)
            }
            if (!last) Text("›", color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun Places(state: FilesUiState, viewModel: FilesViewModel) {
    LazyColumn(contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxSize().navigationBarsPadding()) {
        state.error?.let { error -> item { Message(error, retry = viewModel::refresh) } }
        if (state.roots.isNotEmpty()) item { Section(stringResource(R.string.files_places)) }
        itemsIndexed(state.roots, key = { _, r -> r.id }) { index, root ->
            Surface(onClick = { viewModel.open(Location(root.id, "")) }, shape = Corners.extraLarge,
                color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth().entrance(index, play = true)) {
                Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Symbol(when (root.id) { "home" -> Symbols.home; "windows" -> Symbols.lock; else -> Symbols.disk }, null)
                    Spacer(Modifier.width(16.dp))
                    Column(Modifier.weight(1f)) {
                        Text(root.label, style = MaterialTheme.typography.titleMedium)
                        Text(listOfNotNull(root.free?.let { stringResource(R.string.files_free, Formats.bytes(it)) },
                            if (!root.writable) stringResource(R.string.files_read_only) else null).joinToString(" · "),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
        if (state.recent.isNotEmpty()) item { Section(stringResource(R.string.files_recent)) }
        items(state.recent, key = { "${it.root}/${it.path}" }) { recent ->
            RecentRow(recent, viewModel.recentThumb(recent)) {
                val parent = recent.path.substringBeforeLast('/', "")
                viewModel.open(Location(recent.root, parent))
            }
        }
    }
}

@Composable
private fun Section(title: String) {
    Text(title, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(top = 12.dp, bottom = 4.dp, start = 4.dp))
}

@Composable
private fun RecentRow(item: RecentFile, thumb: String?, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(Corners.large).combinedClickable(onClick = onClick).padding(vertical = 6.dp, horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Leading(item.mime, if (item.thumb) thumb else null, isDir = false)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(item.name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
            Text(item.path.substringBeforeLast('/', ""), maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun Listing(state: FilesUiState, viewModel: FilesViewModel, onPreview: (FileItem) -> Unit) {
    val items = state.shown
    val list = rememberLazyListState()
    val nearEnd by remember { derivedStateOf { (list.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0) >= items.size - 20 } }
    LaunchedEffect(nearEnd, state.cursor) { if (nearEnd) viewModel.loadMore() }
    if (items.isEmpty()) {
        Message(stringResource(when {
            state.query != null && state.query.trim().length < 2 -> R.string.files_search_short
            state.query != null -> R.string.files_search_none
            else -> R.string.files_empty
        }), retry = null)
        return
    }
    LazyColumn(state = list, contentPadding = PaddingValues(start = 8.dp, end = 8.dp, bottom = 96.dp),
        modifier = Modifier.fillMaxSize().navigationBarsPadding()) {
        if (state.results != null && state.truncated) {
            item { Text(stringResource(R.string.files_search_truncated), style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(8.dp)) }
        }
        items(items, key = { it.path ?: it.name }) { item ->
            val selected = viewModel.isSelected(item)
            FileRow(
                item = item,
                thumb = if (item.thumb) viewModel.thumb(item) else null,
                selected = selected,
                showPath = state.results != null,
                onClick = {
                    when {
                        state.selection.isNotEmpty() -> viewModel.toggle(item)
                        item.isDir -> viewModel.openFolder(item)
                        item.mime?.startsWith("image/") == true || item.mime?.startsWith("video/") == true -> onPreview(item)
                        else -> viewModel.download(listOf(item))
                    }
                },
                onLongClick = { viewModel.toggle(item) },
                modifier = Modifier.animateItem(),
            )
        }
    }
}

@Composable
private fun FileRow(
    item: FileItem,
    thumb: String?,
    selected: Boolean,
    showPath: Boolean,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val background = if (selected) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent
    Row(
        modifier.fillMaxWidth().heightIn(min = 64.dp).clip(Corners.large).background(background)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick).padding(horizontal = 8.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            Leading(item.mime, thumb, item.isDir)
            if (selected) {
                Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primary, contentColor = MaterialTheme.colorScheme.onPrimary,
                    modifier = Modifier.align(Alignment.BottomEnd).size(20.dp)) {
                    Symbol(Symbols.check, null, Modifier.padding(2.dp))
                }
            }
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(item.name, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
            val detail = listOfNotNull(
                if (showPath) item.path?.substringBeforeLast('/', "")?.ifEmpty { null } else null,
                if (item.isDir) stringResource(R.string.files_folder) else Formats.bytes(item.size),
                Formats.day(item.mtime),
            ).joinToString(" · ")
            Text(detail, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (item.isLink) Symbol(Symbols.link, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun Leading(mime: String?, thumb: String?, isDir: Boolean) {
    Box(Modifier.size(48.dp).clip(Corners.medium).background(MaterialTheme.colorScheme.surfaceContainerHigh),
        contentAlignment = Alignment.Center) {
        Symbol(when {
            isDir -> Symbols.folder
            mime?.startsWith("image/") == true -> Symbols.image
            mime?.startsWith("video/") == true -> Symbols.videoFile
            mime?.startsWith("audio/") == true -> Symbols.audioFile
            else -> Symbols.file
        }, null, tint = if (isDir) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
        if (thumb != null) {
            AsyncImage(model = thumb, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
        }
    }
}

@Composable
private fun PasteBar(clip: Clipboard, writable: Boolean, viewModel: FilesViewModel, modifier: Modifier) {
    Surface(color = MaterialTheme.colorScheme.inverseSurface, contentColor = MaterialTheme.colorScheme.inverseOnSurface,
        shape = Corners.extraLarge, modifier = modifier.navigationBarsPadding().padding(12.dp).fillMaxWidth()) {
        Row(Modifier.padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                if (writable) stringResource(if (clip.move) R.string.files_paste_move else R.string.files_paste_copy, clip.items.size)
                else stringResource(R.string.files_paste_read_only),
                style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f),
            )
            TextButton(onClick = viewModel::cancelClipboard) {
                Text(stringResource(R.string.files_cancel), color = MaterialTheme.colorScheme.inverseOnSurface)
            }
            FilledTonalButton(onClick = viewModel::paste, enabled = writable) { Text(stringResource(R.string.files_paste)) }
        }
    }
}

@Composable
private fun Dialogs(state: FilesUiState, viewModel: FilesViewModel) {
    when (val dialog = state.dialog) {
        FilesDialog.NewFolder -> NameDialog(stringResource(R.string.files_new_folder), "", stringResource(R.string.files_create),
            viewModel::dismissDialog, viewModel::newFolder)
        is FilesDialog.Rename -> NameDialog(stringResource(R.string.files_rename), dialog.item.name, stringResource(R.string.files_rename),
            viewModel::dismissDialog) { viewModel.rename(dialog.item, it) }
        is FilesDialog.Trash -> AlertDialog(
            onDismissRequest = viewModel::dismissDialog,
            icon = { Symbol(Symbols.trash, null) },
            title = { Text(stringResource(R.string.files_trash_question, dialog.items.size)) },
            text = { Text(stringResource(R.string.files_trash_detail)) },
            confirmButton = { TextButton(onClick = { viewModel.trash(dialog.items) }) { Text(stringResource(R.string.files_trash)) } },
            dismissButton = { TextButton(onClick = viewModel::dismissDialog) { Text(stringResource(R.string.files_cancel)) } },
        )
        null -> Unit
    }
}

@Composable
private fun NameDialog(title: String, initial: String, confirm: String, onDismiss: () -> Unit, onConfirm: (String) -> Unit) {
    var name by remember { mutableStateOf(initial) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val valid = name.isNotBlank() && '/' !in name && name.trim() !in setOf(".", "..")
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            OutlinedTextField(value = name, onValueChange = { name = it }, singleLine = true, label = { Text(stringResource(R.string.files_name)) },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done), modifier = Modifier.focusRequester(focus))
        },
        confirmButton = { TextButton(onClick = { onConfirm(name) }, enabled = valid) { Text(confirm) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.files_cancel)) } },
    )
}

@Composable
private fun Message(text: String, retry: (() -> Unit)?) {
    Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Symbol(Symbols.folder, null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(text, style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(top = 12.dp))
        if (retry != null) TextButton(onClick = retry) { Text(stringResource(R.string.files_retry)) }
    }
}

private fun sortLabel(sort: FileSort) = when (sort) {
    FileSort.NAME -> R.string.files_sort_name
    FileSort.MTIME -> R.string.files_sort_mtime
    FileSort.SIZE -> R.string.files_sort_size
    FileSort.TYPE -> R.string.files_sort_type
}
