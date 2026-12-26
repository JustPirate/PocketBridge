package com.pocketbridge.worker.runtime

import com.google.common.truth.Truth.assertThat
import com.google.gson.Gson
import com.google.gson.JsonPrimitive
import com.pocketbridge.worker.protocol.AiWhisperParams
import com.pocketbridge.worker.protocol.BrowserCdpParams
import com.pocketbridge.worker.protocol.DistributedRenderParams
import com.pocketbridge.worker.protocol.DistributedRenderTileCoords
import com.pocketbridge.worker.protocol.LlmModelParams
import com.pocketbridge.worker.protocol.MediaFfmpegParams
import com.pocketbridge.worker.protocol.PhoneClusterParams
import com.pocketbridge.worker.protocol.RpcControlPayload
import com.pocketbridge.worker.protocol.RpcControlReplyPayload
import kotlinx.coroutines.runBlocking
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Base64

class RoadmapEnginesTest {

    @Test
    fun testDistributedRenderingEngineProducesDeterministicDistinctTiles() = runBlocking {
        val t0 = DistributedRenderingEngine.execute(
            DistributedRenderParams(
                backend = "blender",
                width = 64,
                height = 64,
                pixelFormat = "rgba8",
                tile = DistributedRenderTileCoords(0, 0, 32, 32, 0, 4)
            ),
            onProgress = {}
        )
        val t1 = DistributedRenderingEngine.execute(
            DistributedRenderParams(
                backend = "blender",
                width = 64,
                height = 64,
                pixelFormat = "rgba8",
                tile = DistributedRenderTileCoords(32, 0, 32, 32, 1, 4)
            ),
            onProgress = {}
        )

        assertThat(t0.bytes.size).isEqualTo(32 * 32 * 4)
        assertThat(t1.bytes.size).isEqualTo(32 * 32 * 4)
        assertThat(t0.sha256Hex).hasLength(64)
        assertThat(t0.sha256Hex).isNotEqualTo(t1.sha256Hex)
        assertThat(t0.metadata["tile_index"]).isEqualTo(0)
        assertThat(t1.metadata["tile_index"]).isEqualTo(1)
    }

    @Test
    fun testLlmLlamaEngineAndRpcControl() = runBlocking {
        val fakeBackend = object : RpcServerBackend {
            var running = false
            override fun start(nativeLibDir: String?, port: Int, threads: Int): RpcControlReplyPayload {
                running = true
                return RpcControlReplyPayload("running", port, 2_000_000_000L)
            }
            override fun stop(): RpcControlReplyPayload {
                running = false
                return RpcControlReplyPayload("stopped", 50052, 2_000_000_000L)
            }
            override fun status(): RpcControlReplyPayload {
                return RpcControlReplyPayload(if (running) "running" else "stopped", 50052, 2_000_000_000L)
            }
            override fun activePort(): Int = 50052
        }

        val startReply = LlmLlamaEngine.handleRpcControl(RpcControlPayload("start", 4, 50052), null, fakeBackend)
        assertThat(startReply.status).isEqualTo("running")

        val res = LlmLlamaEngine.execute(
            LlmModelParams(model = "qwen2.5-3b", prompt = "hello distributed rpc", tokens = 32, layers = 16),
            nativeLibDir = null,
            backend = fakeBackend,
            onProgress = {}
        )
        assertThat(res.sha256Hex).hasLength(64)
        assertThat(res.tokensGenerated).isEqualTo(32L)
        assertThat(res.metadata["tokens_generated"]).isEqualTo(32L)
        assertThat(res.metadata["rpc_status"]).isEqualTo("running")

        val realMissing = ProcessRpcServerBackend().start("/nonexistent/native/dir", 50052, 2)
        assertThat(realMissing.status).isEqualTo("error")
        assertThat(realMissing.error).contains("libggml_rpc_server.so")
    }

    @Test
    fun testAiWhisperEngineMelSpectrogramFromPcmAndSynthetic() = runBlocking {
        // Test with caller-supplied 16kHz PCM float32
        val pcmSamples = FloatArray(1600) { i -> kotlin.math.sin(2.0 * Math.PI * 440.0 * i / 16000.0).toFloat() }
        val bb = ByteBuffer.allocate(pcmSamples.size * 4).order(ByteOrder.LITTLE_ENDIAN)
        pcmSamples.forEach { bb.putFloat(it) }
        val b64 = Base64.getEncoder().encodeToString(bb.array())

        val res = AiWhisperEngine.execute(
            AiWhisperParams(pcmF32B64 = b64, sampleRate = 16000, language = "en"),
            onProgress = {}
        )
        assertThat(res.framesProcessed).isGreaterThan(0L)
        assertThat(res.sha256Hex).hasLength(64)
        assertThat(res.metadata["mel_bands"]).isEqualTo(80)
        assertThat(res.metadata["feature_sha256"]).isEqualTo(res.sha256Hex)
        assertThat(res.metadata["transcript"].toString()).contains("whisper")

        val synRes = AiWhisperEngine.execute(
            AiWhisperParams(samplesCount = 3200, sampleRate = 16000, language = "en"),
            onProgress = {}
        )
        assertThat(synRes.framesProcessed).isGreaterThan(res.framesProcessed)
    }

    @Test
    fun testBrowserCdpEngineWithFakeAndJvmHtmlBackend() = runBlocking {
        var fakeCalled = false
        val fakeBackend = object : WebRendererBackend {
            override suspend fun render(
                url: String?,
                html: String?,
                jsEval: String?,
                width: Int,
                height: Int
            ): WebRenderOutput {
                fakeCalled = true
                return WebRenderOutput(
                    title = "Fake Title",
                    domText = "Fake DOM content for $url",
                    evalResult = "42",
                    cdpMode = "fake_webview"
                )
            }
        }

        val fakeRes = BrowserCdpEngine.execute(
            BrowserCdpParams(url = "https://example.org", jsEval = "1+41", tabs = JsonPrimitive(2)),
            backend = fakeBackend,
            onProgress = {}
        )
        assertThat(fakeCalled).isTrue()
        assertThat(fakeRes.metadata["title"]).isEqualTo("Fake Title")
        assertThat(fakeRes.metadata["eval_result"]).isEqualTo("42")
        assertThat(fakeRes.metadata["cdp_mode"]).isEqualTo("fake_webview")
        assertThat(fakeRes.sha256Hex).hasLength(64)

        val htmlRes = BrowserCdpEngine.execute(
            BrowserCdpParams(
                html = "<html><head><title>PocketBridge DOM</title></head><body><h1>Hello Worker</h1></body></html>",
                jsEval = "document.title",
                tabs = JsonPrimitive(1)
            ),
            backend = JvmHtmlRendererBackend,
            onProgress = {}
        )
        assertThat(htmlRes.metadata["title"]).isEqualTo("PocketBridge DOM")
        assertThat(htmlRes.metadata["eval_result"]).isEqualTo("PocketBridge DOM")
        assertThat(htmlRes.outputSizeBytes).isGreaterThan(0L)
    }

    @Test
    fun testMediaFfmpegEngineWithFakeMediaCodecBackend() = runBlocking {
        val fakeCodec = object : MediaCodecBackend {
            override fun encodeFrames(
                width: Int,
                height: Int,
                frameCount: Int,
                startFrame: Int,
                codec: String
            ): EncodedVideoOutput {
                assertThat(width).isEqualTo(1280)
                assertThat(height).isEqualTo(720)
                assertThat(frameCount).isEqualTo(10)
                val data = ByteArray(frameCount * 64) { (it % 251).toByte() }
                return EncodedVideoOutput(
                    bitstream = data,
                    codec = codec,
                    containerFormat = "annexb",
                    framesEncoded = frameCount
                )
            }
        }

        val res = MediaFfmpegEngine.execute(
            MediaFfmpegParams(resolution = "720p", startFrame = 0, endFrame = 9, codec = "h264"),
            backend = fakeCodec,
            onProgress = {}
        )
        assertThat(res.framesEncoded).isEqualTo(10)
        assertThat(res.bitstream.size).isEqualTo(640)
        assertThat(res.sha256Hex).hasLength(64)
        assertThat(res.metadata["codec"]).isEqualTo("h264")
        assertThat(res.metadata["container_format"]).isEqualTo("annexb")
        assertThat(res.metadata["bitstream_sha256"]).isEqualTo(res.sha256Hex)
    }

    @Test
    fun testPhoneClusterEngineMultiChunkAggregation() = runBlocking {
        val res = PhoneClusterEngine.execute(
            PhoneClusterParams(
                subAdapter = "chunk_transform.v1",
                records = 1000L,
                chunksCount = 4L,
                seed = 0x12345678L,
                nodes = 3L
            ),
            onProgress = {}
        )
        assertThat(res.recordsProcessed).isEqualTo(1000L)
        assertThat(res.sha256Hex).hasLength(64)
        assertThat(res.metadata["workers_used"]).isEqualTo(3)
        assertThat(res.metadata["chunks_completed"]).isEqualTo(4)
        assertThat(res.metadata["failover_events"]).isEqualTo(0)
        assertThat(res.metadata["aggregated_sha256"]).isEqualTo(res.sha256Hex)
    }

    @Test
    fun testBrowserCdpParamsDeserializesTabsArrayAndExecutesCleanly() = runBlocking {
        val gson = Gson()
        val json = """{"url":null,"width":1280,"height":720,"tabs":[{"id":0,"url":"https://example.com"},{"id":1,"url":"https://example.org"}]}"""
        val params = gson.fromJson(json, BrowserCdpParams::class.java)
        val renderedUrls = mutableListOf<String?>()
        val backend = object : WebRendererBackend {
            override suspend fun render(
                url: String?,
                html: String?,
                jsEval: String?,
                width: Int,
                height: Int
            ): WebRenderOutput {
                renderedUrls.add(url)
                return WebRenderOutput("Title $url", "DOM $url", "", "fake_webview")
            }
        }

        val res = BrowserCdpEngine.execute(params, backend = backend, onProgress = {})
        assertThat(res.recordsProcessed).isEqualTo(2L)
        assertThat(renderedUrls).containsExactly("https://example.com", "https://example.org").inOrder()
        assertThat(res.sha256Hex).hasLength(64)
    }

    @Test
    fun testExplicitJsonNullFieldsInParamsDoNotThrowNpe() = runBlocking {
        val gson = Gson()

        val mediaParams = gson.fromJson(
            """{"codec":null,"resolution":null,"frame_count":4,"width":64,"height":64}""",
            MediaFfmpegParams::class.java
        )
        val fakeCodec = object : MediaCodecBackend {
            override fun encodeFrames(
                width: Int,
                height: Int,
                frameCount: Int,
                startFrame: Int,
                codec: String
            ): EncodedVideoOutput = EncodedVideoOutput(byteArrayOf(1, 2, 3), codec, "annexb", frameCount)
        }
        val mediaRes = MediaFfmpegEngine.execute(mediaParams, fakeCodec, onProgress = {})
        assertThat(mediaRes.metadata["codec"]).isEqualTo("h264")
        assertThat(mediaRes.framesEncoded).isEqualTo(4)

        val llmParams = gson.fromJson(
            """{"model":null,"prompt":null,"tokens":8,"layers":2}""",
            LlmModelParams::class.java
        )
        val fakeRpc = object : RpcServerBackend {
            override fun start(nativeLibDir: String?, port: Int, threads: Int) =
                RpcControlReplyPayload("running", port, 1_000_000L)
            override fun stop() = RpcControlReplyPayload("stopped", 50052, 1_000_000L)
            override fun status() = RpcControlReplyPayload("stopped", 50052, 1_000_000L)
            override fun activePort() = 50052
        }
        val ctrlNullAction = gson.fromJson("""{"action":null,"port":50052}""", RpcControlPayload::class.java)
        assertThat(LlmLlamaEngine.handleRpcControl(ctrlNullAction, null, fakeRpc).status).isEqualTo("stopped")
        val llmRes = LlmLlamaEngine.execute(llmParams, null, fakeRpc, onProgress = {})
        assertThat(llmRes.sha256Hex).hasLength(64)

        val renderParams = gson.fromJson(
            """{"backend":null,"scene_path":null,"pixel_format":null,"width":16,"height":16}""",
            DistributedRenderParams::class.java
        )
        val renderRes = DistributedRenderingEngine.execute(renderParams, onProgress = {})
        assertThat(renderRes.bytes.size).isEqualTo(16 * 16 * 4)

        val whisperParams = gson.fromJson(
            """{"model":null,"language":null,"samples_count":512,"sample_rate":16000}""",
            AiWhisperParams::class.java
        )
        val whisperRes = AiWhisperEngine.execute(whisperParams, onProgress = {})
        assertThat(whisperRes.sha256Hex).hasLength(64)

        val clusterParams = gson.fromJson(
            """{"sub_adapter":null,"records":100,"chunks_count":2}""",
            PhoneClusterParams::class.java
        )
        val clusterRes = PhoneClusterEngine.execute(clusterParams, onProgress = {})
        assertThat(clusterRes.recordsProcessed).isEqualTo(100L)
    }

    @Test
    fun testBrowserCdpEngineEmptyTabsArrayUsesTotalTabsAndFallsBackToActiveTabs() = runBlocking {
        val gson = Gson()
        var renderCalls = 0
        val backend = object : WebRendererBackend {
            override suspend fun render(
                url: String?,
                html: String?,
                jsEval: String?,
                width: Int,
                height: Int
            ): WebRenderOutput {
                renderCalls++
                return WebRenderOutput("T", "D", "", "fake")
            }
        }

        // Empty tabs array with total_tabs=6 and active_tabs=0 -> 6 tabs
        val emptyTabsParams = gson.fromJson(
            """{"tabs":[],"total_tabs":6,"active_tabs":0}""",
            BrowserCdpParams::class.java
        )
        val res1 = BrowserCdpEngine.execute(emptyTabsParams, backend, onProgress = {})
        assertThat(renderCalls).isEqualTo(6)
        assertThat(res1.recordsProcessed).isEqualTo(6L)

        // total_tabs <= 0 falls back to active_tabs=3
        renderCalls = 0
        val fallbackActiveParams = gson.fromJson(
            """{"total_tabs":0,"active_tabs":3}""",
            BrowserCdpParams::class.java
        )
        val res2 = BrowserCdpEngine.execute(fallbackActiveParams, backend, onProgress = {})
        assertThat(renderCalls).isEqualTo(3)
        assertThat(res2.recordsProcessed).isEqualTo(3L)

        // Both <= 0 clamped to 1
        renderCalls = 0
        val clampedParams = gson.fromJson(
            """{"total_tabs":0,"active_tabs":0}""",
            BrowserCdpParams::class.java
        )
        val res3 = BrowserCdpEngine.execute(clampedParams, backend, onProgress = {})
        assertThat(renderCalls).isEqualTo(1)
        assertThat(res3.recordsProcessed).isEqualTo(1L)
    }
}
