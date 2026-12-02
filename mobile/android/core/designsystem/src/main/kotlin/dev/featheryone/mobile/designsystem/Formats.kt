package dev.featheryone.mobile.designsystem

import java.time.LocalDate
import java.time.OffsetDateTime
import java.time.format.DateTimeFormatter
import java.time.format.DateTimeParseException
import java.util.Locale
import kotlin.math.roundToLong

object Formats {
    private val locale = Locale.US
    private val hour = DateTimeFormatter.ofPattern("HH:mm", locale)
    private val dayMonth = DateTimeFormatter.ofPattern("d MMM", locale)
    private val full = DateTimeFormatter.ofPattern("yyyy-MM-dd", locale)

    
    fun bytes(value: Long?): String {
        if (value == null || value < 0) return "—"
        val units = listOf("B", "KB", "MB", "GB", "TB")
        var size = value.toDouble()
        var unit = 0
        while (size >= 1000 && unit < units.lastIndex) {
            size /= 1000
            unit++
        }
        return if (unit == 0 || size >= 100) "${size.roundToLong()} ${units[unit]}"
        else String.format(locale, "%.1f %s", size, units[unit])
    }

    
    fun duration(seconds: Double?): String {
        if (seconds == null || seconds < 0) return "—"
        val s = seconds.roundToLong()
        return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
    }

    
    fun day(iso: String, today: LocalDate = LocalDate.now()): String = try {
        
        val time = runCatching { OffsetDateTime.parse(iso).atZoneSameInstant(java.time.ZoneId.systemDefault()) }
            .getOrElse { java.time.LocalDateTime.parse(iso.take(19)).atZone(java.time.ZoneId.systemDefault()) }
        val date = time.toLocalDate()
        when {
            date == today -> "Today, ${time.format(hour)}"
            date == today.minusDays(1) -> "Yesterday, ${time.format(hour)}"
            date.year == today.year -> "${time.format(dayMonth)}, ${time.format(hour)}"
            else -> time.format(full)
        }
    } catch (e: DateTimeParseException) {
        iso
    }
}
