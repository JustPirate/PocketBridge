package com.pocketbridge.worker.plugin

import com.google.common.truth.Truth.assertThat
import com.pocketbridge.worker.protocol.PluginSyncBeginPayload
import com.pocketbridge.worker.protocol.PluginSyncChunkPayload
import com.pocketbridge.worker.protocol.PluginSyncCompletePayload
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.security.MessageDigest
import java.util.Base64
import java.util.Locale

class WorkerPluginManagerSyncTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    private fun sha256Hex(bytes: ByteArray): String {
        return MessageDigest.getInstance("SHA-256")
            .digest(bytes)
            .joinToString("") { "%02x".format(Locale.US, it) }
    }

    @Test
    fun testPluginIdValidationRejectsPathTraversal() {
        val invalidIds = listOf(
            "",
            "../evil",
            "foo/bar",
            "foo\\bar",
            "..",
            ".",
            "plugin with spaces",
            "a".repeat(65)
        )
        for (bad in invalidIds) {
            assertThrows(IllegalArgumentException::class.java) {
                WorkerPluginManager.validatePluginId(bad)
            }
        }

        // Valid IDs
        WorkerPluginManager.validatePluginId("ai-whisper")
        WorkerPluginManager.validatePluginId("phone_cluster_v1")
    }

    @Test
    fun testPluginSyncStagingSha256VerificationAndRemove() {
        val baseDir = tempFolder.newFolder("worker_files")
        val pm = WorkerPluginManager(overrideBaseDir = baseDir)

        val payload = ByteArray(100_000) { ((it * 13 + 5) % 256).toByte() }
        val expectedSha = sha256Hex(payload)
        val manifestJson = """
            {"id":"ai-whisper","name":"Whisper","version":"1.0.0","kind":"AiModel","adapter_id":"ai_whisper.v1"}
        """.trimIndent()

        val beginAck = pm.beginSync(
            PluginSyncBeginPayload(
                pluginId = "ai-whisper",
                adapterId = "ai_whisper.v1",
                version = "1.0.0",
                name = "Whisper",
                kind = "AiModel",
                manifestJson = manifestJson,
                payloadSizeBytes = payload.size.toLong(),
                payloadSha256 = expectedSha
            )
        )
        assertThat(beginAck.success).isTrue()

        val chunkSize = 32 * 1024
        var offset = 0
        var chunkIdx = 0
        while (offset < payload.size) {
            val end = minOf(offset + chunkSize, payload.size)
            val slice = payload.copyOfRange(offset, end)
            val chunkErr = pm.appendSyncChunk(
                PluginSyncChunkPayload(
                    pluginId = "ai-whisper",
                    offset = offset.toLong(),
                    chunkIndex = chunkIdx,
                    dataBase64 = Base64.getEncoder().encodeToString(slice)
                )
            )
            assertThat(chunkErr).isNull()
            offset = end
            chunkIdx++
        }

        val completeAck = pm.completeSync(
            PluginSyncCompletePayload(pluginId = "ai-whisper", payloadSha256 = expectedSha)
        )
        assertThat(completeAck.success).isTrue()
        assertThat(pm.isPluginInstalled("ai_whisper.v1")).isTrue()
        assertThat(pm.isPluginInstalled("ai-whisper")).isTrue()

        val installedPayload = pm.getPluginPayloadFile("ai_whisper.v1")
        assertThat(installedPayload).isNotNull()
        assertThat(installedPayload!!.readBytes()).isEqualTo(payload)

        // Staging dir should no longer hold ai-whisper
        assertThat(File(pm.getPluginsDir(), ".staging/ai-whisper").exists()).isFalse()

        // Remove plugin
        val removeAck = pm.removePlugin("ai-whisper")
        assertThat(removeAck.success).isTrue()
        assertThat(pm.isPluginInstalled("ai_whisper.v1")).isFalse()
    }

    @Test
    fun testPluginSyncRejectsSha256MismatchAndCleansStaging() {
        val baseDir = tempFolder.newFolder("worker_files_bad_sha")
        val pm = WorkerPluginManager(overrideBaseDir = baseDir)

        val payload = "corrupted-plugin-payload".toByteArray(Charsets.UTF_8)
        val wrongSha = "0".repeat(64)

        val beginAck = pm.beginSync(
            PluginSyncBeginPayload(
                pluginId = "browser-cdp",
                adapterId = "browser_cdp.v1",
                payloadSizeBytes = payload.size.toLong(),
                payloadSha256 = wrongSha
            )
        )
        assertThat(beginAck.success).isTrue()

        val chunkErr = pm.appendSyncChunk(
            PluginSyncChunkPayload(
                pluginId = "browser-cdp",
                offset = 0L,
                chunkIndex = 0,
                dataBase64 = Base64.getEncoder().encodeToString(payload)
            )
        )
        assertThat(chunkErr).isNull()

        val completeAck = pm.completeSync(
            PluginSyncCompletePayload(pluginId = "browser-cdp", payloadSha256 = wrongSha)
        )
        assertThat(completeAck.success).isFalse()
        assertThat(completeAck.error).contains("SHA-256")
        assertThat(pm.isPluginInstalled("browser_cdp.v1")).isFalse()
        assertThat(File(pm.getPluginsDir(), ".staging/browser-cdp").exists()).isFalse()
    }

    @Test
    fun testPluginSyncRejectsMismatchedOrBlankBeginCompleteSha256() {
        val baseDir = tempFolder.newFolder("worker_files_mismatch_blank_sha")
        val pm = WorkerPluginManager(overrideBaseDir = baseDir)
        val payload = "valid-payload-bytes".toByteArray(Charsets.UTF_8)
        val actualSha = sha256Hex(payload)
        val wrongSha = "f".repeat(64)

        fun runSync(pluginId: String, beginSha: String, completeSha: String) = run {
            val beginAck = pm.beginSync(
                PluginSyncBeginPayload(
                    pluginId = pluginId,
                    adapterId = "ai_whisper.v1",
                    payloadSizeBytes = payload.size.toLong(),
                    payloadSha256 = beginSha
                )
            )
            assertThat(beginAck.success).isTrue()
            val chunkErr = pm.appendSyncChunk(
                PluginSyncChunkPayload(
                    pluginId = pluginId,
                    offset = 0L,
                    chunkIndex = 0,
                    dataBase64 = Base64.getEncoder().encodeToString(payload)
                )
            )
            assertThat(chunkErr).isNull()
            pm.completeSync(PluginSyncCompletePayload(pluginId = pluginId, payloadSha256 = completeSha))
        }

        // Case 1: COMPLETE overrides BEGIN with actualSha while BEGIN declared wrongSha
        val mismatchAck = runSync("ai-whisper", wrongSha, actualSha)
        assertThat(mismatchAck.success).isFalse()
        assertThat(mismatchAck.error).contains("SHA-256")
        assertThat(pm.isPluginInstalled("ai_whisper.v1")).isFalse()
        assertThat(File(pm.getPluginsDir(), ".staging/ai-whisper").exists()).isFalse()

        // Case 2: Both BEGIN and COMPLETE SHA-256 are blank
        val bothBlankAck = runSync("ai-whisper", "", "")
        assertThat(bothBlankAck.success).isFalse()
        assertThat(bothBlankAck.error).contains("SHA-256")
        assertThat(pm.isPluginInstalled("ai_whisper.v1")).isFalse()
        assertThat(File(pm.getPluginsDir(), ".staging/ai-whisper").exists()).isFalse()

        // Case 3: BEGIN is valid, COMPLETE is blank
        val completeBlankAck = runSync("ai-whisper", actualSha, "")
        assertThat(completeBlankAck.success).isFalse()
        assertThat(completeBlankAck.error).contains("SHA-256")
        assertThat(pm.isPluginInstalled("ai_whisper.v1")).isFalse()
        assertThat(File(pm.getPluginsDir(), ".staging/ai-whisper").exists()).isFalse()
    }

    @Test
    fun testBeginSyncVerifiesManifestSha256AgainstPayloadSha256() {
        val baseDir = tempFolder.newFolder("worker_files_manifest_sha")
        val pm = WorkerPluginManager(overrideBaseDir = baseDir)
        val payload = "manifest-sha-check-payload".toByteArray(Charsets.UTF_8)
        val actualSha = sha256Hex(payload)
        val wrongSha = "e".repeat(64)

        val mismatchManifest = """
            {"id":"ai-whisper","name":"Whisper","version":"1.0.0","kind":"AiModel","adapter_id":"ai_whisper.v1","sha256":"$wrongSha"}
        """.trimIndent()
        val rejectAck = pm.beginSync(
            PluginSyncBeginPayload(
                pluginId = "ai-whisper",
                adapterId = "ai_whisper.v1",
                manifestJson = mismatchManifest,
                payloadSizeBytes = payload.size.toLong(),
                payloadSha256 = actualSha
            )
        )
        assertThat(rejectAck.success).isFalse()
        assertThat(rejectAck.error).contains("sha256")
        assertThat(File(pm.getPluginsDir(), ".staging/ai-whisper").exists()).isFalse()

        val matchManifestUpper = """
            {"id":"ai-whisper","name":"Whisper","version":"1.0.0","kind":"AiModel","adapter_id":"ai_whisper.v1","sha256":"${actualSha.uppercase(Locale.US)}"}
        """.trimIndent()
        val acceptAck = pm.beginSync(
            PluginSyncBeginPayload(
                pluginId = "ai-whisper",
                adapterId = "ai_whisper.v1",
                manifestJson = matchManifestUpper,
                payloadSizeBytes = payload.size.toLong(),
                payloadSha256 = actualSha.lowercase(Locale.US)
            )
        )
        assertThat(acceptAck.success).isTrue()
        pm.abortStaging("ai-whisper")
    }
}
