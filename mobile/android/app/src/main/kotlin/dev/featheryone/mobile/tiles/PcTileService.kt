package dev.featheryone.mobile.tiles

import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import dev.featheryone.mobile.FeatheryApplication
import dev.featheryone.mobile.R
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.data.PcRepository
import dev.featheryone.mobile.network.LinkException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

abstract class PcTileService : TileService() {
    private var scope: CoroutineScope? = null

    protected val repository: PcRepository
        get() = (application as FeatheryApplication).repository

    override fun onStartListening() {
        launch { refresh() }
    }

    override fun onStopListening() {
        scope?.cancel()
        scope = null
    }

    override fun onDestroy() {
        scope?.cancel()
        super.onDestroy()
    }

    
    protected abstract suspend fun refresh()

    protected fun launch(block: suspend () -> Unit) {
        val current = scope ?: CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate).also { scope = it }
        current.launch { block() }
    }

    protected fun show(state: Int, subtitle: String?) {
        val tile = qsTile ?: return
        tile.state = state
        tile.subtitle = subtitle
        tile.updateTile()
    }

    
    protected suspend fun <T> safely(block: suspend () -> T): T? = try {
        block()
    } catch (e: NotPairedException) {
        show(Tile.STATE_UNAVAILABLE, getString(R.string.tile_not_paired))
        null
    } catch (e: LinkException) {
        show(Tile.STATE_UNAVAILABLE, getString(R.string.tile_offline))
        null
    }
}

class ReplayTileService : PcTileService() {
    override suspend fun refresh() {
        val replay = safely { repository.replay() } ?: return
        
        
        if (replay.active == true) show(Tile.STATE_INACTIVE, getString(R.string.tile_replay_ready, replay.seconds ?: 30))
        else show(Tile.STATE_UNAVAILABLE, getString(R.string.tile_replay_off))
    }

    override fun onClick() {
        launch {
            show(Tile.STATE_INACTIVE, getString(R.string.tile_saving))
            val saved = safely { repository.saveReplay() } ?: return@launch
            show(Tile.STATE_INACTIVE, getString(if (saved.saved) R.string.tile_saved else R.string.tile_not_saved))
        }
    }
}

class MicTileService : PcTileService() {
    private var muted: Boolean? = null

    override suspend fun refresh() {
        val audio = safely { repository.audio() } ?: return
        paint(audio.micMuted)
    }

    override fun onClick() {
        val current = muted ?: return
        launch {
            val result = safely { repository.setMic(!current) } ?: return@launch
            paint(result.micMuted)
        }
    }

    
    private fun paint(value: Boolean?) {
        muted = value
        when (value) {
            null -> show(Tile.STATE_UNAVAILABLE, getString(R.string.tile_mic_none))
            true -> show(Tile.STATE_ACTIVE, getString(R.string.tile_mic_muted))
            false -> show(Tile.STATE_INACTIVE, getString(R.string.tile_mic_open))
        }
    }
}

class LockTileService : PcTileService() {
    override suspend fun refresh() {
        
        safely { repository.ping() } ?: return
        show(Tile.STATE_INACTIVE, null)
    }

    override fun onClick() {
        
        unlockAndRun {
            launch {
                safely { repository.lock() } ?: return@launch
                show(Tile.STATE_INACTIVE, getString(R.string.tile_locked))
            }
        }
    }
}
