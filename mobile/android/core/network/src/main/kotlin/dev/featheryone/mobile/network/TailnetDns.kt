package dev.featheryone.mobile.network

import dev.featheryone.mobile.model.Tailnet
import java.net.InetAddress
import java.net.UnknownHostException
import java.util.concurrent.TimeUnit
import okhttp3.ConnectionPool
import okhttp3.Dns
import okhttp3.OkHttpClient

class TailnetDns(private val system: Dns = Dns.SYSTEM) : Dns {
    override fun lookup(hostname: String): List<InetAddress> {
        val inside = system.lookup(hostname).filter { Tailnet.contains(it.address) }
        if (inside.isEmpty()) throw UnknownHostException("$hostname does not point to the tailnet")
        return inside
    }
}

fun linkHttpClient(dns: Dns = TailnetDns()): OkHttpClient = OkHttpClient.Builder()
    .dns(dns)
    .connectTimeout(5, TimeUnit.SECONDS)
    .readTimeout(20, TimeUnit.SECONDS)
    .writeTimeout(20, TimeUnit.SECONDS)
    
    
    .connectionPool(ConnectionPool(1, 10, TimeUnit.SECONDS))
    .followRedirects(false)
    .followSslRedirects(false)
    .build()
