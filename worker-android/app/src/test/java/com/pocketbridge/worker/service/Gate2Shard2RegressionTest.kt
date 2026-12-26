package com.pocketbridge.worker.service

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import com.pocketbridge.worker.plugin.WorkerPluginManager
import com.pocketbridge.worker.protocol.AuthChallengePayload
import com.pocketbridge.worker.protocol.AuthProofPayload
import com.pocketbridge.worker.protocol.AuthResultPayload
import com.pocketbridge.worker.protocol.BrowserCdpParams
import com.pocketbridge.worker.protocol.Envelope
import com.pocketbridge.worker.protocol.FrameCodec
import com.pocketbridge.worker.protocol.HeartbeatPayload
import com.pocketbridge.worker.protocol.HelloPayload
import com.pocketbridge.worker.protocol.MessageKind
import com.pocketbridge.worker.protocol.RpcControlReplyPayload
import com.pocketbridge.worker.runtime.BrowserCdpEngine
import com.pocketbridge.worker.runtime.EncodedVideoOutput
import com.pocketbridge.worker.runtime.JvmHtmlRendererBackend
import com.pocketbridge.worker.runtime.MediaCodecBackend
import com.pocketbridge.worker.runtime.RpcServerBackend
import com.pocketbridge.worker.runtime.TaskRuntime
import com.pocketbridge.worker.runtime.WebRenderOutput
import com.pocketbridge.worker.runtime.WebRendererBackend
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
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.PipedInputStream
import java.io.PipedOutputStream

class Gate2Shard2RegressionTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    private val gson = Gson()

    private fun openPipePair(): Pair<Pair<DataOutputStream, DataInputStream>, Pair<PipedInputStream, PipedOutputStream>> {
        val c2sOut = PipedOutputStream()
        val c2sIn = PipedInputStream(c2sOut, 128 * 1024)
        val s2cOut = PipedOutputStream()
        val s2cIn = PipedInputStream(s2cOut, 128 * 1024)
        return (DataOutputStream(c2sOut) to DataInputStream(s2cIn)) to (c2sIn to s2cOut)
    }

    private fun createHandler(): Pair<WorkerSessionHandler, WorkerAuthManager> {
        val auth = WorkerAuthManager(InMemoryPeerStore())
        val rpc = object : RpcServerBackend {
            override fun start(nativeLibDir: String?, port: Int, threads: Int) =
                RpcControlReplyPayload("running", port, 1_000_000L)
            override fun stop() = RpcControlReplyPayload("stopped", 50052, 1_000_000L)
            override fun status() = RpcControlReplyPayload("stopped", 50052, 1_000_000L)
            override fun activePort() = 50052
        }
        val media = object : MediaCodecBackend {
            override fun encodeFrames(width: Int, height: Int, frameCount: Int, startFrame: Int, codec: String) =
                EncodedVideoOutput(byteArrayOf(1, 2, 3), codec, "annexb", frameCount)
        }
        val handler = WorkerSessionHandler(
            authManager = auth,
            pluginManager = WorkerPluginManager(overrideBaseDir = tempFolder.newFolder()),
            taskRuntime = TaskRuntime(),
            rpcBackend = rpc,
            webRendererBackend = JvmHtmlRendererBackend,
            mediaCodecBackend = media,
            nativeLibDir = null,
            requireAuth = true,
            agentVersion = "1.0.0",
            heartbeatProvider = { HeartbeatPayload(uptimeMs = 100L) }
        )
        return handler to auth
    }

    private fun authenticate(clientOut: DataOutputStream, clientIn: DataInputStream, auth: WorkerAuthManager) {
        FrameCodec.writeEnvelope(
            clientOut,
            Envelope(
                kind = MessageKind.HELLO,
                payload = gson.toJsonTree(HelloPayload(agentName = "host", agentVersion = "1.0.0", role = "host", clientId = "c1"))
            ),
            gson
        )
        FrameCodec.readEnvelope(clientIn, gson)
        val challenge = gson.fromJson(FrameCodec.readEnvelope(clientIn, gson).payload, AuthChallengePayload::class.java)
        val kPair = WorkerAuthManager.derivePairingKey(auth.getActivePairingCode())
        val proofHex = WorkerAuthManager.bytesToHex(
            WorkerAuthManager.hmacSha256(kPair, (challenge.nonce + "c1" + auth.workerId).toByteArray(Charsets.UTF_8))
        )
        FrameCodec.writeEnvelope(
            clientOut,
            Envelope(
                kind = MessageKind.AUTH_PROOF,
                payload = gson.toJsonTree(AuthProofPayload("c1", "a".repeat(64), "pairing_code", proofHex))
            ),
            gson
        )
        val res = gson.fromJson(FrameCodec.readEnvelope(clientIn, gson).payload, AuthResultPayload::class.java)
        assertThat(res.authenticated).isTrue()
    }

    /**
     * Regression Bug 3:
     * Missing/null `job_id` in SUBMIT_JOB or `tunnel_id` in RPC_TUNNEL_DATA / RPC_TUNNEL_CLOSE
     * must not throw an unhandled NullPointerException that crashes the session loop;
     * subsequent valid HEARTBEAT must still succeed.
     */
    @Test
    fun regression_missingRequiredJsonIdsDoNotCrashSessionWithNpe() = runBlocking {
        val (handler, auth) = createHandler()
        val (clientPair, serverPair) = openPipePair()
        val (clientOut, clientIn) = clientPair
        val (serverIn, serverOut) = serverPair

        val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())
        val sessionJob = scope.launch {
            handler.handleSession(serverIn, serverOut, "test-null-ids", scope)
        }

        authenticate(clientOut, clientIn, auth)

        // 1. SUBMIT_JOB missing job_id
        val badSubmit = gson.fromJson("""{"adapter_id":"chunk_transform.v1","input_parameters":{}}""", com.google.gson.JsonElement::class.java)
        FrameCodec.writeEnvelope(clientOut, Envelope(kind = MessageKind.SUBMIT_JOB, payload = badSubmit), gson)

        // Expect JOB_ERROR / JOB_REJECTED, NOT silent session crash
        val errOrRej = FrameCodec.readEnvelope(clientIn, gson)
        assertThat(errOrRej.kind).isAnyOf(MessageKind.JOB_ERROR, MessageKind.JOB_REJECTED)

        // 2. RPC_TUNNEL_DATA and RPC_TUNNEL_CLOSE missing tunnel_id must not crash session
        val badData = gson.fromJson("""{"data_base64":"QQ=="}""", com.google.gson.JsonElement::class.java)
        FrameCodec.writeEnvelope(clientOut, Envelope(kind = MessageKind.RPC_TUNNEL_DATA, payload = badData), gson)
        val badClose = gson.fromJson("""{}""", com.google.gson.JsonElement::class.java)
        FrameCodec.writeEnvelope(clientOut, Envelope(kind = MessageKind.RPC_TUNNEL_CLOSE, payload = badClose), gson)

        // 3. Session must remain alive and answer HEARTBEAT
        FrameCodec.writeEnvelope(
            clientOut,
            Envelope(kind = MessageKind.HEARTBEAT, payload = gson.toJsonTree(HeartbeatPayload(uptimeMs = 1L))),
            gson
        )
        val hb = FrameCodec.readEnvelope(clientIn, gson)
        assertThat(hb.kind).isEqualTo(MessageKind.HEARTBEAT)

        FrameCodec.writeEnvelope(clientOut, Envelope(kind = MessageKind.GOODBYE), gson)
        sessionJob.join()
        scope.cancel()
    }

    /**
     * Regression Bug 4:
     * Host `partition_workload("browser_cdp.v1", ...)` and `cli/run.rs` / `tui/mod.rs` send
     * `{"total_tabs": 6, "active_tabs": 0}` (without `tabs`). `BrowserCdpEngine` ignores
     * `total_tabs` and uses `active_tabs` (clamped to 1), rendering 1 tab instead of 6.
     */
    @Test
    fun regression_browserCdpHonorsTotalTabsWhenTabsArrayAbsent() = runBlocking {
        var renderCalls = 0
        val backend = object : WebRendererBackend {
            override suspend fun render(url: String?, html: String?, jsEval: String?, width: Int, height: Int): WebRenderOutput {
                renderCalls++
                return WebRenderOutput("Title", "Body", "", "fake")
            }
        }
        val params = gson.fromJson(
            """{"html":"<title>T</title><body>Hi</body>","width":1280,"height":720,"total_tabs":6,"active_tabs":0}""",
            BrowserCdpParams::class.java
        )
        val res = BrowserCdpEngine.execute(params, backend, onProgress = {})
        assertThat(renderCalls).isEqualTo(6)
        assertThat(res.recordsProcessed).isEqualTo(6L)
    }
}
