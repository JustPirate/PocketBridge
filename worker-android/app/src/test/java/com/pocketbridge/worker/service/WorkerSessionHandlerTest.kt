package com.pocketbridge.worker.service

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import com.pocketbridge.worker.plugin.WorkerPluginManager
import com.pocketbridge.worker.protocol.AuthChallengePayload
import com.pocketbridge.worker.protocol.AuthProofPayload
import com.pocketbridge.worker.protocol.AuthResultPayload
import com.pocketbridge.worker.protocol.ChunkTransformParams
import com.pocketbridge.worker.protocol.DistributedRenderParams
import com.pocketbridge.worker.protocol.DistributedRenderTileCoords
import com.pocketbridge.worker.protocol.Envelope
import com.pocketbridge.worker.protocol.FrameCodec
import com.pocketbridge.worker.protocol.HeartbeatPayload
import com.pocketbridge.worker.protocol.HelloPayload
import com.pocketbridge.worker.protocol.JobErrorPayload
import com.pocketbridge.worker.protocol.JobRejectedPayload
import com.pocketbridge.worker.protocol.MessageKind
import com.pocketbridge.worker.protocol.PluginRemovePayload
import com.pocketbridge.worker.protocol.PluginSyncAckPayload
import com.pocketbridge.worker.protocol.PluginSyncBeginPayload
import com.pocketbridge.worker.protocol.PluginSyncChunkPayload
import com.pocketbridge.worker.protocol.PluginSyncCompletePayload
import com.pocketbridge.worker.protocol.ResultChunkPayload
import com.pocketbridge.worker.protocol.ResultManifestPayload
import com.pocketbridge.worker.protocol.RpcControlPayload
import com.pocketbridge.worker.protocol.RpcControlReplyPayload
import com.pocketbridge.worker.protocol.RpcTunnelClosePayload
import com.pocketbridge.worker.protocol.RpcTunnelDataPayload
import com.pocketbridge.worker.protocol.RpcTunnelOpenPayload
import com.pocketbridge.worker.protocol.RpcTunnelOpenReplyPayload
import com.pocketbridge.worker.protocol.SubmitJobPayload
import com.pocketbridge.worker.runtime.EncodedVideoOutput
import com.pocketbridge.worker.runtime.JvmHtmlRendererBackend
import com.pocketbridge.worker.runtime.MediaCodecBackend
import com.pocketbridge.worker.runtime.RpcServerBackend
import com.pocketbridge.worker.runtime.TaskRuntime
import com.pocketbridge.worker.security.InMemoryPeerStore
import com.pocketbridge.worker.security.WorkerAuthManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.PipedInputStream
import java.io.PipedOutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.security.MessageDigest
import java.util.Base64
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

class WorkerSessionHandlerTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    private val gson = Gson()

    private class FakeRpcBackend : RpcServerBackend {
        var running = false
        var port = 50052
        override fun start(nativeLibDir: String?, port: Int, threads: Int): RpcControlReplyPayload {
            running = true
            this.port = port
            return RpcControlReplyPayload("running", port, 4_000_000_000L)
        }
        override fun stop(): RpcControlReplyPayload {
            running = false
            return RpcControlReplyPayload("stopped", port, 4_000_000_000L)
        }
        override fun status(): RpcControlReplyPayload {
            return RpcControlReplyPayload(if (running) "running" else "stopped", port, 4_000_000_000L)
        }
        override fun activePort(): Int = port
    }

    private class FakeMediaBackend : MediaCodecBackend {
        override fun encodeFrames(
            width: Int,
            height: Int,
            frameCount: Int,
            startFrame: Int,
            codec: String
        ): EncodedVideoOutput {
            return EncodedVideoOutput(
                bitstream = byteArrayOf(0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1E),
                codec = codec,
                containerFormat = "annexb",
                framesEncoded = frameCount
            )
        }
    }

    private data class PipePair(
        val clientOut: DataOutputStream,
        val clientIn: DataInputStream,
        val serverIn: PipedInputStream,
        val serverOut: PipedOutputStream
    )

    private fun openPipePair(): PipePair {
        val c2sOut = PipedOutputStream()
        val c2sIn = PipedInputStream(c2sOut, 256 * 1024)
        val s2cOut = PipedOutputStream()
        val s2cIn = PipedInputStream(s2cOut, 256 * 1024)
        return PipePair(
            clientOut = DataOutputStream(c2sOut),
            clientIn = DataInputStream(s2cIn),
            serverIn = c2sIn,
            serverOut = s2cOut
        )
    }

    private fun createHandler(
        isPaused: AtomicBoolean = AtomicBoolean(false),
        authManager: WorkerAuthManager = WorkerAuthManager(InMemoryPeerStore()),
        pluginManager: WorkerPluginManager = WorkerPluginManager(overrideBaseDir = tempFolder.newFolder()),
        rpcBackend: RpcServerBackend = FakeRpcBackend()
    ): Pair<WorkerSessionHandler, WorkerAuthManager> {
        val handler = WorkerSessionHandler(
            authManager = authManager,
            pluginManager = pluginManager,
            taskRuntime = TaskRuntime(),
            rpcBackend = rpcBackend,
            webRendererBackend = JvmHtmlRendererBackend,
            mediaCodecBackend = FakeMediaBackend(),
            nativeLibDir = null,
            requireAuth = true,
            agentVersion = "1.0.0",
            isPausedProvider = { isPaused.get() },
            heartbeatProvider = { HeartbeatPayload(uptimeMs = 1234L, batteryPercent = 85, thermalStatus = "none") }
        )
        return handler to authManager
    }

    private fun sendHelloAndReadChallenge(
        pair: PipePair,
        clientId: String = "host-1"
    ): AuthChallengePayload {
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.HELLO,
                payload = gson.toJsonTree(HelloPayload(agentName = "host", agentVersion = "1.0.0", role = "host", clientId = clientId))
            ),
            gson
        )
        val helloReply = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(helloReply.kind).isEqualTo(MessageKind.HELLO)
        val challengeEnv = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(challengeEnv.kind).isEqualTo(MessageKind.AUTH_CHALLENGE)
        return gson.fromJson(challengeEnv.payload, AuthChallengePayload::class.java)
    }

    private fun submitAuthProof(
        pair: PipePair,
        auth: WorkerAuthManager,
        challenge: AuthChallengePayload,
        clientId: String = "host-1"
    ) {
        val code = auth.getActivePairingCode()
        val kPair = WorkerAuthManager.derivePairingKey(code)
        val clientNonce = "f".repeat(64)
        val proofHex = WorkerAuthManager.bytesToHex(
            WorkerAuthManager.hmacSha256(
                kPair,
                (challenge.nonce + clientId + auth.workerId).toByteArray(Charsets.UTF_8)
            )
        )
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.AUTH_PROOF,
                payload = gson.toJsonTree(AuthProofPayload(clientId, clientNonce, "pairing_code", proofHex))
            ),
            gson
        )
        val authResEnv = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(authResEnv.kind).isEqualTo(MessageKind.AUTH_RESULT)
        val authRes = gson.fromJson(authResEnv.payload, AuthResultPayload::class.java)
        assertThat(authRes.authenticated).isTrue()
    }

    private fun authenticateClient(
        pair: PipePair,
        auth: WorkerAuthManager,
        clientId: String = "host-1"
    ): AuthChallengePayload {
        val challenge = sendHelloAndReadChallenge(pair, clientId)
        submitAuthProof(pair, auth, challenge, clientId)
        return challenge
    }

    @Test
    fun testUnauthenticatedCommandsRejectedAndStreamClosed() = runBlocking {
        val protectedKinds = listOf(
            MessageKind.HEARTBEAT to gson.toJsonTree(HeartbeatPayload(uptimeMs = 1L)),
            MessageKind.SUBMIT_JOB to gson.toJsonTree(SubmitJobPayload("j1", "chunk_transform.v1", gson.toJsonTree(ChunkTransformParams(10, 1, 1L)))),
            MessageKind.PLUGIN_SYNC_BEGIN to gson.toJsonTree(PluginSyncBeginPayload("ai-whisper")),
            MessageKind.RPC_CONTROL to gson.toJsonTree(RpcControlPayload("status"))
        )

        for ((kind, payload) in protectedKinds) {
            val (handler, _) = createHandler()
            val pair = openPipePair()
            val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
            val sessionJob = scope.launch {
                handler.handleSession(pair.serverIn, pair.serverOut, "test-unauth-$kind", scope)
            }

            FrameCodec.writeEnvelope(pair.clientOut, Envelope(kind = kind, payload = payload), gson)
            val reply = FrameCodec.readEnvelope(pair.clientIn, gson)
            assertThat(reply.kind).isEqualTo(MessageKind.JOB_ERROR)
            val err = gson.fromJson(reply.payload, JobErrorPayload::class.java)
            assertThat(err.errorCode).isEqualTo("UNAUTHENTICATED")

            sessionJob.join()
            // Stream should be closed (EOF on subsequent read)
            var gotEof = false
            try {
                FrameCodec.readEnvelope(pair.clientIn, gson)
            } catch (_: EOFException) {
                gotEof = true
            }
            assertThat(gotEof).isTrue()
            scope.cancel()
        }
    }

    @Test
    fun testPauseRejectsSubmitJobWhileKeepingHeartbeatAlive() = runBlocking {
        val isPaused = AtomicBoolean(true)
        val (handler, auth) = createHandler(isPaused = isPaused)
        val pair = openPipePair()
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(pair.serverIn, pair.serverOut, "test-pause", scope)
        }

        authenticateClient(pair, auth)

        // Heartbeat works even when paused
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 10L))),
            gson
        )
        val hb = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(hb.kind).isEqualTo(MessageKind.HEARTBEAT)

        // SUBMIT_JOB rejected with WORKER_PAUSED
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.SUBMIT_JOB,
                payload = gson.toJsonTree(
                    SubmitJobPayload("job-paused", "chunk_transform.v1", gson.toJsonTree(ChunkTransformParams(100L, 2, 1L)))
                )
            ),
            gson
        )
        val rejEnv = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(rejEnv.kind).isEqualTo(MessageKind.JOB_REJECTED)
        val rej = gson.fromJson(rejEnv.payload, JobRejectedPayload::class.java)
        assertThat(rej.code).isEqualTo("WORKER_PAUSED")

        // Resume and submit again
        isPaused.set(false)
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.SUBMIT_JOB,
                payload = gson.toJsonTree(
                    SubmitJobPayload("job-resumed", "chunk_transform.v1", gson.toJsonTree(ChunkTransformParams(100L, 2, 1L)))
                )
            ),
            gson
        )
        var sawManifest = false
        while (!sawManifest) {
            val env = FrameCodec.readEnvelope(pair.clientIn, gson)
            if (env.kind == MessageKind.RESULT_MANIFEST) {
                val manifest = gson.fromJson(env.payload, ResultManifestPayload::class.java)
                assertThat(manifest.jobId).isEqualTo("job-resumed")
                assertThat(manifest.status).isEqualTo("succeeded")
                sawManifest = true
            }
        }

        FrameCodec.writeEnvelope(pair.clientOut, Envelope(kind = MessageKind.GOODBYE), gson)
        sessionJob.join()
        scope.cancel()
    }

    @Test
    fun testPluginSyncAndDistributedRenderingChunksOverSession() = runBlocking {
        val (handler, auth) = createHandler()
        val pair = openPipePair()
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(pair.serverIn, pair.serverOut, "test-sync-render", scope)
        }

        authenticateClient(pair, auth)

        // 1. In-band PLUGIN_SYNC_BEGIN -> CHUNK -> COMPLETE -> REMOVE
        val pluginPayload = "whisper-descriptor-v1".toByteArray(Charsets.UTF_8)
        val pluginSha = MessageDigest.getInstance("SHA-256")
            .digest(pluginPayload)
            .joinToString("") { "%02x".format(Locale.US, it) }

        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_BEGIN,
                payload = gson.toJsonTree(
                    PluginSyncBeginPayload(
                        pluginId = "ai-whisper",
                        adapterId = "ai_whisper.v1",
                        payloadSizeBytes = pluginPayload.size.toLong(),
                        payloadSha256 = pluginSha
                    )
                )
            ),
            gson
        )
        val beginAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(beginAck.success).isTrue()

        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_CHUNK,
                payload = gson.toJsonTree(
                    PluginSyncChunkPayload("ai-whisper", 0L, 0, Base64.getEncoder().encodeToString(pluginPayload))
                )
            ),
            gson
        )
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_COMPLETE,
                payload = gson.toJsonTree(PluginSyncCompletePayload("ai-whisper", pluginSha))
            ),
            gson
        )
        val compAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(compAck.success).isTrue()

        // 2. distributed_rendering.v1 streams RESULT_CHUNK before RESULT_MANIFEST
        val renderParams = DistributedRenderParams(
            jobId = "render-1",
            backend = "custom",
            width = 128,
            height = 128,
            pixelFormat = "rgba8",
            tile = DistributedRenderTileCoords(x = 0, y = 0, width = 128, height = 128, tileIndex = 0, totalTiles = 1)
        )
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.SUBMIT_JOB,
                payload = gson.toJsonTree(SubmitJobPayload("render-1", "distributed_rendering.v1", gson.toJsonTree(renderParams)))
            ),
            gson
        )

        val collectedBytes = ByteArrayOutputStream()
        var chunkCount = 0
        var finalManifest: ResultManifestPayload? = null
        while (finalManifest == null) {
            val env = FrameCodec.readEnvelope(pair.clientIn, gson)
            when (env.kind) {
                MessageKind.RESULT_CHUNK -> {
                    val chunk = gson.fromJson(env.payload, ResultChunkPayload::class.java)
                    assertThat(chunk.jobId).isEqualTo("render-1")
                    collectedBytes.write(Base64.getDecoder().decode(chunk.dataBase64))
                    chunkCount++
                }
                MessageKind.RESULT_MANIFEST -> {
                    finalManifest = gson.fromJson(env.payload, ResultManifestPayload::class.java)
                }
            }
        }

        assertThat(chunkCount).isGreaterThan(0)
        val raw = collectedBytes.toByteArray()
        assertThat(raw.size).isEqualTo(128 * 128 * 4)
        val actualSha = MessageDigest.getInstance("SHA-256")
            .digest(raw)
            .joinToString("") { "%02x".format(Locale.US, it) }
        assertThat(finalManifest.outputSha256).isEqualTo(actualSha)

        // 3. Remove synced plugin
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.PLUGIN_REMOVE, payload = gson.toJsonTree(PluginRemovePayload("ai-whisper"))),
            gson
        )
        val remAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(remAck.success).isTrue()

        FrameCodec.writeEnvelope(pair.clientOut, Envelope(kind = MessageKind.GOODBYE), gson)
        sessionJob.join()
        scope.cancel()
    }

    @Test
    fun testRpcControlAndTunnelBridge() = runBlocking {
        val (handler, auth) = createHandler()
        val pair = openPipePair()
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(pair.serverIn, pair.serverOut, "test-rpc-tunnel", scope)
        }

        authenticateClient(pair, auth)

        // Start mock local RPC target TCP echo server
        val targetServer = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        val targetPort = targetServer.localPort
        val echoJob = scope.launch(Dispatchers.IO) {
            val client = targetServer.accept()
            val buf = ByteArray(1024)
            val n = client.getInputStream().read(buf)
            if (n > 0) {
                client.getOutputStream().write(buf, 0, n)
                client.getOutputStream().flush()
            }
            client.close()
        }

        // RPC_CONTROL start
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.RPC_CONTROL, payload = gson.toJsonTree(RpcControlPayload("start", 4, targetPort))),
            gson
        )
        val ctrlReply = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, RpcControlReplyPayload::class.java)
        assertThat(ctrlReply.status).isEqualTo("running")
        assertThat(ctrlReply.port).isEqualTo(targetPort)

        // RPC_TUNNEL_OPEN
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.RPC_TUNNEL_OPEN, payload = gson.toJsonTree(RpcTunnelOpenPayload("tun-1", targetPort))),
            gson
        )
        val openReply = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, RpcTunnelOpenReplyPayload::class.java)
        assertThat(openReply.opened).isTrue()

        // RPC_TUNNEL_DATA -> expect echoed RPC_TUNNEL_DATA
        val rpcMsg = "GGML_RPC_PING".toByteArray(Charsets.UTF_8)
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.RPC_TUNNEL_DATA,
                payload = gson.toJsonTree(RpcTunnelDataPayload("tun-1", Base64.getEncoder().encodeToString(rpcMsg)))
            ),
            gson
        )
        val echoedEnv = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(echoedEnv.kind).isEqualTo(MessageKind.RPC_TUNNEL_DATA)
        val echoedData = gson.fromJson(echoedEnv.payload, RpcTunnelDataPayload::class.java)
        assertThat(Base64.getDecoder().decode(echoedData.dataBase64)).isEqualTo(rpcMsg)

        // Expect RPC_TUNNEL_CLOSE after target closes, or send RPC_TUNNEL_CLOSE explicitly
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.RPC_TUNNEL_CLOSE, payload = gson.toJsonTree(RpcTunnelClosePayload("tun-1"))),
            gson
        )

        FrameCodec.writeEnvelope(pair.clientOut, Envelope(kind = MessageKind.GOODBYE), gson)
        sessionJob.join()
        echoJob.join()
        targetServer.close()
        scope.cancel()
    }

    @Test
    fun testPluginSyncMidChunkFailureSuppressesDuplicateCompleteAckAndAllowsRetry() = runBlocking {
        val (handler, auth) = createHandler()
        val pair = openPipePair()
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(pair.serverIn, pair.serverOut, "test-mid-chunk-ack", scope)
        }

        authenticateClient(pair, auth)

        val pluginPayload = "whisper-descriptor-v2".toByteArray(Charsets.UTF_8)
        val pluginSha = MessageDigest.getInstance("SHA-256")
            .digest(pluginPayload)
            .joinToString("") { "%02x".format(Locale.US, it) }

        // 1. BEGIN -> 1 ACK (success=true)
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_BEGIN,
                payload = gson.toJsonTree(
                    PluginSyncBeginPayload(
                        pluginId = "ai-whisper",
                        adapterId = "ai_whisper.v1",
                        payloadSizeBytes = pluginPayload.size.toLong(),
                        payloadSha256 = pluginSha
                    )
                )
            ),
            gson
        )
        val beginAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(beginAck.success).isTrue()

        // 2. CHUNK with bad offset -> 1 error ACK; subsequent CHUNK & COMPLETE must NOT emit extra ACKs
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_CHUNK,
                payload = gson.toJsonTree(
                    PluginSyncChunkPayload("ai-whisper", 999L, 0, Base64.getEncoder().encodeToString(pluginPayload))
                )
            ),
            gson
        )
        val chunkErrAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(chunkErrAck.success).isFalse()

        // Follow-up chunk and COMPLETE for the aborted transfer
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_CHUNK,
                payload = gson.toJsonTree(
                    PluginSyncChunkPayload("ai-whisper", 0L, 1, Base64.getEncoder().encodeToString(pluginPayload))
                )
            ),
            gson
        )
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_COMPLETE,
                payload = gson.toJsonTree(PluginSyncCompletePayload("ai-whisper", pluginSha))
            ),
            gson
        )

        // 3. HEARTBEAT immediately after COMPLETE must read HEARTBEAT (no duplicate PLUGIN_SYNC_ACK in stream)
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 42L))),
            gson
        )
        val hb = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(hb.kind).isEqualTo(MessageKind.HEARTBEAT)

        // 4. Retry BEGIN -> CHUNK -> COMPLETE for same pluginId succeeds cleanly
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_BEGIN,
                payload = gson.toJsonTree(
                    PluginSyncBeginPayload(
                        pluginId = "ai-whisper",
                        adapterId = "ai_whisper.v1",
                        payloadSizeBytes = pluginPayload.size.toLong(),
                        payloadSha256 = pluginSha
                    )
                )
            ),
            gson
        )
        val retryBeginAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(retryBeginAck.success).isTrue()

        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_CHUNK,
                payload = gson.toJsonTree(
                    PluginSyncChunkPayload("ai-whisper", 0L, 0, Base64.getEncoder().encodeToString(pluginPayload))
                )
            ),
            gson
        )
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_COMPLETE,
                payload = gson.toJsonTree(PluginSyncCompletePayload("ai-whisper", pluginSha))
            ),
            gson
        )
        val retryCompAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(retryCompAck.success).isTrue()

        FrameCodec.writeEnvelope(pair.clientOut, Envelope(kind = MessageKind.GOODBYE), gson)
        sessionJob.join()
        scope.cancel()
    }

    @Test
    fun testGsonInjectedNullStringsAcrossPayloadsDoNotCrashSession() = runBlocking {
        val (handler, auth) = createHandler()
        val pair = openPipePair()
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(pair.serverIn, pair.serverOut, "test-null-strings", scope)
        }

        authenticateClient(pair, auth)

        // SUBMIT_JOB with null adapter_id and null input_parameters
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.SUBMIT_JOB,
                payload = gson.fromJson("""{"job_id":"j1","adapter_id":null,"input_parameters":null}""", com.google.gson.JsonElement::class.java)
            ),
            gson
        )
        val rej1 = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(rej1.kind).isEqualTo(MessageKind.JOB_REJECTED)

        // RPC_TUNNEL_OPEN with null tunnel_id
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.RPC_TUNNEL_OPEN,
                payload = gson.fromJson("""{"tunnel_id":null,"target_port":50052}""", com.google.gson.JsonElement::class.java)
            ),
            gson
        )
        val openErr = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, RpcTunnelOpenReplyPayload::class.java)
        assertThat(openErr.opened).isFalse()

        // RPC_TUNNEL_DATA with null data_base64 and null tunnel_id
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.RPC_TUNNEL_DATA,
                payload = gson.fromJson("""{"tunnel_id":"t1","data_base64":null}""", com.google.gson.JsonElement::class.java)
            ),
            gson
        )

        // PLUGIN_SYNC_BEGIN / CHUNK / COMPLETE / REMOVE with null plugin_id
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_BEGIN,
                payload = gson.fromJson("""{"plugin_id":null}""", com.google.gson.JsonElement::class.java)
            ),
            gson
        )
        val pBeginAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(pBeginAck.success).isFalse()

        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_CHUNK,
                payload = gson.fromJson("""{"plugin_id":null}""", com.google.gson.JsonElement::class.java)
            ),
            gson
        )
        val pChunkAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(pChunkAck.success).isFalse()

        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_SYNC_COMPLETE,
                payload = gson.fromJson("""{"plugin_id":null}""", com.google.gson.JsonElement::class.java)
            ),
            gson
        )
        // Suppressed because mid-chunk failed for pluginId=""!

        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(
                kind = MessageKind.PLUGIN_REMOVE,
                payload = gson.fromJson("""{"plugin_id":null}""", com.google.gson.JsonElement::class.java)
            ),
            gson
        )
        val pRemAck = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, PluginSyncAckPayload::class.java)
        assertThat(pRemAck.success).isFalse()

        // Session still alive
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 1L))),
            gson
        )
        val hb = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(hb.kind).isEqualTo(MessageKind.HEARTBEAT)

        FrameCodec.writeEnvelope(pair.clientOut, Envelope(kind = MessageKind.GOODBYE), gson)
        sessionJob.join()
        scope.cancel()
    }

    @Test
    fun testPersistentStreamReHelloIssuesNewChallengeAndRejectsUnauthenticatedHeartbeat() = runBlocking {
        val (handler, auth) = createHandler()
        val pair = openPipePair()
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(pair.serverIn, pair.serverOut, "test-rehello-unauth", scope)
        }

        // Client 1 authenticates and exchanges a heartbeat
        val challenge1 = authenticateClient(pair, auth, clientId = "host-1")
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 10L))),
            gson
        )
        val hb1 = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(hb1.kind).isEqualTo(MessageKind.HEARTBEAT)

        // Client 2 sends a fresh HELLO on the same persistent stream without GOODBYE
        val challenge2 = sendHelloAndReadChallenge(pair, clientId = "host-2")
        assertThat(challenge2.nonce).isNotEmpty()
        assertThat(challenge2.nonce).isNotEqualTo(challenge1.nonce)

        // Sending HEARTBEAT before authenticating with the new challenge must be rejected
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 20L))),
            gson
        )
        val reply = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(reply.kind).isEqualTo(MessageKind.JOB_ERROR)
        val err = gson.fromJson(reply.payload, JobErrorPayload::class.java)
        assertThat(err.errorCode).isEqualTo("UNAUTHENTICATED")

        sessionJob.join()
        var gotEof = false
        try {
            FrameCodec.readEnvelope(pair.clientIn, gson)
        } catch (_: EOFException) {
            gotEof = true
        }
        assertThat(gotEof).isTrue()
        scope.cancel()
    }

    @Test
    fun testPersistentStreamReHelloAllowsClient2ReauthAndCleansStaleState() = runBlocking {
        val (handler, auth) = createHandler()
        val pair = openPipePair()
        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(pair.serverIn, pair.serverOut, "test-rehello-reauth", scope)
        }

        // Start a local TCP server to verify stale tunnel cleanup on re-HELLO
        val targetServer = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        val targetPort = targetServer.localPort
        val acceptedSocketFuture = java.util.concurrent.CompletableFuture<java.net.Socket>()
        val acceptJob = scope.launch(Dispatchers.IO) {
            acceptedSocketFuture.complete(targetServer.accept())
        }

        // Client 1 authenticates, sends HEARTBEAT, opens a tunnel, and exits without GOODBYE
        val challenge1 = authenticateClient(pair, auth, clientId = "host-1")
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 11L))),
            gson
        )
        assertThat(FrameCodec.readEnvelope(pair.clientIn, gson).kind).isEqualTo(MessageKind.HEARTBEAT)

        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.RPC_TUNNEL_OPEN, payload = gson.toJsonTree(RpcTunnelOpenPayload("stale-tun", targetPort))),
            gson
        )
        val openReply = gson.fromJson(FrameCodec.readEnvelope(pair.clientIn, gson).payload, RpcTunnelOpenReplyPayload::class.java)
        assertThat(openReply.opened).isTrue()
        val serverSideTunnelSocket = acceptedSocketFuture.get()

        // Client 2 sends fresh HELLO on the same persistent stream without GOODBYE
        val challenge2 = sendHelloAndReadChallenge(pair, clientId = "host-2")
        assertThat(challenge2.nonce).isNotEmpty()
        assertThat(challenge2.nonce).isNotEqualTo(challenge1.nonce)

        // Client 2 authenticates with fresh AUTH_PROOF for challenge2 and exchanges HEARTBEAT
        submitAuthProof(pair, auth, challenge2, clientId = "host-2")
        FrameCodec.writeEnvelope(
            pair.clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 22L))),
            gson
        )
        val hb2 = FrameCodec.readEnvelope(pair.clientIn, gson)
        assertThat(hb2.kind).isEqualTo(MessageKind.HEARTBEAT)

        // Stale tunnel from client 1 should have been closed by re-HELLO cleanup
        assertThat(serverSideTunnelSocket.getInputStream().read()).isEqualTo(-1)

        FrameCodec.writeEnvelope(pair.clientOut, Envelope(kind = MessageKind.GOODBYE), gson)
        sessionJob.join()
        acceptJob.join()
        serverSideTunnelSocket.close()
        targetServer.close()
        scope.cancel()
    }
}
