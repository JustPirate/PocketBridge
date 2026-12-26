package com.pocketbridge.worker.runtime

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import com.pocketbridge.worker.protocol.MediaFfmpegParams
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.security.MessageDigest
import java.util.Locale

data class EncodedVideoOutput(
    val bitstream: ByteArray,
    val codec: String,
    val containerFormat: String,
    val framesEncoded: Int
)

interface MediaCodecBackend {
    fun encodeFrames(
        width: Int,
        height: Int,
        frameCount: Int,
        startFrame: Int,
        codec: String
    ): EncodedVideoOutput
}

class AndroidMediaCodecBackend : MediaCodecBackend {
    override fun encodeFrames(
        width: Int,
        height: Int,
        frameCount: Int,
        startFrame: Int,
        codec: String
    ): EncodedVideoOutput {
        // Align dimensions to macroblock multiples of 16 for hardware MediaCodec compatibility
        val alignedW = ((width + 15) / 16) * 16
        val alignedH = ((height + 15) / 16) * 16
        val mime = when (codec.lowercase(Locale.US)) {
            "hevc", "h265" -> MediaFormat.MIMETYPE_VIDEO_HEVC
            else -> MediaFormat.MIMETYPE_VIDEO_AVC
        }
        val normalizedCodec = if (mime == MediaFormat.MIMETYPE_VIDEO_HEVC) "hevc" else "h264"

        var mediaCodec: MediaCodec? = null
        return try {
            mediaCodec = MediaCodec.createEncoderByType(mime)
            val format = MediaFormat.createVideoFormat(mime, alignedW, alignedH).apply {
                setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible)
                setInteger(MediaFormat.KEY_BIT_RATE, (alignedW * alignedH * 4).coerceIn(250_000, 8_000_000))
                setInteger(MediaFormat.KEY_FRAME_RATE, 30)
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            }
            mediaCodec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            mediaCodec.start()

            val out = ByteArrayOutputStream()
            val info = MediaCodec.BufferInfo()
            val yuvSize = (alignedW * alignedH * 3) / 2
            val frameBuf = ByteArray(yuvSize)
            var inputIdx = 0
            var inputDone = false
            var outputDone = false

            while (!outputDone) {
                if (!inputDone) {
                    val inBufId = mediaCodec.dequeueInputBuffer(10_000)
                    if (inBufId >= 0) {
                        if (inputIdx >= frameCount) {
                            mediaCodec.queueInputBuffer(
                                inBufId,
                                0,
                                0,
                                0L,
                                MediaCodec.BUFFER_FLAG_END_OF_STREAM
                            )
                            inputDone = true
                        } else {
                            fillDeterministicYuv420Frame(
                                frameBuf,
                                alignedW,
                                alignedH,
                                startFrame + inputIdx
                            )
                            val buf = mediaCodec.getInputBuffer(inBufId)
                            buf?.clear()
                            buf?.put(frameBuf, 0, minOf(buf.remaining(), frameBuf.size))
                            val ptsUs = inputIdx.toLong() * 33_333L
                            mediaCodec.queueInputBuffer(inBufId, 0, minOf(frameBuf.size, buf?.capacity() ?: frameBuf.size), ptsUs, 0)
                            inputIdx++
                        }
                    }
                }

                val outBufId = mediaCodec.dequeueOutputBuffer(info, 10_000)
                if (outBufId >= 0) {
                    val outBuf = mediaCodec.getOutputBuffer(outBufId)
                    if (outBuf != null && info.size > 0) {
                        outBuf.position(info.offset)
                        outBuf.limit(info.offset + info.size)
                        val chunk = ByteArray(info.size)
                        outBuf.get(chunk)
                        out.write(chunk)
                    }
                    mediaCodec.releaseOutputBuffer(outBufId, false)
                    if ((info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
                        outputDone = true
                    }
                } else if (outBufId == MediaCodec.INFO_TRY_AGAIN_LATER && inputDone) {
                    // Drain briefly
                    val retry = mediaCodec.dequeueOutputBuffer(info, 25_000)
                    if (retry < 0) {
                        outputDone = true
                    } else {
                        val outBuf = mediaCodec.getOutputBuffer(retry)
                        if (outBuf != null && info.size > 0) {
                            outBuf.position(info.offset)
                            outBuf.limit(info.offset + info.size)
                            val chunk = ByteArray(info.size)
                            outBuf.get(chunk)
                            out.write(chunk)
                        }
                        mediaCodec.releaseOutputBuffer(retry, false)
                        if ((info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
                            outputDone = true
                        }
                    }
                }
            }

            val bitstream = out.toByteArray()
            if (bitstream.isEmpty()) {
                throw IllegalStateException("MediaCodec produced empty bitstream")
            }
            EncodedVideoOutput(
                bitstream = bitstream,
                codec = normalizedCodec,
                containerFormat = "annexb",
                framesEncoded = frameCount
            )
        } finally {
            try { mediaCodec?.stop() } catch (_: Exception) {}
            try { mediaCodec?.release() } catch (_: Exception) {}
        }
    }

    companion object {
        fun fillDeterministicYuv420Frame(buf: ByteArray, w: Int, h: Int, frameIndex: Int) {
            val ySize = w * h
            for (y in 0 until h) {
                val rowOff = y * w
                for (x in 0 until w) {
                    buf[rowOff + x] = (((x + y + frameIndex * 7) and 0xFF)).toByte()
                }
            }
            val uvSize = buf.size - ySize
            for (i in 0 until uvSize) {
                buf[ySize + i] = ((128 + ((i + frameIndex * 3) and 0x3F)) and 0xFF).toByte()
            }
        }
    }
}

object MediaFfmpegEngine {
    const val ADAPTER_ID = "media_ffmpeg.v1"

    data class MediaResult(
        val bitstream: ByteArray,
        val sha256Hex: String,
        val durationMs: Long,
        val framesEncoded: Int,
        val metadata: Map<String, Any>
    )

    fun parseResolution(params: MediaFfmpegParams): Pair<Int, Int> {
        val res = params.resolution?.lowercase(Locale.US)
        return when (res) {
            "1080p" -> 1920 to 1080
            "720p" -> 1280 to 720
            "480p" -> 854 to 480
            else -> params.width.coerceIn(64, 3840) to params.height.coerceIn(64, 2160)
        }
    }

    suspend fun execute(
        params: MediaFfmpegParams,
        backend: MediaCodecBackend,
        onProgress: suspend (Float) -> Unit
    ): MediaResult = withContext(Dispatchers.Default) {
        val tStart = System.currentTimeMillis()
        onProgress(0.15f)

        val (w, h) = parseResolution(params)
        val count = if (params.endFrame != null && params.endFrame >= params.startFrame) {
            (params.endFrame - params.startFrame + 1)
        } else {
            params.frameCount
        }.coerceIn(1, 600)

        val safeCodec = params.codec?.takeIf { it.isNotBlank() } ?: "h264"
        val encoded = backend.encodeFrames(
            width = w,
            height = h,
            frameCount = count,
            startFrame = params.startFrame,
            codec = safeCodec
        )
        onProgress(0.9f)

        val shaHex = MessageDigest.getInstance("SHA-256")
            .digest(encoded.bitstream)
            .joinToString("") { "%02x".format(Locale.US, it) }

        onProgress(1.0f)
        val durationMs = System.currentTimeMillis() - tStart
        val metadata = mapOf(
            "encoded_bytes" to encoded.bitstream.size.toLong(),
            "codec" to encoded.codec,
            "frames_encoded" to encoded.framesEncoded,
            "container_format" to encoded.containerFormat,
            "bitstream_sha256" to shaHex
        )

        MediaResult(
            bitstream = encoded.bitstream,
            sha256Hex = shaHex,
            durationMs = durationMs,
            framesEncoded = encoded.framesEncoded,
            metadata = metadata
        )
    }
}
