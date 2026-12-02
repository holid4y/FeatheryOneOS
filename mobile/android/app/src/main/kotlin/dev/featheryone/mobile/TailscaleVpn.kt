package dev.featheryone.mobile

import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.SystemClock

class TailscaleVpn(private val context: Context) {
    private var lastAsk = 0L

    private fun active(): Boolean {
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return true
        
        val network = cm.activeNetwork ?: return true
        return cm.getNetworkCapabilities(network)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true
    }

    
    @Synchronized
    fun reconnectIfDown(): Boolean {
        if (active()) return false
        val now = SystemClock.elapsedRealtime()
        if (now - lastAsk < ASK_EVERY_MS) return false
        lastAsk = now
        
        context.sendBroadcast(Intent(CONNECT).setClassName(PACKAGE, "$PACKAGE.IPNReceiver")
            .addFlags(Intent.FLAG_INCLUDE_STOPPED_PACKAGES))
        return true
    }

    private companion object {
        const val PACKAGE = "com.tailscale.ipn"
        const val CONNECT = "com.tailscale.ipn.CONNECT_VPN"
        const val ASK_EVERY_MS = 30_000L
    }
}
