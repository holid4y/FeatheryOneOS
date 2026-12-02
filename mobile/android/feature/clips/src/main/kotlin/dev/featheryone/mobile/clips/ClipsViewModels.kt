package dev.featheryone.mobile.clips

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.model.ClipGame
import dev.featheryone.mobile.model.ClipItem
import dev.featheryone.mobile.model.ClipMeta
import dev.featheryone.mobile.model.EditJob
import dev.featheryone.mobile.model.PowerPrepare
import dev.featheryone.mobile.network.LinkException
import dev.featheryone.mobile.transfers.Destination
import dev.featheryone.mobile.transfers.TransferQueue
import java.time.LocalDate
import java.util.UUID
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

enum class Period(val days: Long?) { ALL(null), TODAY(0), WEEK(7), MONTH(30) }

data class ClipsUiState(
    val games: List<ClipGame> = emptyList(),
    val game: String? = null,
    val period: Period = Period.ALL,
    val items: List<ClipItem> = emptyList(),
    val total: Int = 0,
    val cursor: String? = null,
    val loading: Boolean = true,
    val loadingMore: Boolean = false,
    val refreshing: Boolean = false,
    val error: String? = null,
    
    val editing: EditJob? = null,
)

class ClipsViewModel(
    private val library: PcLibrary,
    private val today: () -> LocalDate = LocalDate::now,
    private val pollMs: Long = 1_500,
) : ViewModel() {
    private val _state = MutableStateFlow(ClipsUiState())
    val state: StateFlow<ClipsUiState> = _state.asStateFlow()
    private var job: Job? = null
    private var watching: Job? = null

    init {
        reload()
    }

    fun selectGame(game: String?) {
        if (game == _state.value.game) return
        _state.update { it.copy(game = game, items = emptyList()) }
        reload()
    }

    fun selectPeriod(period: Period) {
        if (period == _state.value.period) return
        _state.update { it.copy(period = period, items = emptyList()) }
        reload()
    }

    fun refresh() = reload(refreshing = true)

    fun removed(id: String) = _state.update { s ->
        if (s.items.none { it.id == id }) s else s.copy(items = s.items.filterNot { it.id == id }, total = s.total - 1)
    }

    fun thumb(id: String): String? = library.url("v1/clips/$id/thumb", mapOf("size" to "512"))

    private fun from(): String? = _state.value.period.days?.let { today().minusDays(it).toString() }

    private fun reload(refreshing: Boolean = false) {
        job?.cancel()
        job = viewModelScope.launch {
            _state.update { it.copy(loading = !refreshing && it.items.isEmpty(), refreshing = refreshing, error = null) }
            try {
                val games = library.clipGames()
                val page = library.clips(_state.value.game, from(), null)
                _state.update {
                    it.copy(games = games, items = page.items, total = page.total, cursor = page.cursor,
                        loading = false, refreshing = false)
                }
                watchEdits()
            } catch (e: LinkException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            }
        }
    }

    
    private fun watchEdits() {
        if (watching?.isActive == true) return
        watching = viewModelScope.launch {
            val running = try {
                library.edits().items.firstOrNull { it.running }
            } catch (e: LinkException) {
                null
            } catch (e: NotPairedException) {
                null
            } ?: return@launch
            var current: EditJob = running
            _state.update { it.copy(editing = current) }
            while (current.running) {
                delay(pollMs)
                current = try {
                    library.edit(current.id)
                } catch (e: LinkException) {
                    break
                } catch (e: NotPairedException) {
                    break
                }
                _state.update { it.copy(editing = current.takeIf { j -> j.running }) }
            }
            _state.update { it.copy(editing = null) }
            if (current.state == "done") reload(refreshing = true)
        }
    }

    
    fun loadMore() {
        val current = _state.value
        val cursor = current.cursor ?: return
        if (current.loadingMore || current.loading) return
        _state.update { it.copy(loadingMore = true) }
        viewModelScope.launch {
            try {
                val page = library.clips(current.game, from(), cursor)
                _state.update { s -> s.copy(items = s.items + page.items, cursor = page.cursor, loadingMore = false) }
            } catch (e: LinkException) {
                _state.update { it.copy(loadingMore = false, error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(loadingMore = false, error = e.message) }
            }
        }
    }
}

data class PlayerUiState(
    val meta: ClipMeta? = null,
    val error: String? = null,
    
    val track: Int = 0,
    
    val mix: Set<Int> = setOf(1, 2),
    val busy: Set<String> = emptySet(),
    val confirmDelete: PowerPrepare? = null,
    val gone: Boolean = false,
    val sharing: UUID? = null,
)

class ClipPlayerViewModel(
    private val id: String,
    private val library: PcLibrary,
    private val transfers: TransferQueue,
) : ViewModel() {
    private val _state = MutableStateFlow(PlayerUiState())
    val state: StateFlow<PlayerUiState> = _state.asStateFlow()
    private val messages = Channel<String>(Channel.BUFFERED)
    val events: Flow<String> = messages.receiveAsFlow()
    val transferList = transfers.all

    val streamUrl: String? get() = library.url("v1/clips/$id/stream")

    init {
        viewModelScope.launch {
            try {
                val meta = library.clipMeta(id)
                val mix = if (meta.tracks.isEmpty()) emptySet() else _state.value.mix.filter { t -> t <= meta.tracks.size }.toSet().ifEmpty { setOf(1) }
                _state.update { it.copy(meta = meta, mix = mix) }
            } catch (e: LinkException) {
                _state.update { it.copy(error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(error = e.message) }
            }
        }
    }

    fun selectTrack(index: Int) = _state.update { it.copy(track = index) }

    fun toggleMix(track: Int) = _state.update { s ->
        val next = if (track in s.mix) s.mix - track else s.mix + track
        s.copy(mix = next.ifEmpty { s.mix })
    }

    fun saveOriginal() {
        val meta = _state.value.meta ?: return
        transfers.download("v1/clips/$id/stream", emptyMap(), meta.name, "video/mp4", Destination.VIDEOS)
        val count = meta.tracks.size
        messages.trySend(if (count > 1) "Saving the original with its $count tracks to the phone." else "Saving the original to the phone.")
    }

    
    fun saveMix(share: Boolean) {
        val meta = _state.value.meta ?: return
        val tracks = _state.value.mix.sorted()
        val label = if (tracks.isEmpty()) "no sound" else tracks.joinToString("+")
        val name = meta.name.substringBeforeLast('.') + " ($label).mp4"
        val transfer = transfers.download("v1/clips/$id/export", mapOf("tracks" to tracks.joinToString(","), "download" to "1"),
            name, "video/mp4", Destination.VIDEOS, resumable = false)
        if (share) _state.update { it.copy(sharing = transfer) }
        else messages.trySend("Saving the mix to the phone.")
    }

    fun shared() = _state.update { it.copy(sharing = null) }

    fun trash() = act("trash") {
        library.trashClip(id)
        _state.update { it.copy(gone = true) }
    }

    fun prepareDelete() = act("delete") {
        val prepared = library.prepareClipDelete(id)
        _state.update { it.copy(confirmDelete = prepared) }
    }

    fun dismissDelete() = _state.update { it.copy(confirmDelete = null) }

    fun confirmDelete() {
        val prepared = _state.value.confirmDelete ?: return
        _state.update { it.copy(confirmDelete = null) }
        act("delete") {
            library.executeClipDelete(id, prepared.nonce)
            _state.update { it.copy(gone = true) }
        }
    }

    private fun act(key: String, block: suspend () -> Unit) {
        if (key in _state.value.busy) return
        _state.update { it.copy(busy = it.busy + key) }
        viewModelScope.launch {
            try {
                block()
            } catch (e: LinkException) {
                messages.send(e.message ?: "The PC did not respond.")
            } catch (e: NotPairedException) {
                messages.send(e.message ?: "No PC paired.")
            } finally {
                _state.update { it.copy(busy = it.busy - key) }
            }
        }
    }
}
