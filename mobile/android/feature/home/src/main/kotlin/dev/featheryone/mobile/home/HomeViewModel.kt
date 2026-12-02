package dev.featheryone.mobile.home

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.AppPreferences
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.data.PcRepository
import dev.featheryone.mobile.data.QuickControl
import dev.featheryone.mobile.model.AudioOutput
import dev.featheryone.mobile.model.LightDark
import dev.featheryone.mobile.model.PaletteMode
import dev.featheryone.mobile.model.ThemeState
import dev.featheryone.mobile.model.PcStatus
import dev.featheryone.mobile.data.PcLink
import dev.featheryone.mobile.model.PcOs
import dev.featheryone.mobile.model.PowerAction
import dev.featheryone.mobile.network.LinkException
import java.net.UnknownHostException
import java.time.LocalTime
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

data class Snapshot(
    val status: PcStatus? = null,
    val latencyMs: Long? = null,
    val updatedAtMs: Long? = null,
    val problem: Problem? = null,
)

data class PowerDialog(val action: PowerAction, val summary: List<String>, val nonce: String)

data class LocalState(
    val busy: Set<String> = emptySet(),
    val records: Map<String, String> = emptyMap(),
    val lightDark: LightDark? = null,
    val paletteMode: PaletteMode? = null,
    val micMuted: Boolean? = null,
    val volume: Int? = null,
    val muted: Boolean? = null,
    val outputs: List<AudioOutput>? = null,
    val dialog: PowerDialog? = null,
    val expanded: String? = null,
    val refreshing: Boolean = false,
)

data class HomeUiState(
    val pcName: String = "",
    val snapshot: Snapshot = Snapshot(),
    val local: LocalState = LocalState(),
    val controls: Set<QuickControl> = QuickControl.defaults,
    val nowMs: Long = 0,
    val link: PcLink = PcLink(),
) {
    val onWindows: Boolean get() = (status?.pcOs ?: link.os) == PcOs.WINDOWS
    val switchStep: SwitchStep? get() = link.switching?.let { switchStep(it, status, snapshot.problem is Problem.Offline) }
    val status: PcStatus? get() = snapshot.status
    val verdict: Verdict get() = verdictOf(snapshot.status, snapshot.problem)
    val micMuted: Boolean? get() = local.micMuted ?: status?.audio?.micMuted
    val volume: Int? get() = local.volume ?: status?.audio?.volume
    val muted: Boolean? get() = local.muted ?: status?.audio?.muted
}

class HomeViewModel(
    private val repository: PcRepository,
    private val clockMs: () -> Long = System::currentTimeMillis,
    private val now: () -> LocalTime = LocalTime::now,
    private val pollMs: Long = POLL_MS,
) : ViewModel() {
    private val refreshRequests = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    private val local = MutableStateFlow(LocalState())
    private val messages = Channel<String>(Channel.BUFFERED)
    val events: Flow<String> = messages.receiveAsFlow()
    private var knownRevision: Long? = null

    
    
    private val polling: Flow<Snapshot> = flow {
        var last = Snapshot()
        while (true) {
            last = fetch(last)
            local.update { it.copy(refreshing = false, micMuted = null, volume = null, muted = null) }
            emit(last)
            withTimeoutOrNull(pollMs) { refreshRequests.first() }
        }
    }

    val state: StateFlow<HomeUiState> = combine(repository.pc, repository.preferences, polling, local, repository.link) { pc, prefs: AppPreferences, snap, loc, link ->
        HomeUiState(pc?.pcName.orEmpty(), snap, loc, prefs.quickControls, clockMs(), link)
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), HomeUiState())

    init {
        refreshTheme()
    }

    
    private fun refreshTheme() {
        viewModelScope.launch {
            runCatching { repository.theme() }.onSuccess(::applyTheme)
        }
    }

    private fun applyTheme(theme: ThemeState) = local.update {
        it.copy(
            lightDark = LightDark.entries.firstOrNull { l -> l.value == theme.lightDark },
            paletteMode = PaletteMode.entries.firstOrNull { p -> p.value == theme.paletteMode },
        )
    }

    fun refresh() {
        local.update { it.copy(refreshing = true) }
        refreshRequests.tryEmit(Unit)
    }

    fun toggleExpanded(tile: String) = local.update { it.copy(expanded = if (it.expanded == tile) null else tile) }

    fun saveReplay() = act("replay") {
        val saved = repository.saveReplay()
        val clip = saved.clip
        record("replay", if (clip != null) "Clip saved at ${hhmm()}" else "Request sent at ${hhmm()}")
    }

    fun toggleMic() = act("mic") {
        val target = !(state.value.micMuted ?: false)
        val result = repository.setMic(target)
        local.update { it.copy(micMuted = result.micMuted ?: target) }
    }

    fun lock() = act("lock") {
        repository.lock()
        record("lock", "Locked at ${hhmm()}")
    }

    fun wallpaper(next: Boolean) = act("wallpaper") {
        repository.wallpaper(next)
        record("wallpaper", if (next) "Next at ${hhmm()}" else "Previous at ${hhmm()}")
    }

    fun setLightDark(value: LightDark) = act("theme") {
        repository.setLightDark(value)
        local.update { it.copy(lightDark = value) }
    }

    fun setPaletteMode(mode: PaletteMode) = act("theme") {
        repository.setPaletteMode(mode)
        local.update { it.copy(paletteMode = mode) }
    }

    fun setVolume(volume: Int) = act("volume", refreshAfter = false) {
        local.update { it.copy(volume = volume) }
        val result = repository.setVolume(volume)
        local.update { it.copy(volume = result.volume ?: volume, muted = result.muted) }
    }

    fun toggleMute() = act("volume", refreshAfter = false) {
        val result = repository.setMute(!(state.value.muted ?: false))
        local.update { it.copy(muted = result.muted, volume = result.volume) }
    }

    fun openOutputs() = act("outputs", refreshAfter = false) {
        val audio = repository.audio()
        local.update { it.copy(outputs = audio.outputs) }
    }

    fun selectOutput(name: String) = act("outputs") {
        val audio = repository.setOutput(name)
        local.update { it.copy(outputs = null, volume = audio.volume, muted = audio.muted) }
    }

    fun closeOutputs() = local.update { it.copy(outputs = null) }

    fun preparePower(action: PowerAction) = act("power", refreshAfter = false) {
        val prepared = repository.preparePower(action)
        local.update { it.copy(dialog = PowerDialog(action, prepared.summary, prepared.nonce)) }
    }

    fun confirmPower() {
        val dialog = local.value.dialog ?: return
        local.update { it.copy(dialog = null) }
        act("power", refreshAfter = false) {
            repository.executePower(dialog.action, dialog.nonce)
            messages.send(when (dialog.action) {
                PowerAction.POWER_OFF -> "The PC is shutting down."
                PowerAction.REBOOT -> "The PC is restarting."
                PowerAction.WINDOWS -> "The PC is going to Windows."
                PowerAction.LINUX -> "The PC is going back to Linux."
            })
        }
    }

    fun dismissPower() = local.update { it.copy(dialog = null) }

    private suspend fun fetch(last: Snapshot): Snapshot = try {
        val timed = repository.status()
        noticeRevision(timed.value.theme?.revision)
        Snapshot(timed.value, timed.latencyMs, clockMs(), null)
    } catch (e: LinkException.Unreachable) {
        val notTailnet = e.cause is UnknownHostException && e.cause?.message?.contains("tailnet") == true
        last.copy(problem = Problem.Offline(notTailnet))
    } catch (e: LinkException.Api) {
        if (!e.needsPairing) messages.send(e.message ?: "The PC refused the request.")
        last
    } catch (e: NotPairedException) {
        last
    }

    
    
    private fun noticeRevision(revision: Long?) {
        if (revision == null || revision == knownRevision) return
        val first = knownRevision == null
        knownRevision = revision
        if (!first) refreshTheme()
    }

    private fun act(key: String, refreshAfter: Boolean = true, block: suspend () -> Unit) {
        if (key in local.value.busy) return
        local.update { it.copy(busy = it.busy + key) }
        viewModelScope.launch {
            try {
                block()
                if (refreshAfter) refreshRequests.tryEmit(Unit)
            } catch (e: LinkException.Unreachable) {
                messages.send("Could not reach the PC.")
            } catch (e: LinkException.Api) {
                if (!e.needsPairing) messages.send(e.message ?: "The PC refused the request.")
            } catch (e: NotPairedException) {
                
            } finally {
                local.update { it.copy(busy = it.busy - key) }
            }
        }
    }

    private fun record(key: String, text: String) = local.update { it.copy(records = it.records + (key to text)) }

    private fun hhmm(): String = now().format(HHMM)

    private companion object {
        const val POLL_MS = 5_000L
        val HHMM: DateTimeFormatter = DateTimeFormatter.ofPattern("HH:mm")
    }
}
