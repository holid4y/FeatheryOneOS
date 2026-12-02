package dev.featheryone.mobile

import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val app = application as FeatheryApplication
        val deviceName = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
            ?.takeIf { it.isNotBlank() } ?: "${Build.MANUFACTURER} ${Build.MODEL}"
        val version = packageManager.getPackageInfo(packageName, 0).versionName.orEmpty()
        val deps = AppDeps(app.repository, app.library, app.transfers, app.mediaClient, FileViewStore(this))
        setContent { FeatheryApp(deps, deviceName, version) }
    }
}
