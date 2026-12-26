package com.pocketbridge.worker.plugin

import android.content.Context
import com.google.gson.Gson
import com.pocketbridge.worker.protocol.PluginSyncAckPayload
import com.pocketbridge.worker.protocol.PluginSyncBeginPayload
import com.pocketbridge.worker.protocol.PluginSyncChunkPayload
import com.pocketbridge.worker.protocol.PluginSyncCompletePayload
import java.io.File
import java.io.FileOutputStream
import java.security.MessageDigest
import java.util.Base64
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Metadata manifest for a downloaded plugin on Android.
 */
data class MobilePluginManifest(
    val id: String = "",
    val name: String = "",
    val version: String = "",
    val description: String = "",
    val kind: String = "Native",
    val adapter_id: String = "",
    val sha256: String? = null,
    val size_bytes: Long = 0L
)

/**
 * Manages mobile plugin directory, manifest discovery, execution gating,
 * and authenticated in-band plugin synchronization with staging + SHA-256 verification.
 */
class WorkerPluginManager(
    private val context: Context? = null,
    private val overrideBaseDir: File? = null
) {
    private val gson = Gson()

    private class StagingSession(
        val pluginId: String,
        val expectedSize: Long,
        val expectedSha256: String,
        val stagingDir: File,
        val outputStream: FileOutputStream,
        val digest: MessageDigest,
        var bytesWritten: Long = 0L
    )

    private val activeStagings = ConcurrentHashMap<String, StagingSession>()

    companion object {
        private val VALID_ID_REGEX = Regex("^[a-zA-Z0-9_-]{1,64}$")
        private const val MAX_PLUGIN_BYTES = 256L * 1024L * 1024L

        val BUILT_IN_ADAPTERS = setOf(
            "chunk_transform.v1",
            "image_batch.v1",
            "data_analytics.v1"
        )

        fun isBuiltInAdapter(adapterId: String): Boolean {
            return adapterId in BUILT_IN_ADAPTERS
        }

        fun validatePluginId(id: String) {
            if (!VALID_ID_REGEX.matches(id)) {
                throw IllegalArgumentException(
                    "Invalid plugin id '$id': must match [a-zA-Z0-9_-]{1,64}"
                )
            }
        }
    }

    /**
     * Local storage directory for downloaded plugins:
     * Priority: overrideBaseDir (tests) -> context.filesDir -> java.io.tmpdir.
     */
    fun getPluginsDir(): File {
        val baseDir = overrideBaseDir
            ?: context?.filesDir
            ?: File(System.getProperty("java.io.tmpdir"), "pocketbridge_plugins")
        val dir = File(baseDir, "plugins")
        if (!dir.exists()) {
            dir.mkdirs()
        }
        return dir
    }

    fun getPluginSearchDirs(): List<File> {
        val list = mutableListOf<File>()
        list.add(getPluginsDir())
        if (overrideBaseDir == null) {
            context?.getExternalFilesDir(null)?.let {
                list.add(File(it, "plugins"))
            }
            list.add(File("/data/local/tmp/pocketbridge/plugins"))
        }
        return list
    }

    fun getPluginDir(pluginId: String): File {
        validatePluginId(pluginId)
        return File(getPluginsDir(), pluginId)
    }

    fun getPluginPayloadFile(idOrAdapter: String): File? {
        for (dir in getPluginSearchDirs()) {
            if (!dir.exists()) continue
            val subdirs = dir.listFiles { f -> f.isDirectory && !f.name.startsWith(".") } ?: continue
            for (sub in subdirs) {
                val manifestFile = File(sub, "manifest.json")
                if (!manifestFile.exists()) continue
                try {
                    val manifest = gson.fromJson(manifestFile.readText(), MobilePluginManifest::class.java)
                    if (manifest != null && (manifest.id == idOrAdapter || manifest.adapter_id == idOrAdapter)) {
                        val payload = File(sub, "payload.bin")
                        if (payload.exists()) return payload
                    }
                } catch (_: Exception) {
                }
            }
        }
        return null
    }

    /**
     * Check if a plugin adapter is installed and ready.
     */
    fun isPluginInstalled(adapterId: String): Boolean {
        if (isBuiltInAdapter(adapterId)) return true

        for (dir in getPluginSearchDirs()) {
            if (!dir.exists()) continue
            val subdirs = dir.listFiles { f -> f.isDirectory && !f.name.startsWith(".") } ?: continue
            for (sub in subdirs) {
                val manifestFile = File(sub, "manifest.json")
                if (manifestFile.exists()) {
                    try {
                        val manifest = gson.fromJson(manifestFile.readText(), MobilePluginManifest::class.java)
                        if (manifest != null && (manifest.id == adapterId || manifest.adapter_id == adapterId)) {
                            return true
                        }
                    } catch (_: Exception) {
                    }
                }
            }
        }
        return false
    }

    /**
     * List all installed plugin manifests found on the phone.
     */
    fun listInstalledPlugins(): List<MobilePluginManifest> {
        val list = mutableListOf<MobilePluginManifest>()
        val seen = mutableSetOf<String>()
        for (dir in getPluginSearchDirs()) {
            if (!dir.exists()) continue
            val subdirs = dir.listFiles { f -> f.isDirectory && !f.name.startsWith(".") } ?: continue
            for (sub in subdirs) {
                val manifestFile = File(sub, "manifest.json")
                if (manifestFile.exists()) {
                    try {
                        val manifest = gson.fromJson(manifestFile.readText(), MobilePluginManifest::class.java)
                        if (manifest != null && manifest.id.isNotBlank() && seen.add(manifest.id)) {
                            list.add(manifest)
                        }
                    } catch (_: Exception) {
                    }
                }
            }
        }
        return list
    }

    @Synchronized
    fun beginSync(begin: PluginSyncBeginPayload): PluginSyncAckPayload {
        return try {
            validatePluginId(begin.pluginId)
            if (begin.payloadSizeBytes < 0 || begin.payloadSizeBytes > MAX_PLUGIN_BYTES) {
                throw IllegalArgumentException("Invalid payload_size_bytes: ${begin.payloadSizeBytes}")
            }

            // Close any leftover staging session for this plugin
            activeStagings.remove(begin.pluginId)?.let { old ->
                try { old.outputStream.close() } catch (_: Exception) {}
                old.stagingDir.deleteRecursively()
            }

            val stagingRoot = File(getPluginsDir(), ".staging")
            val stagingDir = File(stagingRoot, begin.pluginId)
            if (stagingDir.exists()) {
                stagingDir.deleteRecursively()
            }
            if (!stagingDir.mkdirs()) {
                throw IllegalStateException("Failed to create staging directory: ${stagingDir.absolutePath}")
            }

            val manifestText = if (begin.manifestJson.isNotBlank()) {
                val parsed = gson.fromJson(begin.manifestJson, MobilePluginManifest::class.java)
                    ?: throw IllegalArgumentException("Invalid manifest_json")
                if (parsed.id.isNotBlank() && parsed.id != begin.pluginId) {
                    throw IllegalArgumentException("Manifest id '${parsed.id}' does not match plugin_id '${begin.pluginId}'")
                }
                begin.manifestJson
            } else {
                gson.toJson(
                    MobilePluginManifest(
                        id = begin.pluginId,
                        name = begin.name.ifBlank { begin.pluginId },
                        version = begin.version,
                        description = begin.description,
                        kind = begin.kind,
                        adapter_id = begin.adapterId.ifBlank { begin.pluginId },
                        sha256 = begin.payloadSha256.ifBlank { null },
                        size_bytes = begin.payloadSizeBytes
                    )
                )
            }

            File(stagingDir, "manifest.json").writeText(manifestText, Charsets.UTF_8)

            val payloadFile = File(stagingDir, "payload.bin")
            val fos = FileOutputStream(payloadFile)
            activeStagings[begin.pluginId] = StagingSession(
                pluginId = begin.pluginId,
                expectedSize = begin.payloadSizeBytes,
                expectedSha256 = begin.payloadSha256,
                stagingDir = stagingDir,
                outputStream = fos,
                digest = MessageDigest.getInstance("SHA-256"),
                bytesWritten = 0L
            )

            PluginSyncAckPayload(pluginId = begin.pluginId, success = true)
        } catch (e: Exception) {
            PluginSyncAckPayload(
                pluginId = begin.pluginId,
                success = false,
                error = e.message ?: "Failed to begin plugin sync"
            )
        }
    }

    @Synchronized
    fun appendSyncChunk(chunk: PluginSyncChunkPayload): PluginSyncAckPayload? {
        return try {
            validatePluginId(chunk.pluginId)
            val session = activeStagings[chunk.pluginId]
                ?: throw IllegalStateException("No active sync session for plugin '${chunk.pluginId}'")

            if (chunk.offset != session.bytesWritten) {
                throw IllegalStateException(
                    "Offset mismatch for plugin '${chunk.pluginId}': expected ${session.bytesWritten}, got ${chunk.offset}"
                )
            }

            val bytes = Base64.getDecoder().decode(chunk.dataBase64)
            if (session.bytesWritten + bytes.size > session.expectedSize) {
                throw IllegalArgumentException(
                    "Chunk exceeds declared payload_size_bytes (${session.expectedSize})"
                )
            }

            session.outputStream.write(bytes)
            session.digest.update(bytes)
            session.bytesWritten += bytes.size
            null // No error; ack is emitted on COMPLETE (or caller checks error)
        } catch (e: Exception) {
            abortStaging(chunk.pluginId)
            PluginSyncAckPayload(
                pluginId = chunk.pluginId,
                success = false,
                error = e.message ?: "Failed to write plugin chunk"
            )
        }
    }

    @Synchronized
    fun completeSync(complete: PluginSyncCompletePayload): PluginSyncAckPayload {
        return try {
            validatePluginId(complete.pluginId)
            val session = activeStagings.remove(complete.pluginId)
                ?: throw IllegalStateException("No active sync session for plugin '${complete.pluginId}'")

            try {
                session.outputStream.flush()
                session.outputStream.close()
            } catch (_: Exception) {
            }

            if (session.bytesWritten != session.expectedSize) {
                session.stagingDir.deleteRecursively()
                throw IllegalStateException(
                    "Incomplete payload for '${complete.pluginId}': wrote ${session.bytesWritten} of ${session.expectedSize} bytes"
                )
            }

            val actualSha = session.digest.digest().joinToString("") { "%02x".format(Locale.US, it) }
            val expectedSha = complete.payloadSha256.ifBlank { session.expectedSha256 }
            if (expectedSha.isNotBlank() && !actualSha.equals(expectedSha, ignoreCase = true)) {
                session.stagingDir.deleteRecursively()
                throw SecurityException(
                    "SHA-256 verification failed for plugin '${complete.pluginId}': expected $expectedSha, got $actualSha"
                )
            }

            val targetDir = File(getPluginsDir(), complete.pluginId)
            val backupDir = File(getPluginsDir(), ".backup_${complete.pluginId}")
            if (backupDir.exists()) backupDir.deleteRecursively()

            if (targetDir.exists()) {
                if (!targetDir.renameTo(backupDir)) {
                    targetDir.deleteRecursively()
                }
            }

            if (!session.stagingDir.renameTo(targetDir)) {
                // Fallback copy & delete
                session.stagingDir.copyRecursively(targetDir, overwrite = true)
                session.stagingDir.deleteRecursively()
            }
            if (backupDir.exists()) {
                backupDir.deleteRecursively()
            }

            PluginSyncAckPayload(pluginId = complete.pluginId, success = true)
        } catch (e: Exception) {
            abortStaging(complete.pluginId)
            PluginSyncAckPayload(
                pluginId = complete.pluginId,
                success = false,
                error = e.message ?: "Failed to finalize plugin sync"
            )
        }
    }

    @Synchronized
    fun removePlugin(pluginId: String): PluginSyncAckPayload {
        return try {
            validatePluginId(pluginId)
            abortStaging(pluginId)
            val targetDir = File(getPluginsDir(), pluginId)
            if (targetDir.exists()) {
                targetDir.deleteRecursively()
            }
            PluginSyncAckPayload(pluginId = pluginId, success = true)
        } catch (e: Exception) {
            PluginSyncAckPayload(
                pluginId = pluginId,
                success = false,
                error = e.message ?: "Failed to remove plugin"
            )
        }
    }

    @Synchronized
    fun abortStaging(pluginId: String) {
        activeStagings.remove(pluginId)?.let { session ->
            try { session.outputStream.close() } catch (_: Exception) {}
            session.stagingDir.deleteRecursively()
        }
    }
}
