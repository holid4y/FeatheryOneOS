package dev.featheryone.mobile.network

import java.util.concurrent.TimeUnit
import okhttp3.Dispatcher
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient

class SessionHolder {
    @Volatile var session: Session? = null
}

fun authorizedClient(base: OkHttpClient, holder: SessionHolder): OkHttpClient = base.newBuilder()
    
    
    .dispatcher(Dispatcher().apply { maxRequests = 16; maxRequestsPerHost = 6 })
    .readTimeout(60, TimeUnit.SECONDS)
    .writeTimeout(60, TimeUnit.SECONDS)
    .addInterceptor { chain ->
        val request = chain.request()
        val session = holder.session
        val pc = session?.baseUrl?.toHttpUrlOrNull()
        val toPc = session != null && pc != null && request.url.host == pc.host && request.url.port == pc.port
        chain.proceed(
            if (toPc) request.newBuilder().header("Authorization", "Bearer ${session.token}").build() else request,
        )
    }
    .build()
