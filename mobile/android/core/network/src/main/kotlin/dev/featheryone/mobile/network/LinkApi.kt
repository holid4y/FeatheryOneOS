package dev.featheryone.mobile.network

import dev.featheryone.mobile.model.ApiErrorBody
import dev.featheryone.mobile.model.ClipGame
import dev.featheryone.mobile.model.ClipMeta
import dev.featheryone.mobile.model.ClipPage
import dev.featheryone.mobile.model.EditJob
import dev.featheryone.mobile.model.EditList
import dev.featheryone.mobile.model.EditRequest
import dev.featheryone.mobile.model.EditStarted
import dev.featheryone.mobile.model.FileList
import dev.featheryone.mobile.model.FileRef
import dev.featheryone.mobile.model.FileRoot
import dev.featheryone.mobile.model.RecentFile
import dev.featheryone.mobile.model.SearchResult
import dev.featheryone.mobile.model.SystemStatus
import dev.featheryone.mobile.model.TaskStarted
import dev.featheryone.mobile.model.TaskView
import dev.featheryone.mobile.model.Trashed
import dev.featheryone.mobile.model.UpdateState
import dev.featheryone.mobile.model.UploadState
import dev.featheryone.mobile.model.Versions
import dev.featheryone.mobile.model.WallpaperList
import dev.featheryone.mobile.model.AudioState
import dev.featheryone.mobile.model.AutoPair
import dev.featheryone.mobile.model.LightDark
import dev.featheryone.mobile.model.LinkJson
import dev.featheryone.mobile.model.MicState
import dev.featheryone.mobile.model.PairConfirm
import dev.featheryone.mobile.model.PairRequestReply
import dev.featheryone.mobile.model.PaletteMode
import dev.featheryone.mobile.model.Pairing
import dev.featheryone.mobile.model.PcStatus
import dev.featheryone.mobile.model.Ping
import dev.featheryone.mobile.model.PowerAction
import dev.featheryone.mobile.model.PowerPrepare
import dev.featheryone.mobile.model.ReplayInfo
import dev.featheryone.mobile.model.ReplaySaved
import dev.featheryone.mobile.model.ThemeState
import dev.featheryone.mobile.model.VolumeState
import java.io.IOException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.DeserializationStrategy
import kotlinx.serialization.SerializationException
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response

data class Session(val baseUrl: String, val token: String)

data class Timed<T>(val value: T, val latencyMs: Long)

sealed class LinkException(message: String, cause: Throwable? = null) : Exception(message, cause) {
    
    class Unreachable(cause: Throwable) : LinkException(cause.message ?: "no connection", cause) {
        
        val beforeRequest: Boolean
            get() = when (val c = cause) {
                is java.net.ConnectException, is java.net.NoRouteToHostException, is java.net.UnknownHostException -> true
                is java.net.SocketTimeoutException -> c.message.orEmpty().contains("connect", ignoreCase = true)
                else -> false
            }
    }

    
    class Api(val status: Int, val code: String, message: String, val retryAfter: Int?) : LinkException(message) {
        val needsPairing: Boolean get() = status == 401 || code == "not_paired"
    }
}

class LinkApi(
    private val http: OkHttpClient,
    private val json: Json = LinkJson,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    suspend fun ping(baseUrl: String, token: String?): Timed<Ping> =
        timed(baseUrl, token, "GET", "v1/ping", null, Ping.serializer())

    suspend fun requestCode(baseUrl: String): PairRequestReply =
        send(baseUrl, null, "POST", "v1/pair/request", null, PairRequestReply.serializer())

    suspend fun confirm(baseUrl: String, code: String, deviceName: String): Pairing =
        send(baseUrl, null, "POST", "v1/pair/confirm",
            json.encodeToString(PairConfirm.serializer(), PairConfirm(code, deviceName)), Pairing.serializer())

    
    suspend fun autoPair(baseUrl: String, deviceName: String): Pairing =
        send(baseUrl, null, "POST", "v1/pair/auto",
            json.encodeToString(AutoPair.serializer(), AutoPair(deviceName)), Pairing.serializer())

    suspend fun status(session: Session): Timed<PcStatus> =
        timed(session.baseUrl, session.token, "GET", "v1/status", null, PcStatus.serializer())

    suspend fun audio(session: Session): AudioState = get(session, "v1/audio", AudioState.serializer())

    suspend fun setVolume(session: Session, volume: Int): VolumeState =
        post(session, "v1/audio/volume", obj("volume" to JsonPrimitive(volume)), VolumeState.serializer())

    suspend fun setMute(session: Session, muted: Boolean): VolumeState =
        post(session, "v1/audio/mute", obj("muted" to JsonPrimitive(muted)), VolumeState.serializer())

    suspend fun setOutput(session: Session, name: String): AudioState =
        post(session, "v1/audio/output", obj("name" to JsonPrimitive(name)), AudioState.serializer())

    suspend fun setMic(session: Session, muted: Boolean): MicState =
        post(session, "v1/audio/mic", obj("muted" to JsonPrimitive(muted)), MicState.serializer())

    suspend fun lock(session: Session) = action(session, "POST", "v1/session/lock")

    suspend fun replay(session: Session): ReplayInfo = get(session, "v1/replay", ReplayInfo.serializer())

    suspend fun saveReplay(session: Session): ReplaySaved =
        send(session.baseUrl, session.token, "POST", "v1/replay/save", null, ReplaySaved.serializer())

    suspend fun wallpaper(session: Session, next: Boolean) =
        action(session, "POST", if (next) "v1/wallpaper/next" else "v1/wallpaper/previous")

    suspend fun theme(session: Session): ThemeState = get(session, "v1/theme", ThemeState.serializer())

    suspend fun setLightDark(session: Session, value: LightDark) =
        action(session, "POST", "v1/theme/light-dark", obj("value" to JsonPrimitive(value.value)))

    suspend fun setPaletteMode(session: Session, mode: PaletteMode) =
        action(session, "POST", "v1/theme/palette", obj("mode" to JsonPrimitive(mode.value)))

    suspend fun preparePower(session: Session, action: PowerAction): PowerPrepare =
        send(session.baseUrl, session.token, "POST", "v1/actions/${action.path}/prepare", null, PowerPrepare.serializer())

    suspend fun executePower(session: Session, power: PowerAction, nonce: String) =
        action(session, "POST", "v1/actions/${power.path}/execute", obj("nonce" to JsonPrimitive(nonce)))

    suspend fun revokeDevice(session: Session, deviceId: String) = action(session, "DELETE", "v1/devices/$deviceId")

    

    suspend fun clips(session: Session, game: String?, from: String?, cursor: String?): ClipPage =
        get(session, "v1/clips", ClipPage.serializer(), mapOf("game" to game, "from" to from, "cursor" to cursor))

    suspend fun clipGames(session: Session): List<ClipGame> =
        get(session, "v1/clips/games", ListSerializer(ClipGame.serializer()))

    suspend fun clipMeta(session: Session, id: String): ClipMeta = get(session, "v1/clips/$id", ClipMeta.serializer())

    suspend fun trashClip(session: Session, id: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/clips/$id/trash", null, null)
    }

    suspend fun prepareClipDelete(session: Session, id: String): PowerPrepare =
        post(session, "v1/clips/$id/delete/prepare", "{}", PowerPrepare.serializer())

    suspend fun executeClipDelete(session: Session, id: String, nonce: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/clips/$id/delete/execute", obj("nonce" to JsonPrimitive(nonce)), null)
    }

    suspend fun startEdit(session: Session, id: String, request: EditRequest): EditStarted =
        post(session, "v1/clips/$id/edit", json.encodeToString(EditRequest.serializer(), request), EditStarted.serializer())

    suspend fun edit(session: Session, editId: String): EditJob = get(session, "v1/edits/$editId", EditJob.serializer())

    suspend fun edits(session: Session): EditList = get(session, "v1/edits", EditList.serializer())

    suspend fun cancelEdit(session: Session, editId: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/edits/$editId/cancel", null, null)
    }

    

    suspend fun wallpapers(session: Session): WallpaperList = get(session, "v1/appearance/wallpapers", WallpaperList.serializer())

    suspend fun applyWallpaper(session: Session, id: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/appearance/wallpapers/$id/apply", null, null)
    }

    

    suspend fun systemStatus(session: Session): SystemStatus = get(session, "v1/system/status", SystemStatus.serializer())

    suspend fun systemVersions(session: Session): Versions = get(session, "v1/system/versions", Versions.serializer())

    suspend fun updateState(session: Session): UpdateState = get(session, "v1/system/update", UpdateState.serializer())

    suspend fun prepareUpdate(session: Session): PowerPrepare =
        post(session, "v1/system/update/prepare", "{}", PowerPrepare.serializer())

    suspend fun executeUpdate(session: Session, nonce: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/system/update/execute", obj("nonce" to JsonPrimitive(nonce)), null)
    }

    
    suspend fun checkUpdates(session: Session) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/system/update/check", obj(), null)
    }

    suspend fun prepareRestart(session: Session, name: String): PowerPrepare =
        post(session, "v1/system/restart/$name/prepare", "{}", PowerPrepare.serializer())

    suspend fun executeRestart(session: Session, name: String, nonce: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/system/restart/$name/execute", obj("nonce" to JsonPrimitive(nonce)), null)
    }

    suspend fun prepareSnapshot(session: Session): PowerPrepare =
        post(session, "v1/system/snapshot/prepare", "{}", PowerPrepare.serializer())

    suspend fun executeSnapshot(session: Session, nonce: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/system/snapshot/execute", obj("nonce" to JsonPrimitive(nonce)), null)
    }

    

    suspend fun fileRoots(session: Session): List<FileRoot> = get(session, "v1/files/roots", ListSerializer(FileRoot.serializer()))

    suspend fun listFiles(session: Session, root: String, path: String, hidden: Boolean, sort: String, desc: Boolean,
                          dirsFirst: Boolean, cursor: String?): FileList =
        get(session, "v1/files/list", FileList.serializer(), mapOf("root" to root, "path" to path,
            "hidden" to if (hidden) "1" else null, "sort" to sort, "order" to if (desc) "desc" else null,
            "dirs" to if (dirsFirst) null else "mixed", "cursor" to cursor))

    suspend fun searchFiles(session: Session, root: String, path: String, query: String, hidden: Boolean): SearchResult =
        get(session, "v1/files/search", SearchResult.serializer(),
            mapOf("root" to root, "path" to path, "q" to query, "hidden" to if (hidden) "1" else null))

    suspend fun recentFiles(session: Session): List<RecentFile> =
        get(session, "v1/files/recent", ListSerializer(RecentFile.serializer()))

    suspend fun makeFolder(session: Session, root: String, path: String, name: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/files/mkdir",
            obj("root" to JsonPrimitive(root), "path" to JsonPrimitive(path), "name" to JsonPrimitive(name)), null)
    }

    suspend fun renameFile(session: Session, ref: FileRef, newName: String) {
        send<Unit>(session.baseUrl, session.token, "POST", "v1/files/rename",
            obj("root" to JsonPrimitive(ref.root), "path" to JsonPrimitive(ref.path), "new_name" to JsonPrimitive(newName)), null)
    }

    suspend fun transfer(session: Session, move: Boolean, items: List<FileRef>, dest: FileRef, conflict: String): TaskStarted =
        post(session, if (move) "v1/files/move" else "v1/files/copy", JsonObject(mapOf(
            "items" to refs(items), "dest" to ref(dest), "conflict" to JsonPrimitive(conflict))).toString(),
            TaskStarted.serializer())

    suspend fun task(session: Session, id: String): TaskView = get(session, "v1/tasks/$id", TaskView.serializer())

    suspend fun trashFiles(session: Session, items: List<FileRef>): Trashed =
        post(session, "v1/files/trash", JsonObject(mapOf("items" to refs(items))).toString(), Trashed.serializer())

    
    suspend fun uploadPart(session: Session, dest: FileRef, name: String, uploadId: String, start: Long, bytes: ByteArray?,
                           total: Long): UploadState {
        val range = if (bytes == null) "bytes */$total" else "bytes $start-${start + bytes.size - 1}/$total"
        val url = url(session, "v1/files/upload", mapOf("root" to dest.root, "path" to dest.path, "name" to name, "id" to uploadId))
        return timed(url, session.token, "PUT", (bytes ?: ByteArray(0)).toRequestBody(BINARY), UploadState.serializer(),
            mapOf("Content-Range" to range)).value
    }

    
    fun url(session: Session, path: String, query: Map<String, String?> = emptyMap()): HttpUrl {
        val base = session.baseUrl.toHttpUrl().resolve(path) ?: throw IllegalArgumentException("invalid route: $path")
        return base.newBuilder().apply { query.forEach { (k, v) -> if (v != null) addQueryParameter(k, v) } }.build()
    }

    private fun ref(r: FileRef): JsonElement = JsonObject(mapOf("root" to JsonPrimitive(r.root), "path" to JsonPrimitive(r.path)))

    private fun refs(items: List<FileRef>): JsonElement = JsonArray(items.map(::ref))

    
    private suspend fun action(session: Session, method: String, path: String, payload: String? = null) {
        send<Unit>(session.baseUrl, session.token, method, path, payload, null)
    }

    private fun obj(vararg fields: Pair<String, JsonPrimitive>) = JsonObject(fields.toMap()).toString()

    private suspend fun <T> get(session: Session, path: String, reader: DeserializationStrategy<T>,
                                query: Map<String, String?> = emptyMap()): T =
        timed(url(session, path, query), session.token, "GET", null, reader).value

    private suspend fun <T> post(session: Session, path: String, payload: String, reader: DeserializationStrategy<T>): T =
        send(session.baseUrl, session.token, "POST", path, payload, reader)

    private suspend fun <T> send(
        baseUrl: String, token: String?, method: String, path: String, payload: String?, reader: DeserializationStrategy<T>?,
    ): T = timed(baseUrl, token, method, path, payload, reader).value

    private suspend fun <T> timed(
        baseUrl: String, token: String?, method: String, path: String, payload: String?, reader: DeserializationStrategy<T>?,
    ): Timed<T> {
        val url = baseUrl.toHttpUrl().resolve(path) ?: throw IllegalArgumentException("invalid route: $path")
        val body = when {
            payload != null -> payload.toRequestBody(JSON)
            method == "POST" -> ByteArray(0).toRequestBody(null)
            else -> null
        }
        return timed(url, token, method, body, reader)
    }

    @Suppress("UNCHECKED_CAST")
    private suspend fun <T> timed(
        url: HttpUrl, token: String?, method: String, body: RequestBody?, reader: DeserializationStrategy<T>?,
        headers: Map<String, String> = emptyMap(),
    ): Timed<T> = withContext(io) {
        val request = Request.Builder().url(url).method(method, body).apply {
            if (token != null) header("Authorization", "Bearer $token")
            headers.forEach { (k, v) -> header(k, v) }
        }.build()
        val response = try {
            http.newCall(request).await()
        } catch (e: IOException) {
            throw LinkException.Unreachable(e)
        }
        response.use {
            val text = try {
                it.body.string()
            } catch (e: IOException) {
                throw LinkException.Unreachable(e)
            }
            if (!it.isSuccessful) throw apiError(it, text)
            val value = try {
                if (reader == null || text.isEmpty()) null else json.decodeFromString(reader, text)
            } catch (e: SerializationException) {
                throw LinkException.Api(it.code, "bad_reply", "The PC sent a reply the app does not understand.", null)
            } catch (e: IllegalArgumentException) {
                throw LinkException.Api(it.code, "bad_reply", "The PC sent a reply the app does not understand.", null)
            }
            Timed(value as T, it.receivedResponseAtMillis - it.sentRequestAtMillis)
        }
    }

    private fun apiError(response: Response, text: String): LinkException.Api {
        val parsed = try {
            json.decodeFromString(ApiErrorBody.serializer(), text)
        } catch (e: SerializationException) {
            null
        } catch (e: IllegalArgumentException) {
            null
        }
        return LinkException.Api(
            status = response.code,
            code = parsed?.error?.ifBlank { null } ?: "http_${response.code}",
            message = parsed?.message?.ifBlank { null } ?: "The PC replied with error ${response.code}.",
            retryAfter = response.header("Retry-After")?.toIntOrNull(),
        )
    }

    private companion object {
        val JSON = "application/json; charset=utf-8".toMediaType()
        val BINARY = "application/octet-stream".toMediaType()
    }
}

private suspend fun Call.await(): Response = suspendCancellableCoroutine { continuation ->
    continuation.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) = continuation.resumeWithException(e)
        override fun onResponse(call: Call, response: Response) {
            continuation.resume(response) { _, value, _ -> value.close() }
        }
    })
}
