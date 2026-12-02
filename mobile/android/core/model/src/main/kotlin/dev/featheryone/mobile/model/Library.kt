package dev.featheryone.mobile.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class ClipItem(
    val id: String,
    val game: String? = null,
    val name: String,
    val size: Long = 0,
    val time: String = "",
    val duration: Double? = null,
    
    val source: String = "gsr",
)

@Serializable
data class ClipPage(val items: List<ClipItem> = emptyList(), val total: Int = 0, val cursor: String? = null)

@Serializable
data class ClipGame(val game: String? = null, val count: Int = 0, val size: Long = 0, val latest: String = "")

@Serializable
data class ClipTrack(val index: Int, val label: String, val codec: String? = null, val channels: Int? = null)

@Serializable
data class ClipMeta(
    val id: String,
    val game: String? = null,
    val name: String,
    val size: Long = 0,
    val time: String = "",
    val duration: Double? = null,
    val width: Int? = null,
    val height: Int? = null,
    val fps: Double? = null,
    val codec: String? = null,
    val tracks: List<ClipTrack> = emptyList(),
    val source: String = "gsr",
    
    val deletable: Boolean = true,
    val editable: Boolean = true,
)

@Serializable
data class FileRoot(val id: String, val label: String, val writable: Boolean, val free: Long? = null, val total: Long? = null)

@Serializable
data class FileItem(
    val name: String,
    val type: String,
    val mime: String? = null,
    val size: Long? = null,
    val mtime: String = "",
    @SerialName("is_link") val isLink: Boolean = false,
    val hidden: Boolean = false,
    val thumb: Boolean = false,
    
    val path: String? = null,
) {
    val isDir: Boolean get() = type == "dir"
}

@Serializable
data class FileList(
    val root: String,
    val path: String,
    val writable: Boolean,
    val items: List<FileItem> = emptyList(),
    val total: Int = 0,
    val cursor: String? = null,
)

@Serializable
data class SearchResult(val root: String, val items: List<FileItem> = emptyList(), val truncated: Boolean = false)

@Serializable
data class RecentFile(
    val root: String,
    val path: String,
    val name: String,
    val mime: String? = null,
    @SerialName("when") val time: String = "",
    val thumb: Boolean = false,
)

@Serializable
data class FileRef(val root: String, val path: String)

@Serializable
data class TaskStarted(val task: String)

@Serializable
data class TaskView(
    val id: String,
    val kind: String,
    val state: String,
    @SerialName("total_bytes") val totalBytes: Long = 0,
    @SerialName("done_bytes") val doneBytes: Long = 0,
    val current: String = "",
    val errors: List<String> = emptyList(),
) {
    val running: Boolean get() = state == "running"
}

@Serializable
data class UploadState(
    @SerialName("upload_id") val uploadId: String,
    val received: Long = 0,
    val total: Long = 0,
    val done: Boolean = false,
    val path: String? = null,
)

@Serializable
data class Trashed(val trashed: Int = 0, val errors: List<String> = emptyList())

enum class FileSort(val value: String) { NAME("name"), MTIME("mtime"), SIZE("size"), TYPE("type") }

@Serializable
data class SystemStatus(
    val schema: Int = 1,
    
    val os: String = "linux",
    val time: String = "",
    val snapshots: Snapshots? = null,
    val backup: Map<String, BackupDestination> = emptyMap(),
    @SerialName("home_backup") val homeBackup: Map<String, HomeBackupDestination> = emptyMap(),
    @SerialName("auto_update") val autoUpdate: AutoUpdate? = null,
    val git: GitState? = null,
    val warnings: List<String> = emptyList(),
)

@Serializable
data class Snapshots(
    val count: Int = 0,
    @SerialName("last_daily") val lastDaily: String? = null,
    @SerialName("pre_dnf") val preDnf: Int = 0,
    val items: List<SnapshotItem> = emptyList(),
)

@Serializable
data class SnapshotItem(val id: String, val time: String = "", val type: String = "", val note: String = "")

@Serializable
data class BackupDestination(
    @SerialName("last_ok") val lastOk: String? = null,
    @SerialName("last_error") val lastError: String? = null,
    
    val optional: Boolean = false,
)

@Serializable
data class HomeBackupDestination(
    @SerialName("last_ok") val lastOk: String? = null,
    @SerialName("last_error") val lastError: String? = null,
    @SerialName("covered_bytes") val coveredBytes: Long? = null,
    val check: String? = null,
    val optional: Boolean = false,
)

@Serializable
data class AutoUpdate(val pending: List<String> = emptyList())

@Serializable
data class GitState(
    @SerialName("public_dirty") val publicDirty: Int? = null,
    @SerialName("public_last") val publicLast: String? = null,
    @SerialName("private_dirty") val privateDirty: Int? = null,
)

@Serializable
data class Versions(
    val system: String? = null,
    val kernel: String? = null,
    val hyprland: String? = null,
    val quickshell: String? = null,
    val mesa: String? = null,
    @SerialName("secure_boot") val secureBoot: Boolean? = null,
)

@Serializable
data class WallpaperItem(
    val id: String,
    val name: String = "",
    val type: String = "",
    val rating: String? = null,
    val adult: Boolean = false,
    val preview: Boolean = false,
    val width: Int? = null,
    val height: Int? = null,
)

@Serializable
data class WallpaperList(val current: String? = null, val items: List<WallpaperItem> = emptyList())

@Serializable
data class UpdateResult(
    val status: String? = null,
    val message: String? = null,
    @SerialName("reboot_required") val rebootRequired: Boolean = false,
)

@Serializable
data class UpdateCheck(
    val running: Boolean = false,
    val checked: String? = null,
    val packages: Int = 0,
    val error: String? = null,
)

@Serializable
data class SystemUpdater(
    val status: String? = null,
    val text: String? = null,
    @SerialName("reboot_required") val rebootRequired: Boolean = false,
)

enum class UpdatePhase { IDLE, CHECKING, UPDATING, DONE, REBOOT, FAILED }

@Serializable
data class UpdateState(
    val state: String = "unknown",
    val running: Boolean = false,
    @SerialName("phase") val phaseName: String? = null,
    val step: String? = null,
    val error: String? = null,
    val log: List<String> = emptyList(),
    val result: UpdateResult? = null,
    val finished: String? = null,
    val check: UpdateCheck? = null,
    val system: SystemUpdater? = null,
    val available: List<Update> = emptyList(),
) {
    val phase: UpdatePhase
        get() = when (phaseName) {
            "checking" -> UpdatePhase.CHECKING
            "updating" -> UpdatePhase.UPDATING
            "done" -> UpdatePhase.DONE
            "reboot" -> UpdatePhase.REBOOT
            "failed" -> UpdatePhase.FAILED
            "idle" -> UpdatePhase.IDLE
            else -> when {
                running -> UpdatePhase.UPDATING
                state == "failed" -> UpdatePhase.FAILED
                result?.rebootRequired == true -> UpdatePhase.REBOOT
                result != null -> UpdatePhase.DONE
                else -> UpdatePhase.IDLE
            }
        }

    
    val busy: Boolean get() = phase == UpdatePhase.CHECKING || phase == UpdatePhase.UPDATING
}

@Serializable
data class EditCrop(val x: Int, val y: Int, val width: Int, val height: Int)

@Serializable
data class EditTrack(val index: Int, val enabled: Boolean, val volume: Int)

@Serializable
data class EditRequest(
    val start: Double,
    val end: Double,
    val crop: EditCrop? = null,
    val tracks: List<EditTrack> = emptyList(),
    val mix: Boolean = false,
)

@Serializable
data class EditStarted(val edit: String, val name: String)

@Serializable
data class EditJob(
    val id: String,
    val state: String,
    val name: String = "",
    val source: String = "",
    val progress: Double = 0.0,
    
    val clip: String? = null,
    val recode: Boolean = true,
    val error: String? = null,
) {
    val running: Boolean get() = state == "running"
}

@Serializable
data class EditList(val items: List<EditJob> = emptyList())
