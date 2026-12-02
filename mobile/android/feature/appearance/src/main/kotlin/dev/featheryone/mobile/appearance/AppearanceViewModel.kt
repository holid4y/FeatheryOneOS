package dev.featheryone.mobile.appearance

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.data.PcRepository
import dev.featheryone.mobile.model.LightDark
import dev.featheryone.mobile.model.PaletteMode
import dev.featheryone.mobile.model.WallpaperItem
import dev.featheryone.mobile.network.LinkException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class AppearanceUiState(
    val items: List<WallpaperItem> = emptyList(),
    val current: String? = null,
    val type: String? = null,
    val showAdult: Boolean = false,
    val lightDark: LightDark? = null,
    val paletteMode: PaletteMode? = null,
    val loading: Boolean = true,
    val error: String? = null,
) {
    val shown: List<WallpaperItem> get() = if (type == null) items else items.filter { it.type == type }
    val types: List<String> get() = items.map { it.type }.distinct()
}

class AppearanceViewModel(private val repository: PcRepository, private val library: PcLibrary) : ViewModel() {
    private val _state = MutableStateFlow(AppearanceUiState())
    val state: StateFlow<AppearanceUiState> = _state.asStateFlow()
    private val messages = Channel<String>(Channel.BUFFERED)
    val events: Flow<String> = messages.receiveAsFlow()

    init {
        load()
    }

    fun load() {
        viewModelScope.launch {
            try {
                val list = library.wallpapers()
                val theme = runCatching { repository.theme() }.getOrNull()
                _state.update {
                    it.copy(items = list.items, current = list.current, loading = false, error = null,
                        lightDark = LightDark.entries.firstOrNull { l -> l.value == theme?.lightDark },
                        paletteMode = PaletteMode.entries.firstOrNull { p -> p.value == theme?.paletteMode })
                }
            } catch (e: LinkException) {
                _state.update { it.copy(loading = false, error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(loading = false, error = e.message) }
            }
        }
    }

    fun preview(item: WallpaperItem): String? =
        if (item.preview) library.url("v1/appearance/wallpapers/${item.id}/preview", mapOf("size" to "512")) else null

    fun filter(type: String?) = _state.update { it.copy(type = type) }

    fun toggleAdult() = _state.update { it.copy(showAdult = !it.showAdult) }

    
    fun apply(item: WallpaperItem, message: String) = act {
        library.applyWallpaper(item.id)
        _state.update { it.copy(current = item.id) }
        messages.send(message)
    }

    fun setLightDark(value: LightDark) = act {
        repository.setLightDark(value)
        _state.update { it.copy(lightDark = value) }
    }

    fun setPaletteMode(follow: Boolean) = act {
        val mode = if (follow) PaletteMode.DYNAMIC else PaletteMode.FIXED
        repository.setPaletteMode(mode)
        _state.update { it.copy(paletteMode = mode) }
    }

    private fun act(block: suspend () -> Unit) {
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
