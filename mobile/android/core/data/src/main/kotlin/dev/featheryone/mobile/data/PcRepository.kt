package dev.featheryone.mobile.data

import dev.featheryone.mobile.model.AudioState
import dev.featheryone.mobile.model.LightDark
import dev.featheryone.mobile.model.MicState
import dev.featheryone.mobile.model.PaletteMode
import dev.featheryone.mobile.model.Pairing
import dev.featheryone.mobile.model.PcAddress
import dev.featheryone.mobile.model.PcOs
import dev.featheryone.mobile.model.PcStatus
import dev.featheryone.mobile.model.Ping
import dev.featheryone.mobile.model.PowerAction
import dev.featheryone.mobile.model.PowerPrepare
import dev.featheryone.mobile.model.ReplayInfo
import dev.featheryone.mobile.model.ReplaySaved
import dev.featheryone.mobile.model.ThemeState
import dev.featheryone.mobile.model.VolumeState
import dev.featheryone.mobile.model.WindowsSession
import dev.featheryone.mobile.network.LinkApi
import dev.featheryone.mobile.network.LinkException
import dev.featheryone.mobile.network.Session
import dev.featheryone.mobile.network.Timed
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext

data class PcSession(
    val host: String,
    val pcName: String,
    val deviceId: String,
    val session: Session,
    val windows: Session? = null,
    val lastOs: PcOs = PcOs.LINUX,
) {
    fun sessionFor(os: PcOs): Session? = if (os == PcOs.LINUX) session else windows
}

data class PcLink(val os: PcOs? = null, val switching: Switching? = null)

data class Switching(val from: PcOs, val target: PcOs, val sinceMs: Long, val wentDown: Boolean = false)

class NotPairedException : Exception("No PC paired.")

interface PcRepository {
    val pc: Flow<PcSession?>
    val link: StateFlow<PcLink>
    val preferences: Flow<AppPreferences>
    val palette: Flow<ThemeState?>
    val lastHost: Flow<String?>

    
    suspend fun autoPair(address: PcAddress, deviceName: String): Boolean
    suspend fun requestCode(address: PcAddress): Int
    suspend fun confirm(address: PcAddress, code: String, deviceName: String)
    suspend fun ping(): Timed<Ping>
    suspend fun status(): Timed<PcStatus>
    suspend fun audio(): AudioState
    suspend fun setVolume(volume: Int): VolumeState
    suspend fun setMute(muted: Boolean): VolumeState
    suspend fun setOutput(name: String): AudioState
    suspend fun setMic(muted: Boolean): MicState
    suspend fun lock()
    suspend fun replay(): ReplayInfo
    suspend fun saveReplay(): ReplaySaved
    suspend fun wallpaper(next: Boolean)
    suspend fun theme(): ThemeState
    suspend fun setLightDark(value: LightDark)
    suspend fun setPaletteMode(mode: PaletteMode)
    suspend fun preparePower(action: PowerAction): PowerPrepare
    suspend fun executePower(action: PowerAction, nonce: String)
    suspend fun unpair()
    suspend fun setFollowPcColours(enabled: Boolean)
    suspend fun setQuickControls(controls: Set<QuickControl>)
}

class DefaultPcRepository(
    private val api: LinkApi,
    private val store: SettingsStore,
    private val cipher: TokenCipher,
    private val clock: () -> Long = System::currentTimeMillis,
    
    private val reconnectTailnet: () -> Boolean = { false },
) : PcRepository {
    override val pc: Flow<PcSession?> = store.pairing.map { stored ->
        stored ?: return@map null
        val token = cipher.decrypt(stored.tokenBlob) ?: return@map null
        val address = PcAddress.parse(stored.host) ?: return@map null
        val windows = stored.windowsHost?.let(PcAddress::parse)?.let { Session(it.baseUrl, token) }
        PcSession(stored.host, stored.pcName, stored.deviceId, Session(address.baseUrl, token), windows, stored.lastOs)
    }.flowOn(Dispatchers.Default) 

    private val _link = MutableStateFlow(PcLink())
    override val link: StateFlow<PcLink> = _link.asStateFlow()
    override val preferences = store.preferences
    override val palette = store.palette
    override val lastHost = store.lastHost

    override suspend fun autoPair(address: PcAddress, deviceName: String): Boolean {
        val pairing = try {
            api.autoPair(address.baseUrl, deviceName)
        } catch (e: LinkException.Api) {
            if (e.code == "auto_pair_off") return false
            throw e
        }
        save(address, pairing)
        return true
    }

    override suspend fun requestCode(address: PcAddress): Int = api.requestCode(address.baseUrl).expiresIn

    override suspend fun confirm(address: PcAddress, code: String, deviceName: String) {
        save(address, api.confirm(address.baseUrl, code, deviceName))
    }

    private suspend fun save(address: PcAddress, pairing: Pairing) {
        store.savePairing(
            SettingsStore.StoredPairing(
                host = address.host,
                pcName = pairing.pc.ifBlank { address.host.substringBefore('.') },
                deviceId = pairing.deviceId,
                tokenBlob = withContext(Dispatchers.Default) { cipher.encrypt(pairing.token) },
            ),
        )
        runCatching { refreshPalette() }
    }

    override suspend fun ping() = paired { api.ping(it.baseUrl, it.token) }
    override suspend fun status() = paired { api.status(it) }.also { learn(it.value) }
    override suspend fun audio() = paired { api.audio(it) }
    override suspend fun setVolume(volume: Int) = paired { api.setVolume(it, volume) }
    override suspend fun setMute(muted: Boolean) = paired { api.setMute(it, muted) }
    override suspend fun setOutput(name: String) = paired { api.setOutput(it, name) }
    override suspend fun setMic(muted: Boolean) = paired { api.setMic(it, muted) }
    override suspend fun lock() = paired { api.lock(it) }
    override suspend fun replay() = paired { api.replay(it) }
    override suspend fun saveReplay() = paired { api.saveReplay(it) }
    override suspend fun wallpaper(next: Boolean) = paired { api.wallpaper(it, next) }
    override suspend fun preparePower(action: PowerAction) = paired { api.preparePower(it, action) }
    override suspend fun executePower(action: PowerAction, nonce: String) {
        paired { api.executePower(it, action, nonce) }
        val from = _link.value.os ?: PcOs.LINUX
        val target = when (action) {
            PowerAction.WINDOWS -> PcOs.WINDOWS
            PowerAction.LINUX -> PcOs.LINUX
            PowerAction.REBOOT -> from
            PowerAction.POWER_OFF -> return
        }
        _link.value = PcLink(from, Switching(from, target, clock()))
    }

    
    private suspend fun learn(status: PcStatus) {
        val os = status.pcOs
        if (os == PcOs.LINUX) {
            val host = status.windows?.takeIf { it.available }?.host
            val stored = store.pairing.first()
            if (stored != null && stored.windowsHost != host) store.saveWindowsHost(host)
        }
        val switching = _link.value.switching ?: return
        val arrived = os == switching.target && (switching.wentDown || switching.target != switching.from) &&
            status.session != WindowsSession.LOGIN
        if (arrived || clock() - switching.sinceMs > SWITCH_GIVE_UP_MS) _link.update { it.copy(switching = null) }
    }

    override suspend fun theme(): ThemeState = paired { api.theme(it) }.also { store.savePalette(it) }

    override suspend fun setLightDark(value: LightDark) = paired { api.setLightDark(it, value) }
    override suspend fun setPaletteMode(mode: PaletteMode) = paired { api.setPaletteMode(it, mode) }

    private suspend fun refreshPalette() {
        theme()
    }

    override suspend fun unpair() {
        val current = pc.first()
        if (current != null) {
            
            runCatching { api.revokeDevice(current.session, current.deviceId) }
        }
        store.clearPairing()
    }

    override suspend fun setFollowPcColours(enabled: Boolean) = store.setFollowPcColours(enabled)
    override suspend fun setQuickControls(controls: Set<QuickControl>) = store.setQuickControls(controls)

    
    suspend fun <T> withSession(call: suspend (Session) -> T): T = paired(call)

    
    private suspend fun <T> paired(call: suspend (Session) -> T): T = try {
        attempt(call)
    } catch (e: LinkException.Unreachable) {
        
        
        if (!e.beforeRequest || !reconnectTailnet()) throw e
        delay(TAILNET_SETTLE_MS)
        attempt(call)
    }

    private suspend fun <T> attempt(call: suspend (Session) -> T): T {
        val current = pc.first() ?: throw NotPairedException()
        val first = _link.value.os ?: current.lastOs
        val order = if (current.windows == null) listOf(PcOs.LINUX) else listOf(first, first.other)
        var unreachable: LinkException.Unreachable? = null
        for (os in order) {
            val session = current.sessionFor(os) ?: continue
            try {
                return call(session).also { reached(os, current) }
            } catch (e: LinkException.Unreachable) {
                if (!e.beforeRequest) throw e
                unreachable = e
            } catch (e: LinkException.Api) {
                reached(os, current)
                if (os == PcOs.LINUX && e.needsPairing) store.clearPairing()
                throw e
            }
        }
        if (_link.value.switching?.wentDown == false) {
            _link.update { it.copy(switching = it.switching?.copy(wentDown = true)) }
        }
        throw checkNotNull(unreachable)
    }

    private suspend fun reached(os: PcOs, current: PcSession) {
        if (_link.value.os != os) _link.update { it.copy(os = os) }
        if (current.lastOs != os) store.saveLastOs(os)
    }

    private companion object {
        const val TAILNET_SETTLE_MS = 4_000L

        
        const val SWITCH_GIVE_UP_MS = 10 * 60_000L
    }
}
