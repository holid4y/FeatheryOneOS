package dev.featheryone.mobile.data

enum class QuickControl(val key: String) {
    REPLAY("replay"),
    MIC("mic"),
    LOCK("lock"),
    THEME("theme"),
    WALLPAPER("wallpaper"),
    VOLUME("volume"),
    POWER("power");

    companion object {
        val defaults: Set<QuickControl> = entries.toSet()
        fun fromKeys(keys: Set<String>): Set<QuickControl> = entries.filter { it.key in keys }.toSet()
    }
}

data class AppPreferences(
    val followPcColours: Boolean = true,
    val quickControls: Set<QuickControl> = QuickControl.defaults,
)
