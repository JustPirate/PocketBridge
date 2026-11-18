package com.pocketbridge.worker.plugin

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import com.google.gson.JsonObject
import com.pocketbridge.worker.protocol.DataAnalyticsParams
import com.pocketbridge.worker.protocol.Envelope
import com.pocketbridge.worker.protocol.FrameCodec
import com.pocketbridge.worker.protocol.MessageKind
import com.pocketbridge.worker.protocol.ResultManifestPayload
import com.pocketbridge.worker.runtime.ChunkTransformEngine
import com.pocketbridge.worker.runtime.DataAnalyticsEngine
import com.pocketbridge.worker.runtime.ImageBatchEngine
import kotlinx.coroutines.runBlocking
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.util.UUID

class BuiltInAdapterAndManifestTest {

    private val gson = Gson()

    @Test
    fun testBuiltInAdaptersRegistryContainsAllStandardEngines() {
        assertThat(WorkerPluginManager.BUILT_IN_ADAPTERS).containsExactly(
            "chunk_transform.v1",
            "image_batch.v1",
            "data_analytics.v1"
        )

        assertThat(WorkerPluginManager.isBuiltInAdapter(ChunkTransformEngine.ADAPTER_ID)).isTrue()
        assertThat(WorkerPluginManager.isBuiltInAdapter(ImageBatchEngine.ADAPTER_ID)).isTrue()
        assertThat(WorkerPluginManager.isBuiltInAdapter(DataAnalyticsEngine.ADAPTER_ID)).isTrue()

        // Negative check
        assertThat(WorkerPluginManager.isBuiltInAdapter("custom_plugin.v1")).isFalse()
        assertThat(WorkerPluginManager.isBuiltInAdapter("whisper_audio.v1")).isFalse()
        assertThat(WorkerPluginManager.isBuiltInAdapter("")).isFalse()
    }

    @Test
    fun testPluginManagerRecognizesBuiltInAdaptersWithoutExternalFiles() {
        val pluginManager = WorkerPluginManager()

        assertThat(pluginManager.isPluginInstalled(ChunkTransformEngine.ADAPTER_ID)).isTrue()
        assertThat(pluginManager.isPluginInstalled(ImageBatchEngine.ADAPTER_ID)).isTrue()
        assertThat(pluginManager.isPluginInstalled(DataAnalyticsEngine.ADAPTER_ID)).isTrue()

        // Uninstalled / non-existent plugin returns false
        assertThat(pluginManager.isPluginInstalled("non_existent_adapter_xyz")).isFalse()
    }

    @Test
    fun testDataAnalyticsResultManifestReportingHarmonization() {
        val jobId = UUID.randomUUID().toString()
        val recordCount = 50_000L
        val passedCount = 12_345L
        val xorAccum = 0x7BCDEF1234567890L
        val sha256Hex = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"

        val metadataJson = gson.toJsonTree(mapOf(
            "record_count" to recordCount,
            "records_passed" to passedCount,
            "total_passed" to passedCount,
            "xor_accum" to "0x%016X".format(xorAccum)
        ))

        val manifest = ResultManifestPayload(
            jobId = jobId,
            adapterId = DataAnalyticsEngine.ADAPTER_ID,
            status = "succeeded",
            outputSizeBytes = passedCount * 8,
            outputSha256 = sha256Hex,
            computeDurationMs = 45L,
            recordsProcessed = recordCount,
            metadata = metadataJson
        )

        // Verify recordsProcessed matches input record count (matching host and mock workers)
        assertThat(manifest.recordsProcessed).isEqualTo(recordCount)
        assertThat(manifest.outputSizeBytes).isEqualTo(passedCount * 8)

        // Verify metadata preserves totalPassed
        val metaObj = manifest.metadata as JsonObject
        assertThat(metaObj.get("record_count").asLong).isEqualTo(recordCount)
        assertThat(metaObj.get("records_passed").asLong).isEqualTo(passedCount)
        assertThat(metaObj.get("total_passed").asLong).isEqualTo(passedCount)
        assertThat(metaObj.get("xor_accum").asString).isEqualTo("0x7BCDEF1234567890")

        // Verify JSON wire serialization roundtrip
        val json = gson.toJson(manifest)
        val deserialized = gson.fromJson(json, ResultManifestPayload::class.java)

        assertThat(deserialized.jobId).isEqualTo(jobId)
        assertThat(deserialized.adapterId).isEqualTo(DataAnalyticsEngine.ADAPTER_ID)
        assertThat(deserialized.recordsProcessed).isEqualTo(recordCount)
        assertThat(deserialized.outputSizeBytes).isEqualTo(passedCount * 8)

        val deserializedMeta = deserialized.metadata as JsonObject
        assertThat(deserializedMeta.get("total_passed").asLong).isEqualTo(passedCount)
        assertThat(deserializedMeta.get("records_passed").asLong).isEqualTo(passedCount)
    }

    @Test
    fun testDataAnalyticsExecutionWithHarmonizedManifest() = runBlocking {
        val params = DataAnalyticsParams(
            recordCount = 2000L,
            seed = 0x12345678L,
            filterMin = 0L,
            filterMax = 500_000_000L,
            startIndex = 0L
        )

        val result = DataAnalyticsEngine.execute(
            recordCount = params.recordCount,
            seed = params.seed,
            filterMin = params.filterMin,
            filterMax = params.filterMax,
            startIndex = params.startIndex,
            onProgress = {}
        )

        assertThat(result.totalPassed).isAtLeast(0L)
        assertThat(result.totalPassed).isAtMost(params.recordCount)

        val metadataJson = gson.toJsonTree(mapOf(
            "record_count" to params.recordCount,
            "records_passed" to result.totalPassed,
            "total_passed" to result.totalPassed,
            "xor_accum" to "0x%016X".format(result.xorAccum)
        ))

        val manifest = ResultManifestPayload(
            jobId = "test-job-analytics-1",
            adapterId = DataAnalyticsEngine.ADAPTER_ID,
            status = "succeeded",
            outputSizeBytes = result.totalPassed * 8,
            outputSha256 = result.sha256Hex,
            computeDurationMs = result.durationMs,
            recordsProcessed = params.recordCount,
            metadata = metadataJson
        )

        // Must report scanned input count
        assertThat(manifest.recordsProcessed).isEqualTo(2000L)
        // Must retain totalPassed in metadata
        val meta = manifest.metadata as JsonObject
        assertThat(meta.get("total_passed").asLong).isEqualTo(result.totalPassed)
    }

    @Test
    fun testEnvelopeFramingRoundTripForResultManifest() {
        val jobId = "job-manifest-framing-test"
        val metadataJson = gson.toJsonTree(mapOf(
            "record_count" to 10000L,
            "records_passed" to 4200L,
            "total_passed" to 4200L,
            "xor_accum" to "0x1234567890ABCDEF"
        ))
        val manifest = ResultManifestPayload(
            jobId = jobId,
            adapterId = DataAnalyticsEngine.ADAPTER_ID,
            status = "succeeded",
            outputSizeBytes = 4200L * 8,
            outputSha256 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            computeDurationMs = 12L,
            recordsProcessed = 10000L,
            metadata = metadataJson
        )

        val envelope = Envelope(
            kind = MessageKind.RESULT_MANIFEST,
            payload = gson.toJsonTree(manifest)
        )

        val bout = ByteArrayOutputStream()
        val dataOut = DataOutputStream(bout)
        FrameCodec.writeEnvelope(dataOut, envelope, gson)

        val bin = ByteArrayInputStream(bout.toByteArray())
        val dataIn = DataInputStream(bin)
        val decodedEnvelope = FrameCodec.readEnvelope(dataIn, gson)

        assertThat(decodedEnvelope.kind).isEqualTo(MessageKind.RESULT_MANIFEST)
        val decodedManifest = gson.fromJson(decodedEnvelope.payload, ResultManifestPayload::class.java)

        assertThat(decodedManifest.jobId).isEqualTo(jobId)
        assertThat(decodedManifest.adapterId).isEqualTo(DataAnalyticsEngine.ADAPTER_ID)
        assertThat(decodedManifest.recordsProcessed).isEqualTo(10000L)
        assertThat(decodedManifest.outputSizeBytes).isEqualTo(4200L * 8)

        val decodedMeta = decodedManifest.metadata as JsonObject
        assertThat(decodedMeta.get("total_passed").asLong).isEqualTo(4200L)
        assertThat(decodedMeta.get("records_passed").asLong).isEqualTo(4200L)
        assertThat(decodedMeta.get("record_count").asLong).isEqualTo(10000L)
        assertThat(decodedMeta.get("xor_accum").asString).isEqualTo("0x1234567890ABCDEF")
    }
}
