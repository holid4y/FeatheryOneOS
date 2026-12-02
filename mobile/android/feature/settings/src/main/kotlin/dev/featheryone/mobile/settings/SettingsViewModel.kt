package dev.featheryone.mobile.settings

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.AppPreferences
import dev.featheryone.mobile.data.PcRepository
import dev.featheryone.mobile.data.QuickControl
import dev.featheryone.mobile.network.LinkException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

sealed interface PingResult {
    data object Running : PingResult
    data class Answered(val latencyMs: Long) : PingResult
    data object Failed : PingResult
}

data class SettingsUiState(
    val pcName: String = "",
    val host: String = "",
    val preferences: AppPreferences = AppPreferences(),
    val ping: PingResult? = null,
    val confirmUnpair: Boolean = false,
)

class SettingsViewModel(private val repository: PcRepository) : ViewModel() {
    private val local = MutableStateFlow(SettingsUiState())

    val state: StateFlow<SettingsUiState> = combine(repository.pc, repository.preferences, local) { pc, prefs, loc ->
        loc.copy(pcName = pc?.pcName.orEmpty(), host = pc?.host.orEmpty(), preferences = prefs)
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), SettingsUiState())

    fun testConnection() {
        local.update { it.copy(ping = PingResult.Running) }
        viewModelScope.launch {
            val result = try {
                PingResult.Answered(repository.ping().latencyMs)
            } catch (e: LinkException) {
                PingResult.Failed
            }
            local.update { it.copy(ping = result) }
        }
    }

    fun setControl(control: QuickControl, enabled: Boolean) = viewModelScope.launch {
        val current = state.value.preferences.quickControls
        repository.setQuickControls(if (enabled) current + control else current - control)
    }

    fun setFollowPcColours(enabled: Boolean) = viewModelScope.launch { repository.setFollowPcColours(enabled) }

    fun askUnpair() = local.update { it.copy(confirmUnpair = true) }
    fun cancelUnpair() = local.update { it.copy(confirmUnpair = false) }

    fun unpair() {
        local.update { it.copy(confirmUnpair = false) }
        viewModelScope.launch { repository.unpair() }
    }
}
