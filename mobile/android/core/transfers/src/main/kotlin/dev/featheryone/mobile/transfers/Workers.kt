package dev.featheryone.mobile.transfers

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.edit
import androidx.work.CoroutineWorker
import androidx.work.ForegroundInfo
import androidx.work.WorkInfo
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import dev.featheryone.mobile.data.NotPairedException
import dev.featheryone.mobile.model.FileRef
import dev.featheryone.mobile.network.LinkException
import java.io.FileInputStream
import java.io.IOException
import java.io.OutputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.Request
import org.json.JSONObject

private const val CHANNEL = "transfers"
private const val TAG = "FeatheryTransfers"
private const val MAX_ATTEMPTS = 8
private const val PROGRESS_EVERY_MS = 500L

abstract class TransferWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    protected val host get() = applicationContext as TransferHost
    protected val name get() = inputData.getString(Transfers.K_NAME).orEmpty()
    private var lastReport = 0L

    protected abstract val icon: Int
    protected abstract val titleRes: Int

    override suspend fun getForegroundInfo(): ForegroundInfo = foreground(0, 0)

    protected fun foreground(done: Long, total: Long): ForegroundInfo {
        channel(applicationContext)
        val cancel = androidx.work.WorkManager.getInstance(applicationContext).createCancelPendingIntent(id)
        val notification = NotificationCompat.Builder(applicationContext, CHANNEL)
            .setSmallIcon(icon)
            .setContentTitle(applicationContext.getString(titleRes, name))
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setProgress(if (total > 0) 1000 else 0, if (total > 0) (done * 1000 / total).toInt() else 0, total <= 0)
            .addAction(0, applicationContext.getString(R.string.transfer_cancel), cancel)
            .build()
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0
        return ForegroundInfo(id.hashCode(), notification, type)
    }

    
    protected suspend fun report(done: Long, total: Long, force: Boolean = false) {
        val now = System.currentTimeMillis()
        if (!force && now - lastReport < PROGRESS_EVERY_MS) return
        lastReport = now
        setProgress(workDataOf(Transfers.K_DONE to done, Transfers.K_TOTAL to total))
        runCatching { setForeground(foreground(done, total)) }
    }

    
    protected suspend fun startForeground(done: Long, total: Long) {
        try {
            setForeground(foreground(done, total))
        } catch (e: Exception) {
            Log.w(TAG, "no progress notification: ${e.javaClass.simpleName}")
        }
    }

    
    protected val cancelledByUser: Boolean get() = stopReason == WorkInfo.STOP_REASON_CANCELLED_BY_APP

    
    protected fun failure(e: Exception): Result {
        Log.w(TAG, "$name: ${e.javaClass.simpleName}: ${e.message}")
        return when {
            e is NotPairedException -> Result.failure(workDataOf(Transfers.K_ERROR to "No PC paired."))
            e is LinkException.Api && e.status < 500 && e.status != 429 -> Result.failure(workDataOf(Transfers.K_ERROR to e.message))
            e is IOException || e is LinkException -> if (runAttemptCount + 1 >= MAX_ATTEMPTS)
                Result.failure(workDataOf(Transfers.K_ERROR to (e.message ?: "no connection to the PC"))) else Result.retry()
            else -> Result.failure(workDataOf(Transfers.K_ERROR to "${e.javaClass.simpleName}: ${e.message ?: "no message"}"))
        }
    }

    protected fun done(uri: Uri?, titleRes: Int) {
        channel(applicationContext)
        val open = uri?.let {
            PendingIntent.getActivity(applicationContext, id.hashCode(),
                Intent(Intent.ACTION_VIEW, it).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE)
        }
        val notification = NotificationCompat.Builder(applicationContext, CHANNEL)
            .setSmallIcon(icon)
            .setContentTitle(applicationContext.getString(titleRes, name))
            .apply { if (open != null) setContentText(applicationContext.getString(R.string.transfer_tap_to_open)).setContentIntent(open) }
            .setAutoCancel(true)
            .build()
        runCatching { NotificationManagerCompat.from(applicationContext).notify(id.hashCode() + 1, notification) }
    }
}

private fun channel(context: Context) {
    val manager = context.getSystemService(NotificationManager::class.java)
    if (manager.getNotificationChannel(CHANNEL) == null) {
        manager.createNotificationChannel(NotificationChannel(CHANNEL, context.getString(R.string.transfers_channel),
            NotificationManager.IMPORTANCE_LOW).apply { description = context.getString(R.string.transfers_channel_detail) })
    }
}

class DownloadWorker(context: Context, params: WorkerParameters) : TransferWorker(context, params) {
    override val icon = R.drawable.ic_stat_download
    override val titleRes = R.string.transfer_downloading

    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val query = JSONObject(inputData.getString(Transfers.K_QUERY) ?: "{}").let { j -> j.keys().asSequence().associateWith { j.getString(it) } }
        val target = MediaTarget(applicationContext, id.toString(), name, inputData.getString(Transfers.K_MIME) ?: "application/octet-stream",
            Destination.valueOf(inputData.getString(Transfers.K_DEST) ?: Destination.DOWNLOADS.name))
        val resumable = inputData.getBoolean(Transfers.K_RESUMABLE, true)
        try {
            startForeground(0, 0)
            
            val url = host.library.sessionUrl(inputData.getString(Transfers.K_PATH).orEmpty(), query)
            val uri = target.obtain()
            var have = if (resumable) target.size(uri) else 0L
            val request = Request.Builder().url(url).apply { if (have > 0) header("Range", "bytes=$have-") }.build()
            val call = host.mediaClient.newCall(request)
            call.execute().use { response ->
                when {
                    response.code == 416 && have > 0 -> Unit                       
                    response.code == 206 -> Unit
                    response.isSuccessful -> have = 0                               
                    else -> throw LinkException.Api(response.code, "http_${response.code}", "The PC refused the download (${response.code}).", null)
                }
                if (response.code != 416) {
                    val length = response.body.contentLength()
                    val total = if (length >= 0) have + length else -1
                    target.open(uri, append = have > 0).use { out ->
                        val source = response.body.byteStream()
                        val buffer = ByteArray(256 * 1024)
                        var done = have
                        while (true) {
                            if (isStopped) {
                                call.cancel()
                                
                                
                                if (cancelledByUser) target.discard()
                                return@withContext if (cancelledByUser) Result.failure() else Result.retry()
                            }
                            val n = source.read(buffer)
                            if (n < 0) break
                            out.write(buffer, 0, n)
                            done += n
                            report(done, total)
                        }
                        report(done, if (total > 0) total else done, force = true)
                    }
                }
            }
            target.publish(uri)
            done(uri, R.string.transfer_downloaded)
            Result.success(workDataOf(Transfers.K_URI to uri.toString()))
        } catch (e: Exception) {
            failure(e).also { if (it is Result.Failure) target.discard() }
        }
    }
}

class UploadWorker(context: Context, params: WorkerParameters) : TransferWorker(context, params) {
    override val icon = R.drawable.ic_stat_upload
    override val titleRes = R.string.transfer_uploading

    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        val source = Uri.parse(inputData.getString(Transfers.K_SOURCE) ?: return@withContext Result.failure())
        val dest = FileRef(inputData.getString(Transfers.K_ROOT).orEmpty(), inputData.getString(Transfers.K_DIR).orEmpty())
        val uploadId = inputData.getString(Transfers.K_UPLOAD_ID).orEmpty()
        val resolver = applicationContext.contentResolver
        val total = inputData.getLong(Transfers.K_SIZE, -1).takeIf { it > 0 } ?: resolver.query(source,
            arrayOf(OpenableColumns.SIZE), null, null, null)?.use { if (it.moveToFirst()) it.getLong(0) else -1 } ?: -1
        if (total <= 0) return@withContext Result.failure(workDataOf(Transfers.K_ERROR to "Could not read the file size."))
        try {
            startForeground(0, total)
            var state = host.library.uploadPart(dest, name, uploadId, 0, null, total)
            val descriptor = resolver.openFileDescriptor(source, "r")
                ?: return@withContext Result.failure(workDataOf(Transfers.K_ERROR to "The file on the phone is gone."))
            descriptor.use { pfd ->
                FileInputStream(pfd.fileDescriptor).channel.use { channel ->
                    val buffer = ByteArray(CHUNK)
                    while (!state.done) {
                        if (isStopped) return@withContext if (cancelledByUser) Result.failure() else Result.retry()
                        channel.position(state.received)
                        val wanted = minOf(CHUNK.toLong(), total - state.received).toInt()
                        var filled = 0
                        while (filled < wanted) {
                            val n = channel.read(java.nio.ByteBuffer.wrap(buffer, filled, wanted - filled))
                            if (n < 0) break
                            filled += n
                        }
                        if (filled != wanted) throw IOException("the file changed size during the upload")
                        state = host.library.uploadPart(dest, name, uploadId, state.received,
                            if (filled == CHUNK) buffer else buffer.copyOf(filled), total)
                        report(state.received, total)
                    }
                }
            }
            runCatching { resolver.releasePersistableUriPermission(source, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
            done(null, R.string.transfer_uploaded)
            Result.success(workDataOf(Transfers.K_DONE to total, Transfers.K_TOTAL to total, Transfers.K_URI to state.path))
        } catch (e: LinkException.Api) {
            
            if (e.code == "offset") Result.retry() else failure(e)
        } catch (e: Exception) {
            failure(e)
        }
    }

    private companion object {
        const val CHUNK = 8 * 1024 * 1024
    }
}

internal class MediaTarget(
    private val context: Context,
    private val key: String,
    private val name: String,
    private val mime: String,
    private val destination: Destination,
) {
    private val prefs = context.getSharedPreferences("transfer-targets", Context.MODE_PRIVATE)
    private val resolver = context.contentResolver

    fun obtain(): Uri {
        prefs.getString(key, null)?.let { saved ->
            val uri = Uri.parse(saved)
            
            
            val exists = runCatching { resolver.query(uri, arrayOf(MediaStore.MediaColumns._ID), null, null, null)?.use { it.count > 0 } }
                .getOrNull() == true
            if (exists) return uri
        }
        val (collection, folder) = when (destination) {
            Destination.VIDEOS -> MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY) to "Movies/FeatheryOne"
            Destination.DOWNLOADS -> MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY) to "Download/FeatheryOne"
        }
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, mime)
            put(MediaStore.MediaColumns.RELATIVE_PATH, folder)
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = resolver.insert(collection, values) ?: throw IOException("Android did not create the destination file")
        prefs.edit { putString(key, uri.toString()) }
        return uri
    }

    
    fun size(uri: Uri): Long = try {
        resolver.openFileDescriptor(uri, "r")?.use { it.statSize } ?: 0L
    } catch (e: java.io.FileNotFoundException) {
        0L
    }

    fun open(uri: Uri, append: Boolean): OutputStream =
        resolver.openOutputStream(uri, if (append) "wa" else "wt") ?: throw IOException("could not write to the destination")

    fun publish(uri: Uri) {
        resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        prefs.edit { remove(key) }
    }

    fun discard() {
        prefs.getString(key, null)?.let { runCatching { resolver.delete(Uri.parse(it), null, null) } }
        prefs.edit { remove(key) }
    }
}
