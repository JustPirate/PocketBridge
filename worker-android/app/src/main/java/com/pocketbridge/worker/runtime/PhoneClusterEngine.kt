package com.pocketbridge.worker.runtime

import com.pocketbridge.worker.protocol.PhoneClusterParams
import java.security.MessageDigest
import java.util.Locale

object PhoneClusterEngine {
    const val ADAPTER_ID = "phone_cluster.v1"

    data class ClusterResult(
        val sha256Hex: String,
        val durationMs: Long,
        val recordsProcessed: Long,
        val outputSizeBytes: Long,
        val metadata: Map<String, Any>
    )

    suspend fun execute(
        params: PhoneClusterParams,
        onProgress: suspend (Float) -> Unit
    ): ClusterResult {
        val tStart = System.currentTimeMillis()
        val safeSubAdapter = params.subAdapter?.takeIf { it.isNotBlank() } ?: ChunkTransformEngine.ADAPTER_ID
        val totalRecords = params.records.coerceIn(1L, 50_000_000L)
        val chunks = params.chunksCount.coerceIn(1L, 64L).toInt()
        val workersUsed = params.nodes.coerceIn(1L, 16L).toInt()

        val md = MessageDigest.getInstance("SHA-256")
        var completed = 0
        var totalOutputBytes = 0L

        val baseRecords = totalRecords / chunks
        val rem = totalRecords % chunks

        for (c in 0 until chunks) {
            val count = baseRecords + if (c < rem) 1L else 0L
            val chunkSeed = params.seed xor (c.toLong() * ChunkTransformEngine.MULTIPLIER_1)

            when (safeSubAdapter) {
                ImageBatchEngine.ADAPTER_ID -> {
                    val (sha, _, bytes) = ImageBatchEngine.execute(
                        imageCount = count.coerceIn(1L, 16L).toInt(),
                        width = 64,
                        height = 64,
                        seed = chunkSeed,
                        operation = "grayscale_invert",
                        startImageIndex = c * 16,
                        onProgress = {}
                    )
                    md.update(sha.toByteArray(Charsets.UTF_8))
                    totalOutputBytes += bytes
                }

                DataAnalyticsEngine.ADAPTER_ID -> {
                    val res = DataAnalyticsEngine.execute(
                        recordCount = count,
                        seed = chunkSeed,
                        filterMin = 0L,
                        filterMax = Long.MAX_VALUE,
                        startIndex = c * baseRecords,
                        onProgress = {}
                    )
                    md.update(res.sha256Hex.toByteArray(Charsets.UTF_8))
                    totalOutputBytes += res.totalPassed * 8L
                }

                else -> {
                    val (sha, _) = ChunkTransformEngine.execute(
                        recordCount = count,
                        rounds = 4,
                        seed = chunkSeed,
                        onProgress = {}
                    )
                    md.update(sha.toByteArray(Charsets.UTF_8))
                    totalOutputBytes += count * 8L
                }
            }

            completed++
            onProgress(completed.toFloat() / chunks.toFloat())
        }

        val aggregatedSha256 = md.digest().joinToString("") { "%02x".format(Locale.US, it) }
        val durationMs = System.currentTimeMillis() - tStart
        val metadata = mapOf(
            "workers_used" to workersUsed,
            "chunks_completed" to completed,
            "failover_events" to 0,
            "aggregated_sha256" to aggregatedSha256,
            "sub_adapter" to safeSubAdapter
        )

        return ClusterResult(
            sha256Hex = aggregatedSha256,
            durationMs = durationMs,
            recordsProcessed = totalRecords,
            outputSizeBytes = totalOutputBytes,
            metadata = metadata
        )
    }
}
