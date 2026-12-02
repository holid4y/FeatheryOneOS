package dev.featheryone.mobile.home

import dev.featheryone.mobile.data.Switching
import dev.featheryone.mobile.model.Severity
import dev.featheryone.mobile.model.PcStatus
import dev.featheryone.mobile.model.WindowsSession
import java.time.Duration
import java.time.LocalDateTime
import java.time.format.DateTimeParseException
import java.util.Locale
import kotlin.math.roundToInt

private val numberLocale: Locale = Locale.US

sealed interface Verdict {
    data object Connecting : Verdict
    data class Offline(val notTailnet: Boolean) : Verdict
    data object Ok : Verdict
    
    data class Info(val notices: List<String>) : Verdict
    data class Attention(val reasons: List<String>, val notices: List<String> = emptyList()) : Verdict
    data class Failed(val reasons: List<String>, val critical: Boolean = false, val notices: List<String> = emptyList()) : Verdict
}

fun verdictOf(status: PcStatus?, problem: Problem?): Verdict {
    if (problem is Problem.Offline) return Verdict.Offline(problem.notTailnet)
    val health = status?.health ?: return Verdict.Connecting
    return when (health.severity) {
        Severity.CRITICAL -> Verdict.Failed(health.reasons, critical = true, notices = health.notices)
        Severity.ERROR -> Verdict.Failed(health.reasons, notices = health.notices)
        Severity.WARNING -> Verdict.Attention(health.reasons, health.notices)
        Severity.INFO -> Verdict.Info(health.notices)
        Severity.OK -> Verdict.Ok
    }
}

sealed interface Problem {
    data class Offline(val notTailnet: Boolean) : Problem
}

enum class SwitchStep { LEAVING, RESTARTING, LOGIN }

fun switchStep(switching: Switching, status: PcStatus?, offline: Boolean): SwitchStep = when {
    offline || status == null -> SwitchStep.RESTARTING
    status.pcOs == switching.target && (switching.wentDown || switching.target != switching.from) ->
        if (status.session == WindowsSession.LOGIN) SwitchStep.LOGIN else SwitchStep.RESTARTING
    !switching.wentDown && status.pcOs == switching.from -> SwitchStep.LEAVING
    else -> SwitchStep.RESTARTING
}

fun elapsed(sinceMs: Long, nowMs: Long): String {
    val seconds = ((nowMs - sinceMs) / 1000).coerceAtLeast(0)
    return if (seconds < 60) "$seconds s" else "${seconds / 60} min"
}

data class Reading(val figure: String, val detail: String, val warn: Boolean = false)

object Readings {
    
    private const val CPU_HOT = 85.0
    private const val GPU_HOT = 90.0
    private const val JUNCTION_HOT = 100.0

    fun cpu(status: PcStatus): Reading {
        val temp = status.cpu.temp
        return Reading(percent(status.cpu.usage), temp?.let(::celsius) ?: "—", warn = (temp ?: 0.0) >= CPU_HOT)
    }

    fun gpu(status: PcStatus): Reading {
        val gpu = status.gpu.firstOrNull() ?: return Reading("—", "—")
        
        val vram = if (gpu.vramTotalMb > 0) "VRAM ${gib(gpu.vramUsedMb * MIB)}" else null
        val detail = listOfNotNull(gpu.temp?.let(::celsius), vram).joinToString(" · ").ifEmpty { "—" }
        val hot = (gpu.temp ?: 0.0) >= GPU_HOT || (gpu.junction ?: 0.0) >= JUNCTION_HOT
        return Reading(percent(gpu.busy?.toDouble()), detail, warn = hot)
    }

    fun memory(status: PcStatus): Reading {
        val m = status.memory
        if (m.total <= 0) return Reading("—", "—")
        return Reading(gib(m.used), "of ${gib(m.total)}", warn = m.available * 10 < m.total)
    }

    
    fun disk(status: PcStatus): Reading {
        
        val root = status.disks.firstOrNull { it.id == "system" } ?: status.disks.firstOrNull { it.id == "C:" }
            ?: return Reading("—", "—")
        val free = root.free
        val total = root.total
        val low = free != null && total != null && total > 0 && free * 10 < total
        val backup = status.disks.firstOrNull { it.id == "backup" }
        val backupFree = backup?.free
        val second = when {
            backup == null -> ""
            !backup.mounted || backupFree == null -> " · ${shortLabel(backup.label)} unmounted"
            else -> " and ${gib(backupFree)} on ${shortLabel(backup.label)}"
        }
        val warnOthers = status.disks.any { disk ->
            val diskFree = disk.free
            val diskTotal = disk.total
            !disk.mounted || (diskFree != null && diskTotal != null && diskTotal > 0 && diskFree * 10 < diskTotal)
        }
        return Reading(free?.let(::gib) ?: "—", "free on system$second", warn = low || warnOthers)
    }

    
    fun shortLabel(label: String): String = label.substringBefore('-').ifEmpty { label }

    
    fun backup(status: PcStatus, now: LocalDateTime): Reading? {
        val backup = status.backup ?: return null
        val figure = backup.lastOk?.let { age(it, now) } ?: "—"
        val (spare, broken) = backup.items.filter { it.late || it.error != null }.partition { it.optional }
        val detail = when {
            broken.isEmpty() && spare.isEmpty() -> "disk and server up to date"
            broken.isEmpty() -> "disk up to date, optional server down"
            broken.size == 1 -> "${broken.single().name} late"
            else -> "${broken.size} targets late"
        }
        return Reading(figure, detail, warn = backup.late)
    }

    
    fun desktop(status: PcStatus): Reading {
        val d = status.desktop
        val parts = listOf(d.hyprland != null, d.shell == true, d.wallpaperDaemon == true)
        val up = parts.count { it }
        val detail = when {
            up == parts.size -> "services responding"
            d.shell != true -> "Caelestia not responding"
            d.hyprland == null -> "Hyprland not responding"
            else -> "Waywallen stopped"
        }
        return Reading("$up of ${parts.size}", detail, warn = up < parts.size)
    }

    
    fun age(isoLocal: String, now: LocalDateTime): String = try {
        val minutes = Duration.between(LocalDateTime.parse(isoLocal.take(19)), now).toMinutes().coerceAtLeast(0)
        when {
            minutes < 2 -> "now"
            minutes < 60 -> "$minutes min"
            minutes < 48 * 60 -> "${minutes / 60} h"
            else -> "${minutes / (24 * 60)} days"
        }
    } catch (e: DateTimeParseException) {
        "—"
    }

    fun percent(value: Double?): String = value?.let { "${it.roundToInt()}%" } ?: "—"

    fun celsius(value: Double): String = "${value.roundToInt()} °C"

    fun watts(value: Double): String = String.format(numberLocale, "%.0f W", value)

    
    fun gib(bytes: Long): String {
        val value = bytes / GIB
        return if (value >= 100) String.format(numberLocale, "%.0f GiB", value) else String.format(numberLocale, "%.1f GiB", value)
    }

    private const val MIB = 1024L * 1024L
    private const val GIB = 1024.0 * 1024.0 * 1024.0
}

fun freshness(updatedAtMs: Long?, nowMs: Long): String? {
    updatedAtMs ?: return null
    val seconds = ((nowMs - updatedAtMs) / 1000).coerceAtLeast(0)
    return when {
        seconds < 10 -> "Updated just now"
        seconds < 60 -> "Updated $seconds s ago"
        else -> "Updated ${seconds / 60} min ago"
    }
}
