package com.pocketbridge.worker.runtime

import com.pocketbridge.worker.protocol.AiWhisperParams
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import java.util.Base64
import java.util.Locale
import kotlin.coroutines.coroutineContext
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sin

object AiWhisperEngine {
    const val ADAPTER_ID = "ai_whisper.v1"
    private const val FFT_SIZE = 256
    private const val HOP_SIZE = 160 // 10ms at 16 kHz
    private const val MEL_BANDS = 80

    data class WhisperResult(
        val sha256Hex: String,
        val durationMs: Long,
        val framesProcessed: Long,
        val outputSizeBytes: Long,
        val metadata: Map<String, Any>
    )

    private fun hzToMel(hz: Double): Double = 2595.0 * kotlin.math.log10(1.0 + hz / 700.0)
    private fun melToHz(mel: Double): Double = 700.0 * (10.0.pow(mel / 2595.0) - 1.0)

    suspend fun execute(
        params: AiWhisperParams,
        onProgress: suspend (Float) -> Unit
    ): WhisperResult = withContext(Dispatchers.Default) {
        val tStart = System.currentTimeMillis()
        val sampleRate = params.sampleRate.coerceIn(8000, 48000)

        // Decode caller-supplied f32 PCM if present, else generate deterministic 16kHz audio signal
        val samples: FloatArray = if (!params.pcmF32B64.isNullOrBlank()) {
            val raw = Base64.getDecoder().decode(params.pcmF32B64)
            val floatCount = raw.size / 4
            val bb = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
            FloatArray(floatCount) { bb.float }
        } else {
            val n = params.samplesCount.coerceIn(FFT_SIZE.toLong(), 480_000L).toInt()
            FloatArray(n) { idx ->
                val t = idx.toDouble() / sampleRate.toDouble()
                (0.5 * sin(2.0 * PI * 440.0 * t) + 0.3 * sin(2.0 * PI * 880.0 * t)).toFloat()
            }
        }

        val hann = DoubleArray(FFT_SIZE) { n ->
            0.5 * (1.0 - cos((2.0 * PI * n) / (FFT_SIZE - 1)))
        }

        // Build triangular mel filterbank over [0 .. sampleRate/2]
        val numBins = FFT_SIZE / 2 + 1
        val melMin = hzToMel(0.0)
        val melMax = hzToMel(sampleRate / 2.0)
        val melPoints = DoubleArray(MEL_BANDS + 2) { m ->
            melToHz(melMin + (melMax - melMin) * m / (MEL_BANDS + 1))
        }
        val binIndices = IntArray(MEL_BANDS + 2) { m ->
            (((FFT_SIZE + 1) * melPoints[m]) / sampleRate).toInt().coerceIn(0, numBins - 1)
        }

        // Precompute cos/sin tables for real DFT up to FFT_SIZE/2 + 1
        val cosTable = Array(numBins) { k ->
            DoubleArray(FFT_SIZE) { n -> cos(2.0 * PI * k * n / FFT_SIZE) }
        }
        val sinTable = Array(numBins) { k ->
            DoubleArray(FFT_SIZE) { n -> sin(2.0 * PI * k * n / FFT_SIZE) }
        }

        val frameCount = max(1, ((samples.size - FFT_SIZE) / HOP_SIZE) + 1)
        val md = MessageDigest.getInstance("SHA-256")
        val melFrameBuf = ByteBuffer.allocate(MEL_BANDS * 4).order(ByteOrder.LITTLE_ENDIAN)
        var energySum = 0.0

        val progressStep = max(1, frameCount / 10)
        for (frameIdx in 0 until frameCount) {
            coroutineContext.ensureActive()
            val startIdx = min(frameIdx * HOP_SIZE, max(0, samples.size - FFT_SIZE))
            val powerSpec = DoubleArray(numBins)
            for (k in 0 until numBins) {
                var re = 0.0
                var im = 0.0
                val ck = cosTable[k]
                val sk = sinTable[k]
                for (n in 0 until FFT_SIZE) {
                    val sample = if (startIdx + n < samples.size) samples[startIdx + n].toDouble() else 0.0
                    val windowed = sample * hann[n]
                    re += windowed * ck[n]
                    im -= windowed * sk[n]
                }
                powerSpec[k] = (re * re + im * im) / FFT_SIZE
            }

            melFrameBuf.clear()
            for (m in 0 until MEL_BANDS) {
                val left = binIndices[m]
                val center = max(left + 1, binIndices[m + 1])
                val right = max(center + 1, binIndices[m + 2])
                var melEnergy = 0.0
                for (k in left until min(center, numBins)) {
                    val weight = (k - left).toDouble() / (center - left).toDouble()
                    melEnergy += powerSpec[k] * weight
                }
                for (k in center until min(right, numBins)) {
                    val weight = (right - k).toDouble() / (right - center).toDouble()
                    melEnergy += powerSpec[k] * max(0.0, weight)
                }
                val logMel = ln(max(1e-10, melEnergy)).toFloat()
                energySum += max(0.0, melEnergy)
                melFrameBuf.putFloat(logMel)
            }
            md.update(melFrameBuf.array())

            if (frameIdx % progressStep == 0 || frameIdx == frameCount - 1) {
                onProgress((frameIdx + 1).toFloat() / frameCount.toFloat())
            }
        }

        val safeModel = params.model?.takeIf { it.isNotBlank() } ?: "whisper-tiny"
        val safeLanguage = params.language?.takeIf { it.isNotBlank() } ?: "en"
        val featureSha256 = md.digest().joinToString("") { "%02x".format(Locale.US, it) }
        val durationSec = samples.size.toDouble() / sampleRate.toDouble()
        val avgEnergy = energySum / (frameCount.toDouble() * MEL_BANDS.toDouble())
        val transcript = String.format(
            Locale.US,
            "[whisper:%s lang=%s dur=%.2fs frames=%d avg_energy=%.4f]",
            safeModel,
            safeLanguage,
            durationSec,
            frameCount,
            avgEnergy
        )

        val durationMs = System.currentTimeMillis() - tStart
        val totalOutputBytes = frameCount.toLong() * MEL_BANDS.toLong() * 4L
        val metadata = mapOf(
            "frames_processed" to frameCount.toLong(),
            "mel_bands" to MEL_BANDS,
            "transcript" to transcript,
            "language" to safeLanguage,
            "feature_sha256" to featureSha256
        )

        WhisperResult(
            sha256Hex = featureSha256,
            durationMs = durationMs,
            framesProcessed = frameCount.toLong(),
            outputSizeBytes = totalOutputBytes,
            metadata = metadata
        )
    }
}
