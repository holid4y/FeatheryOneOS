package dev.featheryone.mobile.model

@JvmInline
value class PcAddress private constructor(val host: String) {
    val baseUrl: String
        get() = if (':' in host) "http://[$host]:$PORT/" else "http://$host:$PORT/"

    companion object {
        const val PORT = 47800
        private val label = Regex("[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?")
        private val ipv4 = Regex("\\d{1,3}(\\.\\d{1,3}){3}")

        
        fun parse(input: String): PcAddress? {
            val host = input.trim().lowercase()
                .removePrefix("http://").removePrefix("https://")
                .trimEnd('/').trimEnd('.')
                .removeSurrounding("[", "]")
            if (host.isEmpty() || host.length > 253) return null
            if (ipv4.matches(host)) {
                val octets = host.split('.').map { it.toInt() }
                if (octets.any { it > 255 }) return null
                return if (Tailnet.contains(ByteArray(4) { octets[it].toByte() })) PcAddress(host) else null
            }
            if (':' in host) {
                val bytes = parseIpv6(host) ?: return null
                return if (Tailnet.contains(bytes)) PcAddress(host) else null
            }
            return if (host.split('.').all { label.matches(it) }) PcAddress(host) else null
        }

        private fun parseIpv6(text: String): ByteArray? {
            if (!text.all { it.isDigit() || it in 'a'..'f' || it == ':' } || text.count { it == ':' } > 7) return null
            val halves = text.split("::")
            if (halves.size > 2) return null
            fun groups(part: String) = if (part.isEmpty()) emptyList() else part.split(':')
            val head = groups(halves[0])
            val tail = if (halves.size == 2) groups(halves[1]) else emptyList()
            val missing = 8 - head.size - tail.size
            if ((halves.size == 1 && missing != 0) || missing < 0) return null
            val all = head + List(if (halves.size == 2) missing else 0) { "0" } + tail
            if (all.any { it.isEmpty() || it.length > 4 }) return null
            return ByteArray(16).also { out ->
                all.forEachIndexed { i, g ->
                    val v = g.toInt(16)
                    out[2 * i] = (v shr 8).toByte()
                    out[2 * i + 1] = v.toByte()
                }
            }
        }
    }
}

object Tailnet {
    private val v6Prefix = byteArrayOf(0xfd.toByte(), 0x7a, 0x11, 0x5c, 0xa1.toByte(), 0xe0.toByte())

    fun contains(address: ByteArray): Boolean = when (address.size) {
        4 -> address[0] == 100.toByte() && (address[1].toInt() and 0xC0) == 0x40
        16 -> address.copyOfRange(0, 6).contentEquals(v6Prefix)
        else -> false
    }
}
