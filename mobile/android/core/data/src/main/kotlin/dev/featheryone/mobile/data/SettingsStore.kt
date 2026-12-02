package dev.featheryone.mobile.data

import android.content.Context
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import dev.featheryone.mobile.model.LinkJson
import dev.featheryone.mobile.model.PcOs
import dev.featheryone.mobile.model.ThemeState
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

private val Context.dataStore: DataStore<Preferences> by preferencesDataStore(name = "featheryone")

class SettingsStore(private val context: Context) {
    
    data class StoredPairing(
        val host: String,
        val pcName: String,
        val deviceId: String,
        val tokenBlob: String,
        val windowsHost: String? = null,
        val lastOs: PcOs = PcOs.LINUX,
    )

    
    val pairing: Flow<StoredPairing?> = context.dataStore.data.map { p ->
        val host = p[HOST] ?: return@map null
        val token = p[TOKEN] ?: return@map null
        StoredPairing(host, p[PC_NAME].orEmpty(), p[DEVICE_ID].orEmpty(), token, p[WINDOWS_HOST], PcOs.of(p[LAST_OS]))
    }.distinctUntilChanged()

    val preferences: Flow<AppPreferences> = context.dataStore.data.map { p ->
        AppPreferences(
            followPcColours = p[FOLLOW_PC] ?: true,
            quickControls = p[CONTROLS]?.let(QuickControl::fromKeys) ?: QuickControl.defaults,
        )
    }

    val palette: Flow<ThemeState?> = context.dataStore.data.map { p ->
        p[PALETTE]?.let { runCatching { LinkJson.decodeFromString(ThemeState.serializer(), it) }.getOrNull() }
    }

    val lastHost: Flow<String?> = context.dataStore.data.map { it[LAST_HOST] }

    suspend fun savePairing(pairing: StoredPairing) {
        context.dataStore.edit {
            it[HOST] = pairing.host
            it[LAST_HOST] = pairing.host
            it[PC_NAME] = pairing.pcName
            it[DEVICE_ID] = pairing.deviceId
            it[TOKEN] = pairing.tokenBlob
        }
    }

    suspend fun clearPairing() {
        context.dataStore.edit {
            it.remove(HOST)
            it.remove(PC_NAME)
            it.remove(DEVICE_ID)
            it.remove(TOKEN)
            it.remove(WINDOWS_HOST)
            it.remove(LAST_OS)
        }
    }

    suspend fun saveWindowsHost(host: String?) {
        context.dataStore.edit { if (host.isNullOrBlank()) it.remove(WINDOWS_HOST) else it[WINDOWS_HOST] = host }
    }

    suspend fun saveLastOs(os: PcOs) {
        context.dataStore.edit { it[LAST_OS] = os.wire }
    }

    suspend fun savePalette(theme: ThemeState) {
        context.dataStore.edit { it[PALETTE] = LinkJson.encodeToString(ThemeState.serializer(), theme) }
    }

    suspend fun setFollowPcColours(enabled: Boolean) {
        context.dataStore.edit { it[FOLLOW_PC] = enabled }
    }

    suspend fun setQuickControls(controls: Set<QuickControl>) {
        context.dataStore.edit { it[CONTROLS] = controls.map(QuickControl::key).toSet() }
    }

    private companion object {
        val HOST = stringPreferencesKey("host")
        val LAST_HOST = stringPreferencesKey("last_host")
        val PC_NAME = stringPreferencesKey("pc_name")
        val DEVICE_ID = stringPreferencesKey("device_id")
        val TOKEN = stringPreferencesKey("token")
        val FOLLOW_PC = booleanPreferencesKey("follow_pc_colours")
        val CONTROLS = stringSetPreferencesKey("quick_controls")
        val PALETTE = stringPreferencesKey("palette")
        val WINDOWS_HOST = stringPreferencesKey("windows_host")
        val LAST_OS = stringPreferencesKey("last_os")
    }
}
