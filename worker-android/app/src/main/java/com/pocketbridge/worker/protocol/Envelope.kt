package com.pocketbridge.worker.protocol

import com.google.gson.JsonElement
import com.google.gson.annotations.SerializedName
import java.util.UUID

data class Envelope(
    @SerializedName("protocol_version")
    val protocolVersion: Int = 2,

    @SerializedName("message_id")
    val messageId: String = UUID.randomUUID().toString(),

    @SerializedName("session_id")
    val sessionId: String = "",

    @SerializedName("kind")
    val kind: String,

    @SerializedName("sent_at_unix_ms")
    val sentAtUnixMs: Long = System.currentTimeMillis(),

    @SerializedName("priority")
    val priority: Int? = null,

    @SerializedName("payload")
    val payload: JsonElement? = null
)

object MessageKind {
    const val HELLO = "HELLO"
    const val AUTH_CHALLENGE = "AUTH_CHALLENGE"
    const val AUTH_PROOF = "AUTH_PROOF"
    const val AUTH_RESULT = "AUTH_RESULT"
    const val CAPABILITIES = "CAPABILITIES"
    const val HEARTBEAT = "HEARTBEAT"
    const val BENCHMARK_ECHO = "BENCHMARK_ECHO"
    const val BENCHMARK_ECHO_REPLY = "BENCHMARK_ECHO_REPLY"
    const val GOODBYE = "GOODBYE"

    // Job Lifecycle Kinds
    const val SUBMIT_JOB = "SUBMIT_JOB"
    const val JOB_ACCEPTED = "JOB_ACCEPTED"
    const val JOB_REJECTED = "JOB_REJECTED"
    const val INPUT_CHUNK = "INPUT_CHUNK"
    const val INPUT_COMPLETE = "INPUT_COMPLETE"
    const val JOB_STARTED = "JOB_STARTED"
    const val JOB_PROGRESS = "JOB_PROGRESS"
    const val CANCEL_JOB = "CANCEL_JOB"
    const val CANCELLED = "CANCELLED"
    const val RESULT_MANIFEST = "RESULT_MANIFEST"
    const val RESULT_CHUNK = "RESULT_CHUNK"
    const val RESULT_COMPLETE = "RESULT_COMPLETE"
    const val JOB_ERROR = "JOB_ERROR"

    // In-Band Plugin Sync Kinds
    const val PLUGIN_SYNC_BEGIN = "PLUGIN_SYNC_BEGIN"
    const val PLUGIN_SYNC_CHUNK = "PLUGIN_SYNC_CHUNK"
    const val PLUGIN_SYNC_COMPLETE = "PLUGIN_SYNC_COMPLETE"
    const val PLUGIN_SYNC_ACK = "PLUGIN_SYNC_ACK"
    const val PLUGIN_REMOVE = "PLUGIN_REMOVE"

    // GGML RPC Control & Tunnel Kinds
    const val RPC_CONTROL = "RPC_CONTROL"
    const val RPC_TUNNEL_OPEN = "RPC_TUNNEL_OPEN"
    const val RPC_TUNNEL_DATA = "RPC_TUNNEL_DATA"
    const val RPC_TUNNEL_CLOSE = "RPC_TUNNEL_CLOSE"
}
