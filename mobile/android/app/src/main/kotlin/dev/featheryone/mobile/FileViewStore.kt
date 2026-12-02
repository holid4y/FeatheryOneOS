package dev.featheryone.mobile

import android.content.Context
import androidx.core.content.edit
import dev.featheryone.mobile.files.FileView
import dev.featheryone.mobile.files.FileViewPrefs
import dev.featheryone.mobile.model.FileSort

class FileViewStore(context: Context) : FileViewPrefs {
    private val prefs = context.applicationContext.getSharedPreferences("files-view", Context.MODE_PRIVATE)

    override fun load() = FileView(
        sort = FileSort.entries.firstOrNull { it.value == prefs.getString("sort", null) } ?: FileSort.NAME,
        desc = prefs.getBoolean("desc", false),
        hidden = prefs.getBoolean("hidden", false),
        dirsFirst = prefs.getBoolean("dirs_first", true),
    )

    override fun save(view: FileView) = prefs.edit {
        putString("sort", view.sort.value)
        putBoolean("desc", view.desc)
        putBoolean("hidden", view.hidden)
        putBoolean("dirs_first", view.dirsFirst)
    }
}
