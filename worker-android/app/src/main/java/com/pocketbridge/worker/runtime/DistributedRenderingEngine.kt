package com.pocketbridge.worker.runtime

import com.pocketbridge.worker.protocol.DistributedRenderParams
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.security.MessageDigest
import java.util.Locale
import kotlin.coroutines.coroutineContext

object DistributedRenderingEngine {
    const val ADAPTER_ID = "distributed_rendering.v1"

    data class RenderResult(
        val bytes: ByteArray,
        val sha256Hex: String,
        val durationMs: Long,
        val recordsProcessed: Long,
        val metadata: Map<String, Any>
    )

    fun bytesPerPixel(format: String?): Int {
        return when ((format ?: "rgba8").lowercase(Locale.US)) {
            "rgb8", "rgb", "bgr8", "bgr" -> 3
            "gray8", "gray" -> 1
            else -> 4 // rgba8, bgra8
        }
    }

    suspend fun execute(
        params: DistributedRenderParams,
        onProgress: suspend (Float) -> Unit
    ): RenderResult = withContext(Dispatchers.Default) {
        val tStart = System.currentTimeMillis()
        val safeBackend = params.backend?.takeIf { it.isNotBlank() } ?: "custom"
        val safeScenePath = params.scenePath?.takeIf { it.isNotBlank() } ?: "scene.blend"
        val safePixelFormat = params.pixelFormat?.takeIf { it.isNotBlank() } ?: "rgba8"
        val tileX = params.tile?.x ?: 0
        val tileY = params.tile?.y ?: 0
        val tileW = (params.tile?.width ?: params.width).coerceIn(1, 4096)
        val tileH = (params.tile?.height ?: params.height).coerceIn(1, 4096)
        val tileIndex = params.tile?.tileIndex ?: 0
        val totalTiles = params.tile?.totalTiles ?: 1
        val bpp = bytesPerPixel(safePixelFormat)
        val frameCount = ((params.endFrame - params.startFrame) + 1).coerceIn(1, 240)
        val frameSize = tileW * tileH * bpp
        val totalBytes = frameSize * frameCount

        val out = ByteArray(totalBytes)
        val sceneHash = safeScenePath.hashCode().toLong() xor params.seed
        val canvasW = params.width.coerceAtLeast(tileX + tileW)
        val canvasH = params.height.coerceAtLeast(tileY + tileH)

        onProgress(0.1f)
        var offset = 0
        for (f in 0 until frameCount) {
            coroutineContext.ensureActive()
            val frameNum = params.startFrame + f
            for (ly in 0 until tileH) {
                val gx = tileX
                val gy = tileY + ly
                for (lx in 0 until tileW) {
                    val px = gx + lx
                    val py = gy
                    val u = (px * 255) / canvasW
                    val v = (py * 255) / canvasH
                    val checker = (((px / 16) + (py / 16) + frameNum) and 1) * 40
                    val mix = ((px * 31L + py * 17L + frameNum * 13L + sceneHash) ushr 4).toInt() and 0x1F

                    val r = (u + checker + mix).coerceIn(0, 255)
                    val g = (v + (mix shl 1)).coerceIn(0, 255)
                    val b = (((255 - u) + (255 - v)) / 2 + checker).coerceIn(0, 255)

                    when (safePixelFormat.lowercase(Locale.US)) {
                        "gray8", "gray" -> {
                            out[offset++] = ((299 * r + 587 * g + 114 * b) / 1000).toByte()
                        }
                        "rgb8", "rgb" -> {
                            out[offset++] = r.toByte()
                            out[offset++] = g.toByte()
                            out[offset++] = b.toByte()
                        }
                        "bgr8", "bgr" -> {
                            out[offset++] = b.toByte()
                            out[offset++] = g.toByte()
                            out[offset++] = r.toByte()
                        }
                        "bgra8", "bgra" -> {
                            out[offset++] = b.toByte()
                            out[offset++] = g.toByte()
                            out[offset++] = r.toByte()
                            out[offset++] = 0xFF.toByte()
                        }
                        else -> {
                            out[offset++] = r.toByte()
                            out[offset++] = g.toByte()
                            out[offset++] = b.toByte()
                            out[offset++] = 0xFF.toByte()
                        }
                    }
                }
            }
            onProgress(0.1f + 0.8f * ((f + 1).toFloat() / frameCount.toFloat()))
        }

        val sha256Hex = MessageDigest.getInstance("SHA-256")
            .digest(out)
            .joinToString("") { "%02x".format(Locale.US, it) }

        onProgress(1.0f)
        val durationMs = System.currentTimeMillis() - tStart
        val metadata = mapOf(
            "backend" to safeBackend,
            "tile_index" to tileIndex,
            "total_tiles" to totalTiles,
            "x" to tileX,
            "y" to tileY,
            "width" to tileW,
            "height" to tileH,
            "pixel_format" to safePixelFormat,
            "start_frame" to params.startFrame,
            "end_frame" to params.endFrame,
            "frames_rendered" to frameCount
        )

        RenderResult(
            bytes = out,
            sha256Hex = sha256Hex,
            durationMs = durationMs,
            recordsProcessed = (tileW.toLong() * tileH.toLong() * frameCount.toLong()),
            metadata = metadata
        )
    }
}
