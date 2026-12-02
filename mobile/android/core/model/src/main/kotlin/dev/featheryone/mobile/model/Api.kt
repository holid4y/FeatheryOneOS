package dev.featheryone.mobile.model

import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.descriptors.PrimitiveKind
import kotlinx.serialization.descriptors.PrimitiveSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.Json

val LinkJson = Json {
    ignoreUnknownKeys = true
    explicitNulls = false
}

@Serializable
data class ApiErrorBody(val error: String = "", val message: String = "")

@Serializable
data class Ping(val service: String = "", val api: Int = 0, val paired: Boolean = false, val os: String = "linux")

enum class PcOs(val wire: String) {
    LINUX("linux"), WINDOWS("windows");

    val other: PcOs get() = if (this == LINUX) WINDOWS else LINUX

    companion object {
        fun of(wire: String?): PcOs = if (wire == WINDOWS.wire) WINDOWS else LINUX
    }
}

object WindowsSession {
    const val LOGIN = "login"
    const val LOCKED = "locked"
    const val ACTIVE = "active"
}

@Serializable
data class PairRequestReply(@SerialName("expires_in") val expiresIn: Int = 120)

@Serializable
data class PairConfirm(val code: String, @SerialName("device_name") val deviceName: String)

@Serializable
data class Pairing(
    @SerialName("device_id") val deviceId: String,
    val token: String,
    val scopes: List<String> = emptyList(),
    val pc: String = "",
)

@Serializable(with = HealthLevelSerializer::class)
enum class HealthLevel { OK, ATTENTION, FAILED, UNKNOWN }

object HealthLevelSerializer : KSerializer<HealthLevel> {
    override val descriptor = PrimitiveSerialDescriptor("HealthLevel", PrimitiveKind.STRING)
    override fun deserialize(decoder: Decoder) = when (decoder.decodeString()) {
        "ok" -> HealthLevel.OK
        "attention" -> HealthLevel.ATTENTION
        "failed" -> HealthLevel.FAILED
        else -> HealthLevel.UNKNOWN
    }
    override fun serialize(encoder: Encoder, value: HealthLevel) = encoder.encodeString(value.name.lowercase())
}

enum class Severity { OK, INFO, WARNING, ERROR, CRITICAL }

@Serializable
data class Health(
    val level: HealthLevel = HealthLevel.UNKNOWN,
    val reasons: List<String> = emptyList(),
    @SerialName("severity") val severityName: String? = null,
    val notices: List<String> = emptyList(),
) {
    val severity: Severity
        get() = when (severityName) {
            "ok" -> Severity.OK
            "info" -> Severity.INFO
            "warning" -> Severity.WARNING
            "error" -> Severity.ERROR
            "critical" -> Severity.CRITICAL
            else -> when (level) {
                HealthLevel.FAILED -> Severity.ERROR
                HealthLevel.ATTENTION -> Severity.WARNING
                else -> Severity.OK
            }
        }
}

@Serializable
data class Connection(val direct: Boolean = false, val relay: String? = null)

@Serializable
data class Cpu(val usage: Double? = null, val temp: Double? = null)

@Serializable
data class Gpu(
    val name: String? = null,
    val busy: Int? = null,
    val temp: Double? = null,
    val junction: Double? = null,
    @SerialName("power_w") val powerW: Double? = null,
    @SerialName("vram_used_mb") val vramUsedMb: Int = 0,
    @SerialName("vram_total_mb") val vramTotalMb: Int = 0,
)

@Serializable
data class Memory(val total: Long = 0, val available: Long = 0, val used: Long = 0)

@Serializable
data class Disk(
    val id: String,
    val label: String,
    val mounted: Boolean = false,
    val free: Long? = null,
    val total: Long? = null,
)

@Serializable
data class DesktopState(
    val hyprland: String? = null,
    val shell: Boolean? = null,
    val locked: Boolean? = null,
    @SerialName("wallpaper_daemon") val wallpaperDaemon: Boolean? = null,
)

@Serializable
data class Game(val title: String = "", @SerialName("class") val windowClass: String = "")

@Serializable
data class ReplayInfo(val active: Boolean? = null, val seconds: Int? = null)

@Serializable
data class AudioLevel(
    val volume: Int? = null,
    val muted: Boolean? = null,
    @SerialName("mic_muted") val micMuted: Boolean? = null,
)

@Serializable
data class ThemeMode(val mode: String? = null, val revision: Long? = null)

@Serializable
data class BackupItem(val name: String, @SerialName("last_ok") val lastOk: String? = null,
                      val error: String? = null, val late: Boolean = false,
                      
                      val optional: Boolean = false)

@Serializable
data class Backup(@SerialName("last_ok") val lastOk: String? = null, val late: Boolean = false,
                  val items: List<BackupItem> = emptyList())

@Serializable
data class FailedUnit(val unit: String, val scope: String = "")

@Serializable

data class Update(val name: String? = null, val installed: String? = null, val latest: String? = null,
                  val staged: Boolean = false, val kind: String = "desktop", val label: String? = null,
                  val count: Int? = null) {
    val title: String? get() = label ?: name
}

@Serializable
data class PcStatus(
    val os: String = "linux",
    val session: String? = null,
    val time: String = "",
    val health: Health = Health(),
    val connection: Connection? = null,
    val cpu: Cpu = Cpu(),
    val gpu: List<Gpu> = emptyList(),
    val memory: Memory = Memory(),
    val disks: List<Disk> = emptyList(),
    val desktop: DesktopState = DesktopState(),
    val game: Game? = null,
    val replay: ReplayInfo = ReplayInfo(),
    val audio: AudioLevel = AudioLevel(),
    val theme: ThemeMode? = null,
    val backup: Backup? = null,
    @SerialName("services_failed") val servicesFailed: List<FailedUnit>? = null,
    val updates: List<Update> = emptyList(),
    val windows: WindowsInfo? = null,
    val linux: LinuxInfo? = null,
    val system: OsInfo? = null,
    val warnings: List<String> = emptyList(),
) {
    val pcOs: PcOs get() = PcOs.of(os)
}

@Serializable
data class LinuxInfo(val host: String = "")

@Serializable
data class OsInfo(val name: String = "", val version: String = "", val uptime: Long = 0)

@Serializable
data class AudioOutput(
    val name: String,
    val description: String = name,
    val default: Boolean = false,
    val volume: Int? = null,
    val muted: Boolean = false,
)

@Serializable
data class AudioState(
    val volume: Int? = null,
    val muted: Boolean? = null,
    @SerialName("mic_muted") val micMuted: Boolean? = null,
    val outputs: List<AudioOutput> = emptyList(),
)

@Serializable
data class VolumeState(val volume: Int? = null, val muted: Boolean? = null)

@Serializable
data class MicState(@SerialName("mic_muted") val micMuted: Boolean? = null)

@Serializable
data class Clip(val game: String? = null, val name: String = "", val size: Long? = null, val time: String = "")

@Serializable
data class ReplaySaved(val saved: Boolean = false, val clip: Clip? = null)

@Serializable
data class ThemeState(
    val mode: String? = null,
    val variant: String? = null,
    @SerialName("light_dark") val lightDark: String? = null,
    @SerialName("palette_mode") val paletteMode: String? = null,
    val revision: Long? = null,
    val colours: Map<String, String> = emptyMap(),
)

@Serializable
data class AutoPair(@SerialName("device_name") val deviceName: String)

@Serializable
data class PowerPrepare(val nonce: String, @SerialName("expires_in") val expiresIn: Int = 30, val summary: List<String> = emptyList())

@Serializable
data class WindowsInfo(val available: Boolean = false, val host: String? = null)

enum class PowerAction(val path: String) { POWER_OFF("poweroff"), REBOOT("reboot"), WINDOWS("windows"), LINUX("linux") }

enum class LightDark(val value: String) { AUTO("auto"), LIGHT("light"), DARK("dark") }

enum class PaletteMode(val value: String) { DYNAMIC("dynamic"), FIXED("fixed") }
