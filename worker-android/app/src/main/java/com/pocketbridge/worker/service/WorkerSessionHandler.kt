package com.pocketbridge.worker.service

import com.google.gson.Gson
import com.pocketbridge.worker.BuildConfig
import com.pocketbridge.worker.plugin.WorkerPluginManager
import com.pocketbridge.worker.protocol.AiWhisperParams
import com.pocketbridge.worker.protocol.AuthProofPayload
import com.pocketbridge.worker.protocol.BenchmarkEchoPayload
import com.pocketbridge.worker.protocol.BenchmarkEchoReplyPayload
import com.pocketbridge.worker.protocol.BrowserCdpParams
import com.pocketbridge.worker.protocol.CancelJobPayload
import com.pocketbridge.worker.protocol.ChunkTransformParams
import com.pocketbridge.worker.protocol.DataAnalyticsParams
import com.pocketbridge.worker.protocol.DistributedRenderParams
import com.pocketbridge.worker.protocol.Envelope
import com.pocketbridge.worker.protocol.FrameCodec
import com.pocketbridge.worker.protocol.HeartbeatPayload
import com.pocketbridge.worker.protocol.HelloPayload
import com.pocketbridge.worker.protocol.ImageBatchParams
import com.pocketbridge.worker.protocol.JobAcceptedPayload
import com.pocketbridge.worker.protocol.JobCancelledPayload
import com.pocketbridge.worker.protocol.JobErrorPayload
import com.pocketbridge.worker.protocol.JobProgressPayload
import com.pocketbridge.worker.protocol.JobRejectedPayload
import com.pocketbridge.worker.protocol.JobStartedPayload
import com.pocketbridge.worker.protocol.LlmModelParams
import com.pocketbridge.worker.protocol.MediaFfmpegParams
import com.pocketbridge.worker.protocol.MessageKind
import com.pocketbridge.worker.protocol.PhoneClusterParams
import com.pocketbridge.worker.protocol.PluginRemovePayload
import com.pocketbridge.worker.protocol.PluginSyncBeginPayload
import com.pocketbridge.worker.protocol.PluginSyncChunkPayload
import com.pocketbridge.worker.protocol.PluginSyncCompletePayload
import com.pocketbridge.worker.protocol.ResultChunkPayload
import com.pocketbridge.worker.protocol.ResultManifestPayload
import com.pocketbridge.worker.protocol.RpcControlPayload
import com.pocketbridge.worker.protocol.RpcTunnelClosePayload
import com.pocketbridge.worker.protocol.RpcTunnelDataPayload
import com.pocketbridge.worker.protocol.RpcTunnelOpenPayload
import com.pocketbridge.worker.protocol.RpcTunnelOpenReplyPayload
import com.pocketbridge.worker.protocol.SubmitJobPayload
import com.pocketbridge.worker.runtime.AiWhisperEngine
import com.pocketbridge.worker.runtime.BrowserCdpEngine
import com.pocketbridge.worker.runtime.ChunkTransformEngine
import com.pocketbridge.worker.runtime.DataAnalyticsEngine
import com.pocketbridge.worker.runtime.DistributedRenderingEngine
import com.pocketbridge.worker.runtime.ImageBatchEngine
import com.pocketbridge.worker.runtime.LlmLlamaEngine
import com.pocketbridge.worker.runtime.MediaCodecBackend
import com.pocketbridge.worker.runtime.MediaFfmpegEngine
import com.pocketbridge.worker.runtime.PhoneClusterEngine
import com.pocketbridge.worker.runtime.RpcServerBackend
import com.pocketbridge.worker.runtime.TaskRuntime
import com.pocketbridge.worker.runtime.WebRendererBackend
import com.pocketbridge.worker.security.WorkerAuthManager
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.util.concurrent.atomic.AtomicLong
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.security.MessageDigest
import java.util.Base64
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

class WorkerSessionHandler(
    private val authManager: WorkerAuthManager,
    private val pluginManager: WorkerPluginManager,
    private val taskRuntime: TaskRuntime,
    private val rpcBackend: RpcServerBackend,
    private val webRendererBackend: WebRendererBackend,
    private val mediaCodecBackend: MediaCodecBackend,
    private val nativeLibDir: String?,
    private val requireAuth: Boolean = true,
    private val agentVersion: String = BuildConfig.VERSION_NAME,
    private val isPausedProvider: () -> Boolean = { false },
    private val heartbeatProvider: () -> HeartbeatPayload = { HeartbeatPayload(uptimeMs = 0L) },
    private val onWakeLockAcquire: (String) -> Unit = {},
    private val onWakeLockRelease: (String) -> Unit = {},
    private val onProgressNotification: (String, Float, Long) -> Unit = { _, _, _ -> },
    private val onIdleNotification: () -> Unit = {},
    private val onLog: (String) -> Unit = {}
) {
    private val gson = Gson()

    companion object {
        private const val RESULT_CHUNK_RAW_BYTES = 48 * 1024
    }

    private fun safeWriteEnvelope(dataOut: DataOutputStream, envelope: Envelope) {
        synchronized(dataOut) {
            FrameCodec.writeEnvelope(dataOut, envelope, gson)
        }
    }

    private fun tryWriteEnvelope(dataOut: DataOutputStream, envelope: Envelope) {
        try {
            safeWriteEnvelope(dataOut, envelope)
        } catch (_: IOException) {
        }
    }

    private fun emitResultChunks(dataOut: DataOutputStream, jobId: String, bytes: ByteArray) {
        if (bytes.isEmpty()) return
        val totalChunks = ((bytes.size + RESULT_CHUNK_RAW_BYTES - 1) / RESULT_CHUNK_RAW_BYTES).coerceAtLeast(1)
        val md = MessageDigest.getInstance("SHA-256")
        var offset = 0
        var chunkIdx = 0
        while (offset < bytes.size) {
            val len = minOf(RESULT_CHUNK_RAW_BYTES, bytes.size - offset)
            val slice = bytes.copyOfRange(offset, offset + len)
            md.reset()
            val chunkSha = md.digest(slice).joinToString("") { "%02x".format(Locale.US, it) }
            val chunkPayload = ResultChunkPayload(
                jobId = jobId,
                chunkIndex = chunkIdx,
                totalChunks = totalChunks,
                dataBase64 = Base64.getEncoder().encodeToString(slice),
                sha256 = chunkSha
            )
            safeWriteEnvelope(
                dataOut,
                Envelope(kind = MessageKind.RESULT_CHUNK, payload = gson.toJsonTree(chunkPayload))
            )
            offset += len
            chunkIdx++
        }
    }

    suspend fun handleSession(
        rawInput: InputStream,
        rawOutput: OutputStream,
        sessionName: String,
        scope: CoroutineScope,
        isCancelled: () -> Boolean = { false },
        onClose: () -> Unit = {}
    ) {
        onLog("[$sessionName] Starting transport session (requireAuth=$requireAuth)")
        val dataIn = DataInputStream(BufferedInputStream(rawInput, FrameCodec.CHUNK_SIZE))
        val dataOut = DataOutputStream(BufferedOutputStream(rawOutput, FrameCodec.CHUNK_SIZE))
        val sessionJobIds = ConcurrentHashMap.newKeySet<String>()
        val activeTunnels = ConcurrentHashMap<String, Pair<Socket, Job>>()
        val failedPluginSyncs = mutableSetOf<String>()
        val sessionGeneration = AtomicLong(0L)

        var authenticated = !requireAuth
        var pendingChallengeNonce: String? = null

        fun cleanupActiveTunnels() {
            for (tunnelId in activeTunnels.keys.toList()) {
                activeTunnels.remove(tunnelId)?.let { (sock, readerJob) ->
                    readerJob.cancel()
                    try { sock.close() } catch (_: Exception) {}
                }
            }
        }

        fun cancelSessionJobs(reason: String) {
            for (jobId in sessionJobIds.toList()) {
                onLog("[$sessionName] Cancelling job $jobId ($reason)")
                taskRuntime.cancelJob(jobId)
                onWakeLockRelease(jobId)
            }
            sessionJobIds.clear()
        }

        try {
            while (scope.isActive && !isCancelled()) {
                val envelope = try {
                    FrameCodec.readEnvelope(dataIn, gson)
                } catch (_: EOFException) {
                    onLog("[$sessionName] Client disconnected cleanly (EOF)")
                    break
                } catch (e: IOException) {
                    onLog("[$sessionName] Transport I/O disconnect: ${e.message}")
                    break
                } catch (e: IllegalArgumentException) {
                    onLog("[$sessionName] Invalid frame header: ${e.message}")
                    break
                }

                val rxTime = System.currentTimeMillis()

                when (envelope.kind) {
                    MessageKind.HELLO -> {
                        onLog("[$sessionName] Received HELLO handshake from host")
                        // Reset per-client auth and clean up any stale state from an abruptly
                        // terminated prior host command sharing the same persistent stream.
                        sessionGeneration.incrementAndGet()
                        authenticated = !requireAuth
                        pendingChallengeNonce = null
                        cleanupActiveTunnels()
                        failedPluginSyncs.clear()
                        cancelSessionJobs("superseded by new HELLO")

                        val helloReply = HelloPayload(
                            agentName = "pocketbridge-android",
                            agentVersion = agentVersion,
                            protocolVersionMin = 1,
                            protocolVersionMax = 2,
                            role = "worker",
                            workerId = authManager.workerId,
                            supportsAuth = true
                        )
                        safeWriteEnvelope(
                            dataOut,
                            Envelope(kind = MessageKind.HELLO, payload = gson.toJsonTree(helloReply))
                        )

                        if (!authenticated) {
                            val challenge = authManager.createChallenge()
                            pendingChallengeNonce = challenge.nonce
                            safeWriteEnvelope(
                                dataOut,
                                Envelope(kind = MessageKind.AUTH_CHALLENGE, payload = gson.toJsonTree(challenge))
                            )
                        }
                    }

                    MessageKind.AUTH_PROOF -> {
                        val proof = gson.fromJson(envelope.payload, AuthProofPayload::class.java)
                            ?: AuthProofPayload()
                        val nonce = pendingChallengeNonce
                        val result = if (nonce == null) {
                            com.pocketbridge.worker.protocol.AuthResultPayload(
                                authenticated = false,
                                workerId = authManager.workerId,
                                error = "No active AUTH_CHALLENGE nonce; send HELLO first"
                            )
                        } else {
                            authManager.verifyProof(nonce, proof)
                        }

                        safeWriteEnvelope(
                            dataOut,
                            Envelope(kind = MessageKind.AUTH_RESULT, payload = gson.toJsonTree(result))
                        )

                        if (result.authenticated) {
                            authenticated = true
                            pendingChallengeNonce = null
                            onLog("[$sessionName] Client '${proof.clientId}' authenticated (${proof.authMode})")
                        } else {
                            onLog("[$sessionName] Authentication rejected for '${proof.clientId}': ${result.error}")
                            break
                        }
                    }

                    MessageKind.GOODBYE -> {
                        onLog("[$sessionName] Client sent GOODBYE. Ending session.")
                        break
                    }

                    else -> {
                        if (!authenticated) {
                            onLog("[$sessionName] Rejected unauthenticated '${envelope.kind}' frame")
                            val err = JobErrorPayload(
                                jobId = "",
                                errorCode = "UNAUTHENTICATED",
                                message = "Authentication required before sending ${envelope.kind}"
                            )
                            tryWriteEnvelope(
                                dataOut,
                                Envelope(kind = MessageKind.JOB_ERROR, payload = gson.toJsonTree(err))
                            )
                            break
                        }

                        when (envelope.kind) {
                            MessageKind.HEARTBEAT -> {
                                val hbReply = heartbeatProvider()
                                safeWriteEnvelope(
                                    dataOut,
                                    Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(hbReply))
                                )
                            }

                            MessageKind.BENCHMARK_ECHO -> {
                                val echoPayload = gson.fromJson(envelope.payload, BenchmarkEchoPayload::class.java)
                                    ?: throw IOException("Missing payload for BENCHMARK_ECHO")
                                val bytesToEcho = echoPayload.binarySizeBytes
                                val txTime = System.currentTimeMillis()
                                val echoReply = BenchmarkEchoReplyPayload(
                                    sequence = echoPayload.sequence,
                                    binarySizeBytes = bytesToEcho,
                                    originalSentAtUnixMs = echoPayload.sentAtUnixMs,
                                    workerReceivedAtUnixMs = rxTime,
                                    workerRepliedAtUnixMs = txTime
                                )
                                synchronized(dataOut) {
                                    FrameCodec.writeEnvelope(
                                        dataOut,
                                        Envelope(kind = MessageKind.BENCHMARK_ECHO_REPLY, payload = gson.toJsonTree(echoReply)),
                                        gson
                                    )
                                    if (bytesToEcho > 0) {
                                        val echoedSha = FrameCodec.streamEcho(
                                            input = dataIn,
                                            output = dataOut,
                                            totalBytes = bytesToEcho,
                                            expectedSha256 = echoPayload.sha256
                                        )
                                        onLog("[$sessionName] Streamed echo of $bytesToEcho bytes (sha256=$echoedSha)")
                                    }
                                }
                            }

                            MessageKind.PLUGIN_SYNC_BEGIN -> {
                                val rawBegin = gson.fromJson(envelope.payload, PluginSyncBeginPayload::class.java)
                                val begin = rawBegin?.let {
                                    val pid: String? = it.pluginId
                                    if (pid == null) it.copy(pluginId = "") else it
                                } ?: PluginSyncBeginPayload(pluginId = "")
                                failedPluginSyncs.remove(begin.pluginId)
                                val ack = pluginManager.beginSync(begin)
                                safeWriteEnvelope(
                                    dataOut,
                                    Envelope(kind = MessageKind.PLUGIN_SYNC_ACK, payload = gson.toJsonTree(ack))
                                )
                            }

                            MessageKind.PLUGIN_SYNC_CHUNK -> {
                                val rawChunk = gson.fromJson(envelope.payload, PluginSyncChunkPayload::class.java)
                                val chunk = rawChunk?.let {
                                    val pid: String? = it.pluginId
                                    if (pid == null) it.copy(pluginId = "") else it
                                } ?: PluginSyncChunkPayload(pluginId = "")
                                if (chunk.pluginId !in failedPluginSyncs) {
                                    val errAck = pluginManager.appendSyncChunk(chunk)
                                    if (errAck != null) {
                                        failedPluginSyncs.add(chunk.pluginId)
                                        safeWriteEnvelope(
                                            dataOut,
                                            Envelope(kind = MessageKind.PLUGIN_SYNC_ACK, payload = gson.toJsonTree(errAck))
                                        )
                                    }
                                }
                            }

                            MessageKind.PLUGIN_SYNC_COMPLETE -> {
                                val rawComplete = gson.fromJson(envelope.payload, PluginSyncCompletePayload::class.java)
                                val complete = rawComplete?.let {
                                    val pid: String? = it.pluginId
                                    if (pid == null) it.copy(pluginId = "") else it
                                } ?: PluginSyncCompletePayload(pluginId = "")
                                if (failedPluginSyncs.remove(complete.pluginId)) {
                                    onLog("[$sessionName] PLUGIN_SYNC_COMPLETE '${complete.pluginId}': suppressed duplicate ACK after mid-chunk failure")
                                } else {
                                    val ack = pluginManager.completeSync(complete)
                                    onLog("[$sessionName] PLUGIN_SYNC_COMPLETE '${complete.pluginId}': success=${ack.success}")
                                    safeWriteEnvelope(
                                        dataOut,
                                        Envelope(kind = MessageKind.PLUGIN_SYNC_ACK, payload = gson.toJsonTree(ack))
                                    )
                                }
                            }

                            MessageKind.PLUGIN_REMOVE -> {
                                val rawRem = gson.fromJson(envelope.payload, PluginRemovePayload::class.java)
                                val rawPluginId: String? = rawRem?.pluginId
                                val pluginId = rawPluginId ?: ""
                                failedPluginSyncs.remove(pluginId)
                                val ack = pluginManager.removePlugin(pluginId)
                                onLog("[$sessionName] PLUGIN_REMOVE '$pluginId': success=${ack.success}")
                                safeWriteEnvelope(
                                    dataOut,
                                    Envelope(kind = MessageKind.PLUGIN_SYNC_ACK, payload = gson.toJsonTree(ack))
                                )
                            }

                            MessageKind.RPC_CONTROL -> {
                                val ctrl = gson.fromJson(envelope.payload, RpcControlPayload::class.java)
                                    ?: RpcControlPayload()
                                val reply = LlmLlamaEngine.handleRpcControl(ctrl, nativeLibDir, rpcBackend)
                                onLog("[$sessionName] RPC_CONTROL(${ctrl.action}) -> status=${reply.status} port=${reply.port}")
                                safeWriteEnvelope(
                                    dataOut,
                                    Envelope(kind = MessageKind.RPC_CONTROL, payload = gson.toJsonTree(reply))
                                )
                            }

                            MessageKind.RPC_TUNNEL_OPEN -> {
                                val openReq = gson.fromJson(envelope.payload, RpcTunnelOpenPayload::class.java)
                                val tunnelId: String? = openReq?.tunnelId
                                if (openReq == null || tunnelId.isNullOrBlank()) {
                                    onLog("[$sessionName] Rejected RPC_TUNNEL_OPEN with missing/blank tunnel_id")
                                    safeWriteEnvelope(
                                        dataOut,
                                        Envelope(
                                            kind = MessageKind.RPC_TUNNEL_OPEN,
                                            payload = gson.toJsonTree(
                                                RpcTunnelOpenReplyPayload(
                                                    tunnelId = "",
                                                    opened = false,
                                                    error = "Missing or blank tunnel_id"
                                                )
                                            )
                                        )
                                    )
                                } else {
                                    try {
                                        val targetPort = if (openReq.targetPort in 1024..65535) {
                                            openReq.targetPort
                                        } else {
                                            rpcBackend.activePort()
                                        }
                                        val sock = Socket()
                                        sock.connect(InetSocketAddress("127.0.0.1", targetPort), 2000)

                                        val readerGeneration = sessionGeneration.get()
                                        val readerJob = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
                                            val buf = ByteArray(32 * 1024)
                                            try {
                                                val sockIn = sock.getInputStream()
                                                while (isActive && !sock.isClosed) {
                                                    val n = sockIn.read(buf)
                                                    if (n == -1) break
                                                    if (n > 0) {
                                                        if (sessionGeneration.get() != readerGeneration) break
                                                        val b64 = Base64.getEncoder().encodeToString(buf.copyOf(n))
                                                        val dataEnv = Envelope(
                                                            kind = MessageKind.RPC_TUNNEL_DATA,
                                                            payload = gson.toJsonTree(RpcTunnelDataPayload(tunnelId, b64))
                                                        )
                                                        tryWriteEnvelope(dataOut, dataEnv)
                                                    }
                                                }
                                            } catch (_: Exception) {
                                            } finally {
                                                val removedByReader = activeTunnels.remove(tunnelId) != null
                                                try { sock.close() } catch (_: Exception) {}
                                                if (removedByReader && sessionGeneration.get() == readerGeneration) {
                                                    tryWriteEnvelope(
                                                        dataOut,
                                                        Envelope(
                                                            kind = MessageKind.RPC_TUNNEL_CLOSE,
                                                            payload = gson.toJsonTree(RpcTunnelClosePayload(tunnelId, "eof"))
                                                        )
                                                    )
                                                }
                                            }
                                        }

                                        activeTunnels[tunnelId] = sock to readerJob
                                        readerJob.start()
                                        safeWriteEnvelope(
                                            dataOut,
                                            Envelope(
                                                kind = MessageKind.RPC_TUNNEL_OPEN,
                                                payload = gson.toJsonTree(
                                                    RpcTunnelOpenReplyPayload(tunnelId, opened = true)
                                                )
                                            )
                                        )
                                    } catch (e: Exception) {
                                        safeWriteEnvelope(
                                            dataOut,
                                            Envelope(
                                                kind = MessageKind.RPC_TUNNEL_OPEN,
                                                payload = gson.toJsonTree(
                                                    RpcTunnelOpenReplyPayload(
                                                        tunnelId,
                                                        opened = false,
                                                        error = e.message ?: "Tunnel connect failed"
                                                    )
                                                )
                                            )
                                        )
                                    }
                                }
                            }

                            MessageKind.RPC_TUNNEL_DATA -> {
                                val dataReq = gson.fromJson(envelope.payload, RpcTunnelDataPayload::class.java)
                                val tunnelId: String? = dataReq?.tunnelId
                                val dataBase64: String? = dataReq?.dataBase64
                                if (tunnelId.isNullOrBlank() || dataBase64.isNullOrBlank()) {
                                    onLog("[$sessionName] Ignored RPC_TUNNEL_DATA with missing/blank tunnel_id or data_base64")
                                } else {
                                    val entry = activeTunnels[tunnelId]
                                    if (entry != null) {
                                        try {
                                            val raw = Base64.getDecoder().decode(dataBase64)
                                            val sockOut = entry.first.getOutputStream()
                                            sockOut.write(raw)
                                            sockOut.flush()
                                        } catch (e: Exception) {
                                            activeTunnels.remove(tunnelId)?.let { (s, j) ->
                                                j.cancel()
                                                try { s.close() } catch (_: Exception) {}
                                            }
                                            tryWriteEnvelope(
                                                dataOut,
                                                Envelope(
                                                    kind = MessageKind.RPC_TUNNEL_CLOSE,
                                                    payload = gson.toJsonTree(
                                                        RpcTunnelClosePayload(tunnelId, e.message)
                                                    )
                                                )
                                            )
                                        }
                                    }
                                }
                            }

                            MessageKind.RPC_TUNNEL_CLOSE -> {
                                val closeReq = gson.fromJson(envelope.payload, RpcTunnelClosePayload::class.java)
                                val tunnelId: String? = closeReq?.tunnelId
                                if (tunnelId.isNullOrBlank()) {
                                    onLog("[$sessionName] Ignored RPC_TUNNEL_CLOSE with missing/blank tunnel_id")
                                } else {
                                    activeTunnels.remove(tunnelId)?.let { (s, j) ->
                                        j.cancel()
                                        try { s.close() } catch (_: Exception) {}
                                    }
                                }
                            }

                            MessageKind.SUBMIT_JOB -> {
                                val submit = gson.fromJson(envelope.payload, SubmitJobPayload::class.java)
                                val rawJobId: String? = submit?.jobId
                                val rawAdapterId: String? = submit?.adapterId
                                if (submit == null || rawJobId.isNullOrBlank() || rawAdapterId.isNullOrBlank()) {
                                    onLog("[$sessionName] Rejected SUBMIT_JOB with missing/blank job_id or adapter_id")
                                    val rej = JobRejectedPayload(
                                        jobId = rawJobId?.trim().orEmpty(),
                                        reason = "SUBMIT_JOB requires non-blank job_id and adapter_id",
                                        code = "INVALID_JOB_REQUEST"
                                    )
                                    safeWriteEnvelope(
                                        dataOut,
                                        Envelope(kind = MessageKind.JOB_REJECTED, payload = gson.toJsonTree(rej))
                                    )
                                } else {
                                    val safeSubmit = submit.copy(
                                        inputParameters = (submit.inputParameters as com.google.gson.JsonElement?)
                                            ?: com.google.gson.JsonObject()
                                    )
                                    onLog("[$sessionName] Received SUBMIT_JOB: id=$rawJobId, adapter=$rawAdapterId")
                                    dispatchSubmitJob(
                                        submit = safeSubmit,
                                        sessionName = sessionName,
                                        scope = scope,
                                        dataOut = dataOut,
                                        sessionJobIds = sessionJobIds,
                                        sessionGeneration = sessionGeneration
                                    )
                                }
                            }

                            MessageKind.CANCEL_JOB -> {
                                val cancelPayload = gson.fromJson(envelope.payload, CancelJobPayload::class.java)
                                val cancelJobId: String? = cancelPayload?.jobId
                                if (cancelJobId.isNullOrBlank()) {
                                    onLog("[$sessionName] Ignored CANCEL_JOB with missing/blank job_id")
                                } else {
                                    onLog("[$sessionName] Received CANCEL_JOB for $cancelJobId")
                                    taskRuntime.cancelJob(cancelJobId)
                                    sessionJobIds.remove(cancelJobId)
                                }
                            }

                            else -> {
                                onLog("[$sessionName] Unknown envelope kind: ${envelope.kind}")
                            }
                        }
                    }
                }
            }
        } catch (e: CancellationException) {
            onLog("[$sessionName] Session coroutine cancelled")
            throw e
        } catch (e: Exception) {
            onLog("[$sessionName] Session ended with error: ${e.message}")
        } finally {
            cleanupActiveTunnels()
            cancelSessionJobs("session termination")

            try { dataOut.flush() } catch (_: Exception) {}
            try { dataIn.close() } catch (_: Exception) {}
            try { dataOut.close() } catch (_: Exception) {}

            try {
                onClose()
            } catch (e: Exception) {
                onLog("[$sessionName] Error executing onClose: ${e.message}")
            }

            onLog("[$sessionName] Transport session teardown completed.")
        }
    }

    private fun dispatchSubmitJob(
        submit: SubmitJobPayload,
        sessionName: String,
        scope: CoroutineScope,
        dataOut: DataOutputStream,
        sessionJobIds: MutableSet<String>,
        sessionGeneration: AtomicLong
    ) {
        if (isPausedProvider()) {
            onLog("[$sessionName] Job ${submit.jobId} rejected: WORKER_PAUSED")
            val rej = JobRejectedPayload(
                jobId = submit.jobId,
                reason = "Worker compute is currently paused by user",
                code = "WORKER_PAUSED"
            )
            safeWriteEnvelope(
                dataOut,
                Envelope(kind = MessageKind.JOB_REJECTED, payload = gson.toJsonTree(rej))
            )
            return
        }

        val isBuiltInStandard = WorkerPluginManager.isBuiltInAdapter(submit.adapterId) ||
            submit.adapterId == DistributedRenderingEngine.ADAPTER_ID
        if (!isBuiltInStandard && !pluginManager.isPluginInstalled(submit.adapterId)) {
            val errMsg = "Plugin '${submit.adapterId}' is not installed on worker phone. Install it from host using 'pocketbridge plugin install <id>'."
            onLog("[$sessionName] Job rejected: $errMsg")
            val rej = JobRejectedPayload(submit.jobId, errMsg, "PLUGIN_NOT_INSTALLED")
            safeWriteEnvelope(
                dataOut,
                Envelope(kind = MessageKind.JOB_REJECTED, payload = gson.toJsonTree(rej))
            )
            return
        }

        val supportedAdapters = setOf(
            ChunkTransformEngine.ADAPTER_ID,
            ImageBatchEngine.ADAPTER_ID,
            DataAnalyticsEngine.ADAPTER_ID,
            DistributedRenderingEngine.ADAPTER_ID,
            LlmLlamaEngine.ADAPTER_ID,
            AiWhisperEngine.ADAPTER_ID,
            BrowserCdpEngine.ADAPTER_ID,
            MediaFfmpegEngine.ADAPTER_ID,
            PhoneClusterEngine.ADAPTER_ID
        )

        if (submit.adapterId !in supportedAdapters) {
            val rej = JobRejectedPayload(
                submit.jobId,
                "Unsupported or unconfigured plugin adapter: ${submit.adapterId}",
                "UNSUPPORTED_ADAPTER"
            )
            safeWriteEnvelope(
                dataOut,
                Envelope(kind = MessageKind.JOB_REJECTED, payload = gson.toJsonTree(rej))
            )
            return
        }

        sessionJobIds.add(submit.jobId)
        val attemptId = UUID.randomUUID().toString()
        val accept = JobAcceptedPayload(submit.jobId, attemptId)
        safeWriteEnvelope(
            dataOut,
            Envelope(kind = MessageKind.JOB_ACCEPTED, payload = gson.toJsonTree(accept))
        )
        val started = JobStartedPayload(submit.jobId)
        safeWriteEnvelope(
            dataOut,
            Envelope(kind = MessageKind.JOB_STARTED, payload = gson.toJsonTree(started))
        )

        val launchGeneration = sessionGeneration.get()
        val reportProgress: suspend (Float) -> Unit = { fraction ->
            if (sessionGeneration.get() != launchGeneration) {
                throw CancellationException("Session superseded by new HELLO")
            }
            val elapsed = System.currentTimeMillis() - accept.acceptedAtUnixMs
            onProgressNotification(submit.adapterId, fraction, elapsed)
            val prog = JobProgressPayload(
                jobId = submit.jobId,
                progressFraction = fraction,
                elapsedComputeMs = elapsed
            )
            safeWriteEnvelope(
                dataOut,
                Envelope(kind = MessageKind.JOB_PROGRESS, payload = gson.toJsonTree(prog))
            )
        }

        val job = scope.launch(Dispatchers.IO) {
            onWakeLockAcquire(submit.jobId)
            try {
                val manifest: ResultManifestPayload = when (submit.adapterId) {
                    ChunkTransformEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, ChunkTransformParams::class.java)
                            ?: ChunkTransformParams()
                        val (sha256Hex, computeMs) = ChunkTransformEngine.execute(
                            recordCount = params.recordCount,
                            rounds = params.rounds,
                            seed = params.seed,
                            onProgress = reportProgress
                        )
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = params.recordCount * 8,
                            outputSha256 = sha256Hex,
                            computeDurationMs = computeMs,
                            recordsProcessed = params.recordCount
                        )
                    }

                    ImageBatchEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, ImageBatchParams::class.java)
                            ?: ImageBatchParams()
                        val safeOp = params.operation?.takeIf { it.isNotBlank() } ?: "grayscale_invert"
                        val (sha256Hex, computeMs, totalBytes) = ImageBatchEngine.execute(
                            imageCount = params.imageCount,
                            width = params.width,
                            height = params.height,
                            seed = params.seed,
                            operation = safeOp,
                            startImageIndex = params.startImageIndex,
                            onProgress = reportProgress
                        )
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = totalBytes,
                            outputSha256 = sha256Hex,
                            computeDurationMs = computeMs,
                            recordsProcessed = params.imageCount.toLong()
                        )
                    }

                    DataAnalyticsEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, DataAnalyticsParams::class.java)
                            ?: DataAnalyticsParams()
                        val res = DataAnalyticsEngine.execute(
                            recordCount = params.recordCount,
                            seed = params.seed,
                            filterMin = params.filterMin,
                            filterMax = params.filterMax,
                            startIndex = params.startIndex,
                            onProgress = reportProgress
                        )
                        val metadataJson = gson.toJsonTree(
                            mapOf(
                                "record_count" to params.recordCount,
                                "records_passed" to res.totalPassed,
                                "total_passed" to res.totalPassed,
                                "xor_accum" to "0x%016X".format(Locale.US, res.xorAccum)
                            )
                        )
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = res.totalPassed * 8,
                            outputSha256 = res.sha256Hex,
                            computeDurationMs = res.durationMs,
                            recordsProcessed = params.recordCount,
                            metadata = metadataJson
                        )
                    }

                    DistributedRenderingEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, DistributedRenderParams::class.java)
                            ?: DistributedRenderParams()
                        val res = DistributedRenderingEngine.execute(params, reportProgress)
                        if (sessionGeneration.get() != launchGeneration) {
                            throw CancellationException("Session superseded by new HELLO")
                        }
                        emitResultChunks(dataOut, submit.jobId, res.bytes)
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = res.bytes.size.toLong(),
                            outputSha256 = res.sha256Hex,
                            computeDurationMs = res.durationMs,
                            recordsProcessed = res.recordsProcessed,
                            metadata = gson.toJsonTree(res.metadata)
                        )
                    }

                    LlmLlamaEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, LlmModelParams::class.java)
                            ?: LlmModelParams()
                        val res = LlmLlamaEngine.execute(params, nativeLibDir, rpcBackend, reportProgress)
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = res.tokensGenerated * 4L,
                            outputSha256 = res.sha256Hex,
                            computeDurationMs = res.durationMs,
                            recordsProcessed = res.tokensGenerated,
                            metadata = gson.toJsonTree(res.metadata)
                        )
                    }

                    AiWhisperEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, AiWhisperParams::class.java)
                            ?: AiWhisperParams()
                        val res = AiWhisperEngine.execute(params, reportProgress)
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = res.outputSizeBytes,
                            outputSha256 = res.sha256Hex,
                            computeDurationMs = res.durationMs,
                            recordsProcessed = res.framesProcessed,
                            metadata = gson.toJsonTree(res.metadata)
                        )
                    }

                    BrowserCdpEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, BrowserCdpParams::class.java)
                            ?: BrowserCdpParams()
                        val res = BrowserCdpEngine.execute(params, webRendererBackend, reportProgress)
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = res.outputSizeBytes,
                            outputSha256 = res.sha256Hex,
                            computeDurationMs = res.durationMs,
                            recordsProcessed = res.recordsProcessed,
                            metadata = gson.toJsonTree(res.metadata)
                        )
                    }

                    MediaFfmpegEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, MediaFfmpegParams::class.java)
                            ?: MediaFfmpegParams()
                        val res = MediaFfmpegEngine.execute(params, mediaCodecBackend, reportProgress)
                        if (sessionGeneration.get() != launchGeneration) {
                            throw CancellationException("Session superseded by new HELLO")
                        }
                        emitResultChunks(dataOut, submit.jobId, res.bitstream)
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = res.bitstream.size.toLong(),
                            outputSha256 = res.sha256Hex,
                            computeDurationMs = res.durationMs,
                            recordsProcessed = res.framesEncoded.toLong(),
                            metadata = gson.toJsonTree(res.metadata)
                        )
                    }

                    PhoneClusterEngine.ADAPTER_ID -> {
                        val params = gson.fromJson(submit.inputParameters, PhoneClusterParams::class.java)
                            ?: PhoneClusterParams()
                        val res = PhoneClusterEngine.execute(params, reportProgress)
                        ResultManifestPayload(
                            jobId = submit.jobId,
                            adapterId = submit.adapterId,
                            status = "succeeded",
                            outputSizeBytes = res.outputSizeBytes,
                            outputSha256 = res.sha256Hex,
                            computeDurationMs = res.durationMs,
                            recordsProcessed = res.recordsProcessed,
                            metadata = gson.toJsonTree(res.metadata)
                        )
                    }

                    else -> throw IllegalArgumentException("Unsupported adapter: ${submit.adapterId}")
                }

                if (sessionGeneration.get() == launchGeneration) {
                    safeWriteEnvelope(
                        dataOut,
                        Envelope(kind = MessageKind.RESULT_MANIFEST, payload = gson.toJsonTree(manifest))
                    )
                    onLog("[$sessionName] Job ${submit.jobId} (${submit.adapterId}) finished in ${manifest.computeDurationMs}ms")
                }
            } catch (_: CancellationException) {
                onLog("[$sessionName] Job ${submit.jobId} cancelled")
                if (sessionGeneration.get() == launchGeneration) {
                    tryWriteEnvelope(
                        dataOut,
                        Envelope(kind = MessageKind.CANCELLED, payload = gson.toJsonTree(JobCancelledPayload(submit.jobId)))
                    )
                }
            } catch (e: Throwable) {
                onLog("[$sessionName] Job ${submit.jobId} failed: ${e.message}")
                if (sessionGeneration.get() == launchGeneration) {
                    val err = JobErrorPayload(submit.jobId, "EXECUTION_ERROR", e.message ?: "Unknown error")
                    tryWriteEnvelope(
                        dataOut,
                        Envelope(kind = MessageKind.JOB_ERROR, payload = gson.toJsonTree(err))
                    )
                }
            } finally {
                onWakeLockRelease(submit.jobId)
                if (sessionGeneration.get() == launchGeneration) {
                    onIdleNotification()
                }
                taskRuntime.unregisterJob(submit.jobId)
                sessionJobIds.remove(submit.jobId)
            }
        }
        taskRuntime.registerJob(submit.jobId, job)
    }
}
