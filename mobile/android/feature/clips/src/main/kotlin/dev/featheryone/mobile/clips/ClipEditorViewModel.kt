package dev.featheryone.mobile.clips

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.model.ClipMeta
import dev.featheryone.mobile.model.EditJob
import dev.featheryone.mobile.network.LinkException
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

data class EditorUiState(
    val meta: ClipMeta? = null,
    val draft: EditDraft? = null,
    val error: String? = null,
    
    val listening: Int = 0,
    val job: EditJob? = null,
    val sending: Boolean = false,
) {
    val working: Boolean get() = sending || job?.running == true
}

class ClipEditorViewModel(
    private val id: String,
    private val library: PcLibrary,
    private val pollMs: Long = 1_000,
) : ViewModel() {
    private val _state = MutableStateFlow(EditorUiState())
    val state: StateFlow<EditorUiState> = _state.asStateFlow()
    private val messages = Channel<String>(Channel.BUFFERED)
    val events: Flow<String> = messages.receiveAsFlow()
    private val opened = Channel<String>(Channel.BUFFERED)

    
    val done: Flow<String> = opened.receiveAsFlow()
    private var polling: Job? = null

    val streamUrl: String? get() = library.url("v1/clips/$id/stream")
    val framesUrl: String? get() = library.url("v1/clips/$id/frames", mapOf("count" to FRAMES.toString(), "height" to "120"))

    init {
        viewModelScope.launch {
            try {
                val meta = library.clipMeta(id)
                val draft = EditDraft.of(meta)
                _state.update {
                    it.copy(meta = meta, draft = draft,
                        error = if (draft == null || !meta.editable) "The PC could not read the duration and size of this clip; it cannot be edited." else null)
                }
            } catch (e: LinkException) {
                _state.update { it.copy(error = e.message) }
            } catch (e: NotPairedException) {
                _state.update { it.copy(error = e.message) }
            }
        }
    }

    private fun edit(change: (EditDraft) -> EditDraft) {
        if (_state.value.working) return
        _state.update { s -> s.copy(draft = s.draft?.let(change)) }
    }

    fun setRange(start: Double, end: Double) = edit { d ->
        val s = start.coerceIn(0.0, d.duration)
        val e = end.coerceIn(0.0, d.duration)
        if (e - s < EditDraft.MIN_LENGTH) d else d.copy(start = s, end = e)
    }

    fun startAt(seconds: Double) = edit { d ->
        if (d.end - seconds < EditDraft.MIN_LENGTH) d.also { messages.trySend("The start must be at least 1 s before the end.") }
        else d.copy(start = seconds.coerceIn(0.0, d.duration))
    }

    fun endAt(seconds: Double) = edit { d ->
        if (seconds - d.start < EditDraft.MIN_LENGTH) d.also { messages.trySend("The end must be at least 1 s after the start.") }
        else d.copy(end = seconds.coerceIn(0.0, d.duration))
    }

    fun setShape(shape: CropShape) = edit { d ->
        if (shape == d.shape) d else d.copy(shape = shape, crop = CropMath.fitted(shape, d.width, d.height))
    }

    fun setCrop(box: CropBox) = edit { it.copy(crop = box) }

    fun setTrack(index: Int, enabled: Boolean) = edit { d ->
        d.copy(tracks = d.tracks.map { if (it.index == index) it.copy(enabled = enabled) else it })
    }

    fun setVolume(index: Int, volume: Int) = edit { d ->
        d.copy(tracks = d.tracks.map { if (it.index == index) it.copy(volume = volume.coerceIn(0, 200)) else it })
    }

    fun setMix(mix: Boolean) = edit { it.copy(mix = mix) }

    fun listen(track: Int) = _state.update { it.copy(listening = track) }

    fun save() {
        val current = _state.value
        val draft = current.draft ?: return
        if (current.working) return
        draft.problem?.let { messages.trySend(it); return }
        _state.update { it.copy(sending = true) }
        viewModelScope.launch {
            try {
                val started = library.startEdit(id, draft.request())
                _state.update { it.copy(sending = false, job = EditJob(started.edit, "running", started.name, id)) }
                follow(started.edit)
            } catch (e: LinkException) {
                _state.update { it.copy(sending = false) }
                messages.send(e.message ?: "The PC did not respond.")
            } catch (e: NotPairedException) {
                _state.update { it.copy(sending = false) }
                messages.send(e.message ?: "No PC paired.")
            }
        }
    }

    
    private fun follow(editId: String) {
        polling?.cancel()
        polling = viewModelScope.launch {
            var misses = 0
            while (true) {
                delay(pollMs)
                val job = try {
                    library.edit(editId).also { misses = 0 }
                } catch (e: LinkException) {
                    if (++misses >= 5) {
                        messages.send("Lost contact with the PC. The edit keeps running there; the new clip shows up in the list when it finishes.")
                        _state.update { it.copy(job = null) }
                        return@launch
                    }
                    continue
                } catch (e: NotPairedException) {
                    return@launch
                }
                _state.update { it.copy(job = job) }
                when (job.state) {
                    "running" -> continue
                    "done" -> {
                        messages.send("Saved as ${job.name}.")
                        job.clip?.let { opened.send(it) }
                    }
                    "cancelled" -> messages.send("Edit cancelled.")
                    else -> messages.send(job.error ?: "The edit failed on the PC.")
                }
                if (job.state != "done") _state.update { it.copy(job = null) }
                return@launch
            }
        }
    }

    fun cancel() {
        val job = _state.value.job ?: return
        if (!job.running) return
        viewModelScope.launch {
            try {
                library.cancelEdit(job.id)
            } catch (e: LinkException) {
                messages.send(e.message ?: "The PC did not respond.")
            } catch (e: NotPairedException) {
                messages.send(e.message ?: "No PC paired.")
            }
        }
    }

    companion object {
        const val FRAMES = 10
    }
}
