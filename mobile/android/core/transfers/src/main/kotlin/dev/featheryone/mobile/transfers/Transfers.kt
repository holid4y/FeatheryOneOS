package dev.featheryone.mobile.transfers

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.content.edit
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.Data
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkInfo
import androidx.work.WorkManager
import androidx.work.workDataOf
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.model.FileRef
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.map
import okhttp3.OkHttpClient
import org.json.JSONObject

interface TransferHost {
    val library: PcLibrary
    val mediaClient: OkHttpClient
}

enum class Direction { DOWNLOAD, UPLOAD }

enum class Destination { VIDEOS, DOWNLOADS }

data class TransferInfo(
    val id: UUID,
    val direction: Direction,
    val name: String,
    val state: State,
    val done: Long,
    val total: Long,
    val uri: String?,
    val error: String?,
    val at: Long,
) {
    enum class State { WAITING, RUNNING, DONE, FAILED, CANCELLED }

    val fraction: Float? get() = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else null
}

interface TransferQueue {
    val all: Flow<List<TransferInfo>>
    fun download(path: String, query: Map<String, String?>, name: String, mime: String, destination: Destination,
                 resumable: Boolean = true): UUID
    fun upload(source: Uri, dest: FileRef, name: String, size: Long): UUID
    fun cancel(id: UUID)
    fun retry(id: UUID)
}

class Transfers(context: Context) : TransferQueue {
    private val app = context.applicationContext
    private val work = WorkManager.getInstance(app)
    
    private val saved = app.getSharedPreferences("transfers", Context.MODE_PRIVATE)

    override val all: Flow<List<TransferInfo>> = work.getWorkInfosByTagFlow(TAG).map { infos ->
        val alive = infos.map { it.id.toString() }.toSet()
        saved.edit { saved.all.keys.filter { it !in alive }.forEach(::remove) }
        
        infos.map(::toInfo).sortedWith(compareBy<TransferInfo> { it.state.ordinal > 1 }.thenByDescending { it.at })
    }

    override fun download(path: String, query: Map<String, String?>, name: String, mime: String, destination: Destination,
                          resumable: Boolean): UUID =
        enqueue(Direction.DOWNLOAD, name, workDataOf(
            K_PATH to path, K_QUERY to JSONObject(query.filterValues { it != null }).toString(), K_NAME to name,
            K_MIME to mime, K_DEST to destination.name, K_RESUMABLE to resumable,
        ))

    override fun upload(source: Uri, dest: FileRef, name: String, size: Long): UUID {
        
        runCatching { app.contentResolver.takePersistableUriPermission(source, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
        return enqueue(Direction.UPLOAD, name, workDataOf(
            K_SOURCE to source.toString(), K_ROOT to dest.root, K_DIR to dest.path, K_NAME to name, K_SIZE to size,
            K_UPLOAD_ID to "app-" + UUID.randomUUID().toString().replace("-", ""),
        ))
    }

    override fun cancel(id: UUID) {
        work.cancelWorkById(id)
    }

    
    override fun retry(id: UUID) {
        val text = saved.getString(id.toString(), null) ?: return
        val json = JSONObject(text)
        val data = Data.Builder()
        json.keys().forEach { key ->
            when (val value = json.get(key)) {
                is Boolean -> data.putBoolean(key, value)
                is Int -> data.putLong(key, value.toLong())
                is Long -> data.putLong(key, value)
                else -> data.putString(key, value.toString())
            }
        }
        val built = data.build()
        enqueue(if (built.getString(K_SOURCE) != null) Direction.UPLOAD else Direction.DOWNLOAD,
            built.getString(K_NAME).orEmpty(), built, replacing = id)
    }

    private fun enqueue(direction: Direction, name: String, data: Data, replacing: UUID? = null): UUID {
        val builder = if (direction == Direction.DOWNLOAD) OneTimeWorkRequestBuilder<DownloadWorker>()
        else OneTimeWorkRequestBuilder<UploadWorker>()
        val request = builder
            .setInputData(data)
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 10, TimeUnit.SECONDS)
            .addTag(TAG)
            .addTag(if (direction == Direction.DOWNLOAD) TAG_DOWN else TAG_UP)
            .addTag(NAME_PREFIX + name)
            .addTag(AT_PREFIX + System.currentTimeMillis())
            .build()
        saved.edit {
            replacing?.let { remove(it.toString()) }
            putString(request.id.toString(), JSONObject(data.keyValueMap).toString())
        }
        work.enqueueUniqueWork(request.id.toString(), ExistingWorkPolicy.KEEP, request)
        return request.id
    }

    private fun toInfo(info: WorkInfo): TransferInfo {
        val state = when (info.state) {
            WorkInfo.State.ENQUEUED, WorkInfo.State.BLOCKED -> TransferInfo.State.WAITING
            WorkInfo.State.RUNNING -> TransferInfo.State.RUNNING
            WorkInfo.State.SUCCEEDED -> TransferInfo.State.DONE
            WorkInfo.State.FAILED -> TransferInfo.State.FAILED
            WorkInfo.State.CANCELLED -> TransferInfo.State.CANCELLED
        }
        val data = if (info.state.isFinished) info.outputData else info.progress
        return TransferInfo(
            id = info.id,
            direction = if (TAG_UP in info.tags) Direction.UPLOAD else Direction.DOWNLOAD,
            name = info.tags.firstOrNull { it.startsWith(NAME_PREFIX) }?.removePrefix(NAME_PREFIX).orEmpty(),
            state = state,
            done = data.getLong(K_DONE, 0),
            total = data.getLong(K_TOTAL, 0),
            uri = info.outputData.getString(K_URI),
            error = info.outputData.getString(K_ERROR),
            at = info.tags.firstOrNull { it.startsWith(AT_PREFIX) }?.removePrefix(AT_PREFIX)?.toLongOrNull() ?: 0,
        )
    }

    companion object {
        const val TAG = "transfer"
        const val TAG_DOWN = "transfer-down"
        const val TAG_UP = "transfer-up"
        const val NAME_PREFIX = "name:"
        const val AT_PREFIX = "at:"
        const val K_PATH = "path"
        const val K_QUERY = "query"
        const val K_NAME = "name"
        const val K_MIME = "mime"
        const val K_DEST = "destination"
        const val K_RESUMABLE = "resumable"
        const val K_SOURCE = "source"
        const val K_ROOT = "root"
        const val K_DIR = "dir"
        const val K_SIZE = "size"
        const val K_UPLOAD_ID = "upload_id"
        const val K_DONE = "done"
        const val K_TOTAL = "total"
        const val K_URI = "uri"
        const val K_ERROR = "error"
    }
}
