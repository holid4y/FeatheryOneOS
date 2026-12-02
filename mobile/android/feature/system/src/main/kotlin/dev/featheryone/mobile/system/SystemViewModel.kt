package dev.featheryone.mobile.system

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.model.PowerPrepare
import dev.featheryone.mobile.model.SystemStatus
import dev.featheryone.mobile.model.UpdateState
import dev.featheryone.mobile.model.Versions
import dev.featheryone.mobile.network.LinkException
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

sealed interface PendingAction {
    val prepared: PowerPrepare

    data class Snapshot(override val prepared: PowerPrepare) : PendingAction
    data class Update(override val prepared: PowerPrepare) : PendingAction
    data class Restart(val name: String, override val prepared: PowerPrepare) : PendingAction
}

data class SystemUiState(
    val status: SystemStatus? = null,
    val versions: Versions? = null,
    val update: UpdateState? = null,
    val loading: Boolean = true,
    val refreshing: Boolean = false,
    val error: String? = null,
    val confirm: PendingAction? = null,
    val busy: Boolean = false,
)

class SystemViewModel(private val library: PcLibrary) : ViewModel() {
    private val _state = MutableStateFlow(SystemUiState())
    val state: StateFlow<SystemUiState> = _state.asStateFlow()
    private val messages = Channel<String>(Channel.BUFFERED)
    val events: Flow<String> = messages.receiveAsFlow()
    private var watching: Job? = null

    init {
        load()
    }

    fun refresh() {
        _state.update { it.copy(refreshing = true) }
        load()
    }

    private fun load() {
        viewModelScope.launch {
            try {
                val versions = async { runCatching { library.systemVersions() }.getOrNull() }
                val update = async { runCatching { library.updateState() }.getOrNull() }
                val status = library.systemStatus()
                _state.update {
                    it.copy(status = status, versions = versions.await(), update = update.await(), loading = false,
                        refreshing = false, error = null)
                }
                if (_state.value.update?.busy == true) watchUpdate()
            } catch (e: LinkException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(loading = false, refreshing = false, error = e.message) }
            }
        }
    }

    
    private fun watchUpdate() {
        if (watching?.isActive == true) return
        watching = viewModelScope.launch {
            var busy = true
            while (busy) {
                delay(3_000)
                val update = runCatching { library.updateState() }.getOrNull() ?: continue
                _state.update { it.copy(update = update) }
                busy = update.busy
            }
            load()
        }
    }

    
    fun checkUpdates(started: String) = act {
        library.checkUpdates()
        messages.send(started)
        _state.update { it.copy(update = (it.update ?: UpdateState()).copy(phaseName = "checking")) }
        watchUpdate()
    }

    fun askSnapshot() = act { _state.update { it.copy(confirm = PendingAction.Snapshot(library.prepareSnapshot())) } }

    fun askUpdate() = act { _state.update { it.copy(confirm = PendingAction.Update(library.prepareUpdate())) } }

    fun askRestart(name: String) = act {
        _state.update { it.copy(confirm = PendingAction.Restart(name, library.prepareRestart(name))) }
    }

    fun dismiss() = _state.update { it.copy(confirm = null) }

    
    fun confirm(messageFor: (PendingAction) -> String) {
        val pending = _state.value.confirm ?: return
        _state.update { it.copy(confirm = null) }
        act {
            when (pending) {
                is PendingAction.Snapshot -> library.executeSnapshot(pending.prepared.nonce)
                is PendingAction.Update -> library.executeUpdate(pending.prepared.nonce)
                is PendingAction.Restart -> library.executeRestart(pending.name, pending.prepared.nonce)
            }
            messages.send(messageFor(pending))
            when (pending) {
                is PendingAction.Update -> {
                    _state.update {
                        it.copy(update = (it.update ?: UpdateState()).copy(running = true, state = "activating", phaseName = "updating",
                            step = null))
                    }
                    watchUpdate()
                }
                is PendingAction.Snapshot -> {
                    delay(15_000)
                    load()
                }
                is PendingAction.Restart -> Unit
            }
        }
    }

    private fun act(block: suspend () -> Unit) {
        if (_state.value.busy) return
        _state.update { it.copy(busy = true) }
        viewModelScope.launch {
            try {
                block()
            } catch (e: LinkException) {
                messages.send(e.message ?: "The PC did not respond.")
            } catch (e: NotPairedException) {
                messages.send(e.message ?: "No PC paired.")
            } finally {
                _state.update { it.copy(busy = false) }
            }
        }
    }
}
