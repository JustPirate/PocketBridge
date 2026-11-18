package com.pocketbridge.worker.plugin

import android.content.Context
import com.google.gson.Gson
import java.io.File

/**
 * Metadata manifest for a downloaded plugin on Android.
 */
data class MobilePluginManifest(
    val id: String = "",
    val name: String = "",
    val version: String = "",
    val description: String = "",
    val kind: String = "Native",
    val adapter_id: String = ""
)

/**
 * Manages mobile plugin directory, manifest discovery, and execution gating.
 */
class WorkerPluginManager(private val context: Context? = null) {
    private val gson = Gson()

    companion object {
        val BUILT_IN_ADAPTERS = setOf(
            "chunk_transform.v1",
            "image_batch.v1",
            "data_analytics.v1"
        )

        fun isBuiltInAdapter(adapterId: String): Boolean {
            return adapterId in BUILT_IN_ADAPTERS
        }
    }

    /**
     * Local storage directory for downloaded plugins:
     * Priority: App private storage, fallback to app external files dir.
     */
    fun getPluginsDir(): File {
        val baseDir = context?.filesDir ?: File(System.getProperty("java.io.tmpdir"), "pocketbridge_plugins")
        val dir = File(baseDir, "plugins")
        if (!dir.exists()) {
            dir.mkdirs()
        }
        return dir
    }

    fun getPluginSearchDirs(): List<File> {
        val list = mutableListOf<File>()
        list.add(getPluginsDir())
        context?.getExternalFilesDir(null)?.let {
            list.add(File(it, "plugins"))
        }
        list.add(File("/data/local/tmp/pocketbridge/plugins"))
        return list
    }

    /**
     * Check if a plugin adapter is installed and ready.
     * Standard built-in engines (chunk_transform.v1, image_batch.v1, data_analytics.v1)
     * are always accepted.
     */
    fun isPluginInstalled(adapterId: String): Boolean {
        if (isBuiltInAdapter(adapterId)) return true

        for (dir in getPluginSearchDirs()) {
            if (!dir.exists()) continue
            val subdirs = dir.listFiles { f -> f.isDirectory } ?: continue
            for (sub in subdirs) {
                val manifestFile = File(sub, "manifest.json")
                if (manifestFile.exists()) {
                    try {
                        val manifest = gson.fromJson(manifestFile.readText(), MobilePluginManifest::class.java)
                        if (manifest.id == adapterId || manifest.adapter_id == adapterId) {
                            return true
                        }
                    } catch (_: Exception) {}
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
            val subdirs = dir.listFiles { f -> f.isDirectory } ?: continue
            for (sub in subdirs) {
                val manifestFile = File(sub, "manifest.json")
                if (manifestFile.exists()) {
                    try {
                        val manifest = gson.fromJson(manifestFile.readText(), MobilePluginManifest::class.java)
                        if (seen.add(manifest.id)) {
                            list.add(manifest)
                        }
                    } catch (_: Exception) {}
                }
            }
        }
        return list
    }
}
