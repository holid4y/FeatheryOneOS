package dev.featheryone.mobile

import android.app.Application
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import coil3.disk.DiskCache
import coil3.disk.directory
import coil3.memory.MemoryCache
import coil3.network.okhttp.OkHttpNetworkFetcherFactory
import dev.featheryone.mobile.data.DefaultPcLibrary
import dev.featheryone.mobile.data.DefaultPcRepository
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.data.SettingsStore
import dev.featheryone.mobile.data.TokenCipher
import dev.featheryone.mobile.network.LinkApi
import dev.featheryone.mobile.network.SessionHolder
import dev.featheryone.mobile.network.authorizedClient
import dev.featheryone.mobile.network.linkHttpClient
import dev.featheryone.mobile.transfers.TransferHost
import dev.featheryone.mobile.transfers.Transfers
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient

class FeatheryApplication : Application(), TransferHost, SingletonImageLoader.Factory {
    
    private val http by lazy { linkHttpClient() }
    private val api by lazy { LinkApi(http) }
    private val sessions = SessionHolder()
    private val vpn by lazy { TailscaleVpn(this) }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    val repository: DefaultPcRepository by lazy {
        DefaultPcRepository(api, SettingsStore(this), TokenCipher(), reconnectTailnet = vpn::reconnectIfDown).also { repo ->
            
            
            
            scope.launch {
                combine(repo.pc, repo.link) { pc, link -> pc?.let { it.sessionFor(link.os ?: it.lastOs) ?: it.session } }
                    .collect { sessions.session = it }
            }
        }
    }
    override val library: PcLibrary by lazy { DefaultPcLibrary(api, repository, sessions) }
    override val mediaClient: OkHttpClient by lazy { authorizedClient(http, sessions) }
    val transfers by lazy { Transfers(this) }

    override fun onCreate() {
        super.onCreate()
        
        repository
    }

    
    override fun newImageLoader(context: PlatformContext): ImageLoader = ImageLoader.Builder(context)
        .components { add(OkHttpNetworkFetcherFactory(callFactory = { mediaClient })) }
        .memoryCache { MemoryCache.Builder().maxSizePercent(context, 0.15).build() }
        .diskCache { DiskCache.Builder().directory(cacheDir.resolve("miniaturas")).maxSizeBytes(64L * 1024 * 1024).build() }
        .build()
}
