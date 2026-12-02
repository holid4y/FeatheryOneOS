package dev.featheryone.mobile.files

import android.net.Uri
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.model.FileItem
import dev.featheryone.mobile.model.FileRef
import dev.featheryone.mobile.model.FileRoot
import dev.featheryone.mobile.model.FileSort
import dev.featheryone.mobile.model.RecentFile
import dev.featheryone.mobile.model.TaskView
import dev.featheryone.mobile.network.LinkException
import dev.featheryone.mobile.transfers.Destination
import dev.featheryone.mobile.transfers.TransferQueue
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class Location(val root: String, val path: String) {
    val ref get() = FileRef(root, path)
    fun child(name: String) = Location(root, if (path.isEmpty()) name else "$path/$name")
    val parent: Location? get() = if (path.isEmpty()) null else Location(root, path.substringBeforeLast('/', ""))
    val segments: List<String> get() = if (path.isEmpty()) emptyList() else path.split('/')
}

data class Clipboard(val move: Boolean, val items: List<FileRef>, val from: Location)

sealed interface FilesDialog {
    data object NewFolder : FilesDialog
    data class Rename(val item: FileItem) : FilesDialog
    data class Trash(val items: List<FileRef>) : FilesDialog
}

data class FilesUiState(
    val roots: List<FileRoot> = emptyList(),
    val recent: List<RecentFile> = emptyList(),
    val location: Location? = null,
    val writable: Boolean = false,
    val items: List<FileItem> = emptyList(),
    val total: Int = 0,
    val cursor: String? = null,
    val loading: Boolean = true,
    val refreshing: Boolean = false,
    val error: String? = null,
    val hidden: Boolean = false,
    val sort: FileSort = FileSort.NAME,
    val desc: Boolean = false,
    val dirsFirst: Boolean = true,
    val selection: Set<String> = emptySet(),
    val query: String? = null,
    val results: List<FileItem>? = null,
    val truncated: Boolean = false,
    val clipboard: Clipboard? = null,
    val task: TaskView? = null,
    val dialog: FilesDialog? = null,
) {
    
    val shown: List<FileItem> get() = results ?: items
}

data class Upload(val uri: Uri, val name: String, val size: Long)

data class FileView(val sort: FileSort = FileSort.NAME, val desc: Boolean = false, val hidden: Boolean = false,
                    val dirsFirst: Boolean = true)

interface FileViewPrefs {
    fun load(): FileView
    fun save(view: FileView)
}

private object NoPrefs : FileViewPrefs {
    override fun load() = FileView()
    override fun save(view: FileView) = Unit
}

class FilesViewModel(
    private val library: PcLibrary,
    private val transfers: TransferQueue,
    private val prefs: FileViewPrefs = NoPrefs,
) : ViewModel() {
    private val _state = MutableStateFlow(prefs.load().let { FilesUiState(sort = it.sort, desc = it.desc, hidden = it.hidden, dirsFirst = it.dirsFirst) })
    val state: StateFlow<FilesUiState> = _state.asStateFlow()
    private val messages = Channel<String>(Channel.BUFFERED)
    val events: Flow<String> = messages.receiveAsFlow()
    private var listing: Job? = null
    private var searchJob: Job? = null

    init {
        loadRoots()
    }

    fun thumb(item: FileItem, size: Int = 256): String? {
        val location = _state.value.location ?: return null
        val path = item.path ?: location.child(item.name).path
        return library.url("v1/files/thumb", mapOf("root" to location.root, "path" to path, "size" to size.toString()))
    }

    fun recentThumb(item: RecentFile): String? =
        library.url("v1/files/thumb", mapOf("root" to item.root, "path" to item.path, "size" to "256"))

    
    fun contentUrl(ref: FileRef): String? =
        library.url("v1/files/content", mapOf("root" to ref.root, "path" to ref.path, "inline" to "1"))

    fun refOf(item: FileItem): FileRef? {
        val location = _state.value.location ?: return null
        return FileRef(location.root, item.path ?: location.child(item.name).path)
    }

    

    private fun loadRoots() {
        viewModelScope.launch {
            try {
                val roots = library.fileRoots()
                val recent = runCatching { library.recentFiles() }.getOrDefault(emptyList())
                _state.update { it.copy(roots = roots, recent = recent, loading = false, refreshing = false, error = null) }
            } catch (e: LinkException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            }
        }
    }

    fun open(location: Location?) {
        _state.update {
            it.copy(location = location, items = emptyList(), selection = emptySet(), query = null, results = null,
                loading = true, error = null)
        }
        if (location == null) loadRoots() else list(location)
    }

    fun openFolder(item: FileItem) {
        val location = _state.value.location ?: return
        val path = item.path
        open(if (path != null) Location(location.root, path) else location.child(item.name))
    }

    
    fun back(): Boolean {
        val s = _state.value
        return when {
            s.selection.isNotEmpty() -> { clearSelection(); true }
            s.query != null -> { closeSearch(); true }
            s.location != null -> { open(s.location.parent); true }
            else -> false
        }
    }

    fun refresh() {
        val location = _state.value.location
        _state.update { it.copy(refreshing = true) }
        if (location == null) loadRoots() else list(location, refreshing = true)
    }

    private fun list(location: Location, refreshing: Boolean = false) {
        listing?.cancel()
        listing = viewModelScope.launch {
            try {
                val s = _state.value
                val page = library.listFiles(location.root, location.path, s.hidden, s.sort, s.desc, s.dirsFirst, null)
                _state.update {
                    it.copy(items = page.items, total = page.total, cursor = page.cursor, writable = page.writable,
                        loading = false, refreshing = false, error = null)
                }
            } catch (e: LinkException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            }
        }
    }

    fun loadMore() {
        val s = _state.value
        val location = s.location ?: return
        val cursor = s.cursor ?: return
        if (s.loading || s.results != null) return
        _state.update { it.copy(cursor = null) }
        viewModelScope.launch {
            try {
                val page = library.listFiles(location.root, location.path, s.hidden, s.sort, s.desc, s.dirsFirst, cursor)
                _state.update { it.copy(items = it.items + page.items, cursor = page.cursor) }
            } catch (e: LinkException) {
                _state.update { it.copy(cursor = cursor) }
                messages.send(e.message ?: "The PC did not respond.")
            }
        }
    }

    fun toggleHidden() = changeView { it.copy(hidden = !it.hidden) }

    
    fun toggleDirsFirst() = changeView { it.copy(dirsFirst = !it.dirsFirst) }

    
    fun sortBy(sort: FileSort) = changeView {
        if (it.sort == sort) it.copy(desc = !it.desc) else it.copy(sort = sort, desc = sort != FileSort.NAME)
    }

    private fun changeView(change: (FilesUiState) -> FilesUiState) {
        _state.update(change)
        val s = _state.value
        prefs.save(FileView(s.sort, s.desc, s.hidden, s.dirsFirst))
        s.location?.let { list(it) }
    }

    

    fun startSearch() = _state.update { it.copy(query = "", results = null, selection = emptySet()) }

    fun closeSearch() {
        searchJob?.cancel()
        _state.update { it.copy(query = null, results = null, truncated = false) }
    }

    fun search(text: String) {
        _state.update { it.copy(query = text) }
        searchJob?.cancel()
        val location = _state.value.location ?: return
        if (text.trim().length < 2) {
            _state.update { it.copy(results = null) }
            return
        }
        searchJob = viewModelScope.launch {
            delay(300)
            try {
                val found = library.searchFiles(location.root, location.path, text.trim(), _state.value.hidden)
                _state.update { it.copy(results = found.items, truncated = found.truncated) }
            } catch (e: LinkException) {
                messages.send(e.message ?: "The search failed.")
            }
        }
    }

    

    private fun key(item: FileItem) = item.path ?: item.name

    fun isSelected(item: FileItem) = key(item) in _state.value.selection

    fun toggle(item: FileItem) = _state.update {
        val k = key(item)
        it.copy(selection = if (k in it.selection) it.selection - k else it.selection + k)
    }

    fun selectAll() = _state.update { s -> s.copy(selection = s.shown.map(::key).toSet()) }

    fun clearSelection() = _state.update { it.copy(selection = emptySet()) }

    private fun selected(): List<FileItem> = _state.value.let { s -> s.shown.filter { key(it) in s.selection } }

    fun download(items: List<FileItem> = selected()) {
        val refs = items.filterNot { it.isDir }.mapNotNull { item -> refOf(item)?.let { item to it } }
        refs.forEach { (item, ref) ->
            transfers.download("v1/files/content", mapOf("root" to ref.root, "path" to ref.path), item.name,
                item.mime ?: "application/octet-stream", Destination.DOWNLOADS)
        }
        val skipped = items.size - refs.size
        messages.trySend(when {
            refs.isEmpty() -> "Folders cannot be downloaded; pick files."
            skipped > 0 -> "Downloading ${refs.size} file(s); folders were left out."
            else -> "Downloading ${refs.size} file(s) to Download/FeatheryOne."
        })
        clearSelection()
    }

    fun cut(move: Boolean) {
        val location = _state.value.location ?: return
        val refs = selected().mapNotNull(::refOf)
        if (refs.isEmpty()) return
        _state.update { it.copy(clipboard = Clipboard(move, refs, location), selection = emptySet()) }
    }

    fun cancelClipboard() = _state.update { it.copy(clipboard = null) }

    
    fun paste() {
        val s = _state.value
        val clip = s.clipboard ?: return
        val location = s.location ?: return
        _state.update { it.copy(clipboard = null) }
        viewModelScope.launch {
            try {
                val started = library.transfer(clip.move, clip.items, location.ref)
                var task = library.task(started.task)
                while (task.running) {
                    _state.update { it.copy(task = task) }
                    delay(700)
                    task = library.task(started.task)
                }
                _state.update { it.copy(task = null) }
                messages.send(when {
                    task.errors.isNotEmpty() -> "Finished with problems: ${task.errors.first()}"
                    clip.move -> "Moved."
                    else -> "Copied."
                })
                if (_state.value.location == location) list(location)
            } catch (e: LinkException) {
                _state.update { it.copy(task = null) }
                messages.send(e.message ?: "The PC did not respond.")
            }
        }
    }

    fun askNewFolder() = _state.update { it.copy(dialog = FilesDialog.NewFolder) }
    fun askRename() = selected().singleOrNull()?.let { item -> _state.update { it.copy(dialog = FilesDialog.Rename(item)) } }
    fun askTrash() = selected().mapNotNull(::refOf).takeIf { it.isNotEmpty() }?.let { refs ->
        _state.update { it.copy(dialog = FilesDialog.Trash(refs)) }
    }
    fun dismissDialog() = _state.update { it.copy(dialog = null) }

    fun newFolder(name: String) = act {
        val location = _state.value.location ?: return@act
        library.makeFolder(location.root, location.path, name.trim())
        list(location)
    }

    fun rename(item: FileItem, name: String) = act {
        val ref = refOf(item) ?: return@act
        library.renameFile(ref, name.trim())
        clearSelection()
        _state.value.location?.let { list(it) }
    }

    fun trash(items: List<FileRef>) = act {
        val result = library.trashFiles(items)
        clearSelection()
        messages.send(if (result.errors.isEmpty()) "${result.trashed} item(s) moved to the PC trash." else result.errors.first())
        _state.value.location?.let { list(it) }
    }

    fun upload(files: List<Upload>) {
        val location = _state.value.location ?: return
        files.forEach { transfers.upload(it.uri, location.ref, it.name, it.size) }
        messages.trySend("Uploading ${files.size} file(s) to this folder.")
    }

    private fun act(block: suspend () -> Unit) {
        _state.update { it.copy(dialog = null) }
        viewModelScope.launch {
            try {
                block()
            } catch (e: LinkException) {
                messages.send(e.message ?: "The PC did not respond.")
            } catch (e: NotPairedException) {
                messages.send(e.message ?: "No PC paired.")
            }
        }
    }
}
