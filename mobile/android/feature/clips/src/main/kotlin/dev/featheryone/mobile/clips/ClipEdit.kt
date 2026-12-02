package dev.featheryone.mobile.clips

import dev.featheryone.mobile.model.ClipMeta
import dev.featheryone.mobile.model.EditCrop
import dev.featheryone.mobile.model.EditRequest
import dev.featheryone.mobile.model.EditTrack
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

data class CropBox(val left: Float, val top: Float, val right: Float, val bottom: Float) {
    val width: Float get() = right - left
    val height: Float get() = bottom - top

    companion object {
        val Full = CropBox(0f, 0f, 1f, 1f)
    }
}

enum class CropShape(val ratio: Float?) {
    NONE(null), FREE(null), WIDE(16f / 9f), TALL(9f / 16f), SQUARE(1f), CLASSIC(4f / 3f)
}

enum class Corner { TOP_LEFT, TOP_RIGHT, BOTTOM_LEFT, BOTTOM_RIGHT }

data class TrackEdit(val index: Int, val label: String, val enabled: Boolean = true, val volume: Int = 100) {
    val kept: Boolean get() = enabled && volume > 0
}

data class EditDraft(
    val duration: Double,
    val width: Int,
    val height: Int,
    val tracks: List<TrackEdit>,
    val start: Double = 0.0,
    val end: Double = duration,
    val shape: CropShape = CropShape.NONE,
    val crop: CropBox = CropBox.Full,
    val mix: Boolean = false,
) {
    val length: Double get() = end - start
    val kept: List<TrackEdit> get() = tracks.filter { it.kept }
    val cropped: Boolean get() = shape != CropShape.NONE && cropPixels() != null
    val trimsStart: Boolean get() = start >= EDGE
    val trimsEnd: Boolean get() = end <= duration - EDGE
    val mixes: Boolean get() = mix && kept.size > 1

    
    val recodesVideo: Boolean get() = cropped || trimsStart

    val changed: Boolean
        get() = trimsStart || trimsEnd || cropped || mixes || tracks.any { !it.kept || it.volume != 100 }

    
    val problem: String?
        get() = when {
            length < MIN_LENGTH -> "Leave at least 1 second of clip."
            !changed -> "Change something to save a new clip."
            else -> null
        }

    
    fun cropPixels(): EditCrop? {
        if (shape == CropShape.NONE) return null
        var x = (crop.left * width).roundToInt().coerceIn(0, width)
        var y = (crop.top * height).roundToInt().coerceIn(0, height)
        x += x % 2
        y += y % 2
        val w = (min((crop.width * width).roundToInt(), width - x) / 2) * 2
        val h = (min((crop.height * height).roundToInt(), height - y) / 2) * 2
        if (w < MIN_CROP || h < MIN_CROP) return null
        if (x == 0 && y == 0 && w >= width - 1 && h >= height - 1) return null
        return EditCrop(x, y, w, h)
    }

    fun request(): EditRequest = EditRequest(
        start = if (trimsStart) round3(start) else 0.0,
        end = if (trimsEnd) round3(end) else duration,
        crop = cropPixels(),
        tracks = tracks.map { EditTrack(it.index, it.enabled, it.volume) },
        mix = mixes,
    )

    companion object {
        const val MIN_LENGTH = 1.0
        const val MIN_CROP = 64
        const val EDGE = 0.05

        fun of(meta: ClipMeta): EditDraft? {
            val duration = meta.duration ?: return null
            val width = meta.width ?: return null
            val height = meta.height ?: return null
            if (duration < MIN_LENGTH) return null
            return EditDraft(duration, width, height, meta.tracks.map { TrackEdit(it.index, it.label) })
        }

        private fun round3(value: Double) = (value * 1000).roundToInt() / 1000.0
    }
}

object CropMath {
    
    fun fitted(shape: CropShape, frameW: Int, frameH: Int): CropBox {
        val ratio = shape.ratio ?: return if (shape == CropShape.FREE) CropBox(0.1f, 0.1f, 0.9f, 0.9f) else CropBox.Full
        var w = 1f
        var h = w * frameW / (frameH * ratio)
        if (h > 1f) {
            h = 1f
            w = h * frameH * ratio / frameW
        }
        val left = (1f - w) / 2f
        val top = (1f - h) / 2f
        return CropBox(left, top, left + w, top + h)
    }

    fun move(box: CropBox, dx: Float, dy: Float): CropBox {
        val x = (box.left + dx).coerceIn(0f, 1f - box.width)
        val y = (box.top + dy).coerceIn(0f, 1f - box.height)
        return CropBox(x, y, x + box.width, y + box.height)
    }

    
    fun resize(box: CropBox, corner: Corner, dx: Float, dy: Float, ratio: Float?, frameW: Int, frameH: Int,
               minW: Float, minH: Float): CropBox {
        val anchorX = if (corner == Corner.TOP_LEFT || corner == Corner.BOTTOM_LEFT) box.right else box.left
        val anchorY = if (corner == Corner.TOP_LEFT || corner == Corner.TOP_RIGHT) box.bottom else box.top
        val growsLeft = anchorX == box.right
        val growsUp = anchorY == box.bottom
        val roomW = if (growsLeft) anchorX else 1f - anchorX
        val roomH = if (growsUp) anchorY else 1f - anchorY
        var w = (box.width + if (growsLeft) -dx else dx).coerceIn(minW, roomW)
        var h = (box.height + if (growsUp) -dy else dy).coerceIn(minH, roomH)
        if (ratio != null) {
            
            val byWidth = abs(dx * frameW) >= abs(dy * frameH)
            if (byWidth) h = w * frameW / (frameH * ratio) else w = h * frameH * ratio / frameW
            if (h > roomH) { h = roomH; w = h * frameH * ratio / frameW }
            if (w > roomW) { w = roomW; h = w * frameW / (frameH * ratio) }
            if (w < minW || h < minH) return box
        }
        val left = if (growsLeft) anchorX - w else anchorX
        val top = if (growsUp) anchorY - h else anchorY
        return CropBox(max(0f, left), max(0f, top), min(1f, left + w), min(1f, top + h))
    }
}

fun cutClock(seconds: Double): String {
    val tenths = (seconds * 10).roundToInt().coerceAtLeast(0)
    val s = tenths / 10
    return "%d:%02d,%d".format(s / 60, s % 60, tenths % 10)
}
