package dev.featheryone.mobile.data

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
import dev.featheryone.mobile.model.FileSort
import dev.featheryone.mobile.model.PowerPrepare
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
import dev.featheryone.mobile.network.LinkApi
import dev.featheryone.mobile.network.SessionHolder

interface PcLibrary {
    suspend fun clips(game: String?, from: String?, cursor: String?): ClipPage
    suspend fun clipGames(): List<ClipGame>
    suspend fun clipMeta(id: String): ClipMeta
    suspend fun trashClip(id: String)
    suspend fun prepareClipDelete(id: String): PowerPrepare
    suspend fun executeClipDelete(id: String, nonce: String)
    suspend fun startEdit(id: String, request: EditRequest): EditStarted
    suspend fun edit(editId: String): EditJob
    suspend fun edits(): EditList
    suspend fun cancelEdit(editId: String)

    suspend fun fileRoots(): List<FileRoot>
    suspend fun listFiles(root: String, path: String, hidden: Boolean, sort: FileSort, desc: Boolean, dirsFirst: Boolean,
                          cursor: String?): FileList
    suspend fun searchFiles(root: String, path: String, query: String, hidden: Boolean): SearchResult
    suspend fun recentFiles(): List<RecentFile>
    suspend fun makeFolder(root: String, path: String, name: String)
    suspend fun renameFile(ref: FileRef, newName: String)
    suspend fun transfer(move: Boolean, items: List<FileRef>, dest: FileRef, conflict: String = "rename"): TaskStarted
    suspend fun task(id: String): TaskView
    suspend fun trashFiles(items: List<FileRef>): Trashed
    suspend fun uploadPart(dest: FileRef, name: String, uploadId: String, start: Long, bytes: ByteArray?, total: Long): UploadState

    suspend fun wallpapers(): WallpaperList
    suspend fun applyWallpaper(id: String)
    suspend fun systemStatus(): SystemStatus
    suspend fun systemVersions(): Versions
    suspend fun prepareSnapshot(): PowerPrepare
    suspend fun updateState(): UpdateState
    suspend fun prepareUpdate(): PowerPrepare
    suspend fun executeUpdate(nonce: String)
    suspend fun checkUpdates()
    suspend fun prepareRestart(name: String): PowerPrepare
    suspend fun executeRestart(name: String, nonce: String)
    suspend fun executeSnapshot(nonce: String)

    
    suspend fun sessionUrl(path: String, query: Map<String, String?> = emptyMap()): String

    
    fun url(path: String, query: Map<String, String?> = emptyMap()): String?
}

class DefaultPcLibrary(
    private val api: LinkApi,
    private val repository: DefaultPcRepository,
    private val holder: SessionHolder,
) : PcLibrary {
    override suspend fun clips(game: String?, from: String?, cursor: String?) =
        repository.withSession { api.clips(it, game, from, cursor) }
    override suspend fun clipGames() = repository.withSession { api.clipGames(it) }
    override suspend fun clipMeta(id: String) = repository.withSession { api.clipMeta(it, id) }
    override suspend fun trashClip(id: String) = repository.withSession { api.trashClip(it, id) }
    override suspend fun prepareClipDelete(id: String) = repository.withSession { api.prepareClipDelete(it, id) }
    override suspend fun executeClipDelete(id: String, nonce: String) =
        repository.withSession { api.executeClipDelete(it, id, nonce) }
    override suspend fun startEdit(id: String, request: EditRequest) = repository.withSession { api.startEdit(it, id, request) }
    override suspend fun edit(editId: String) = repository.withSession { api.edit(it, editId) }
    override suspend fun edits() = repository.withSession { api.edits(it) }
    override suspend fun cancelEdit(editId: String) = repository.withSession { api.cancelEdit(it, editId) }

    override suspend fun fileRoots() = repository.withSession { api.fileRoots(it) }
    override suspend fun listFiles(root: String, path: String, hidden: Boolean, sort: FileSort, desc: Boolean, dirsFirst: Boolean,
                                   cursor: String?) =
        repository.withSession { api.listFiles(it, root, path, hidden, sort.value, desc, dirsFirst, cursor) }
    override suspend fun searchFiles(root: String, path: String, query: String, hidden: Boolean) =
        repository.withSession { api.searchFiles(it, root, path, query, hidden) }
    override suspend fun recentFiles() = repository.withSession { api.recentFiles(it) }
    override suspend fun makeFolder(root: String, path: String, name: String) =
        repository.withSession { api.makeFolder(it, root, path, name) }
    override suspend fun renameFile(ref: FileRef, newName: String) = repository.withSession { api.renameFile(it, ref, newName) }
    override suspend fun transfer(move: Boolean, items: List<FileRef>, dest: FileRef, conflict: String) =
        repository.withSession { api.transfer(it, move, items, dest, conflict) }
    override suspend fun task(id: String) = repository.withSession { api.task(it, id) }
    override suspend fun trashFiles(items: List<FileRef>) = repository.withSession { api.trashFiles(it, items) }
    override suspend fun uploadPart(dest: FileRef, name: String, uploadId: String, start: Long, bytes: ByteArray?, total: Long) =
        repository.withSession { api.uploadPart(it, dest, name, uploadId, start, bytes, total) }

    override suspend fun wallpapers() = repository.withSession { api.wallpapers(it) }
    override suspend fun applyWallpaper(id: String) = repository.withSession { api.applyWallpaper(it, id) }
    override suspend fun systemStatus() = repository.withSession { api.systemStatus(it) }
    override suspend fun systemVersions() = repository.withSession { api.systemVersions(it) }
    override suspend fun prepareSnapshot() = repository.withSession { api.prepareSnapshot(it) }
    override suspend fun updateState() = repository.withSession { api.updateState(it) }
    override suspend fun prepareUpdate() = repository.withSession { api.prepareUpdate(it) }
    override suspend fun executeUpdate(nonce: String) = repository.withSession { api.executeUpdate(it, nonce) }
    override suspend fun checkUpdates() = repository.withSession { api.checkUpdates(it) }
    override suspend fun prepareRestart(name: String) = repository.withSession { api.prepareRestart(it, name) }
    override suspend fun executeRestart(name: String, nonce: String) = repository.withSession { api.executeRestart(it, name, nonce) }
    override suspend fun executeSnapshot(nonce: String) = repository.withSession { api.executeSnapshot(it, nonce) }

    override suspend fun sessionUrl(path: String, query: Map<String, String?>): String =
        repository.withSession {
            holder.session = it   
            api.url(it, path, query).toString()
        }

    override fun url(path: String, query: Map<String, String?>): String? =
        holder.session?.let { api.url(it, path, query).toString() }
}
