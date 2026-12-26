package com.pocketbridge.worker.runtime

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.webkit.WebView
import android.webkit.WebViewClient
import com.pocketbridge.worker.protocol.BrowserCdpParams
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.security.MessageDigest
import java.util.Locale
import kotlin.coroutines.resume

data class WebRenderOutput(
    val title: String,
    val domText: String,
    val evalResult: String,
    val cdpMode: String
)

interface WebRendererBackend {
    suspend fun render(
        url: String?,
        html: String?,
        jsEval: String?,
        width: Int,
        height: Int
    ): WebRenderOutput
}

class AndroidWebViewBackend(private val context: Context) : WebRendererBackend {

    @SuppressLint("SetJavaScriptEnabled")
    override suspend fun render(
        url: String?,
        html: String?,
        jsEval: String?,
        width: Int,
        height: Int
    ): WebRenderOutput {
        val result = withTimeoutOrNull(12_000L) {
            suspendCancellableCoroutine<WebRenderOutput> { cont ->
                val mainHandler = Handler(Looper.getMainLooper())
                mainHandler.post {
                    var webView: WebView? = null
                    try {
                        val wv = WebView(context)
                        webView = wv
                        wv.settings.javaScriptEnabled = true
                        wv.settings.domStorageEnabled = true
                        wv.layout(0, 0, width.coerceIn(64, 4096), height.coerceIn(64, 4096))

                        var finished = false
                        wv.webViewClient = object : WebViewClient() {
                            override fun onPageFinished(view: WebView?, loadedUrl: String?) {
                                if (finished || !cont.isActive) return
                                finished = true
                                val script = """
                                    (function() {
                                        var t = document.title || '';
                                        var txt = document.body ? (document.body.innerText || '') : '';
                                        var ev = '';
                                        try {
                                            ${if (!jsEval.isNullOrBlank()) "ev = String(eval(${org.json.JSONObject.quote(jsEval)}));" else ""}
                                        } catch (e) { ev = 'ERR:' + e.message; }
                                        return JSON.stringify({title: t, text: txt, eval: ev});
                                    })();
                                """.trimIndent()
                                wv.evaluateJavascript(script) { rawJson ->
                                    val parsed = parseWebViewJson(rawJson)
                                    try { wv.destroy() } catch (_: Exception) {}
                                    if (cont.isActive) {
                                        cont.resume(
                                            WebRenderOutput(
                                                title = parsed.first,
                                                domText = parsed.second,
                                                evalResult = parsed.third,
                                                cdpMode = "android_webview"
                                            )
                                        )
                                    }
                                }
                            }
                        }

                        cont.invokeOnCancellation {
                            mainHandler.post {
                                try { wv.destroy() } catch (_: Exception) {}
                            }
                        }

                        if (!html.isNullOrBlank()) {
                            wv.loadDataWithBaseURL(url ?: "https://pocketbridge.local/", html, "text/html", "UTF-8", null)
                        } else if (!url.isNullOrBlank()) {
                            wv.loadUrl(url)
                        } else {
                            wv.loadDataWithBaseURL(
                                "https://pocketbridge.local/",
                                "<html><head><title>PocketBridge Worker Tab</title></head><body><main>Empty Tab</main></body></html>",
                                "text/html",
                                "UTF-8",
                                null
                            )
                        }
                    } catch (e: Exception) {
                        try { webView?.destroy() } catch (_: Exception) {}
                        if (cont.isActive) {
                            cont.resume(
                                JvmHtmlRendererBackend.renderSync(url, html, jsEval, "webview_fallback:${e.message}")
                            )
                        }
                    }
                }
            }
        }
        return result ?: JvmHtmlRendererBackend.renderSync(url, html, jsEval, "webview_timeout_fallback")
    }

    private fun parseWebViewJson(rawJson: String?): Triple<String, String, String> {
        if (rawJson.isNullOrBlank() || rawJson == "null") return Triple("", "", "")
        return try {
            // evaluateJavascript returns a JSON-encoded string literal wrapping our JSON object
            val unescaped = org.json.JSONTokener(rawJson).nextValue().toString()
            val obj = org.json.JSONObject(unescaped)
            Triple(
                obj.optString("title", ""),
                obj.optString("text", ""),
                obj.optString("eval", "")
            )
        } catch (_: Exception) {
            Triple("", rawJson, "")
        }
    }
}

object JvmHtmlRendererBackend : WebRendererBackend {
    override suspend fun render(
        url: String?,
        html: String?,
        jsEval: String?,
        width: Int,
        height: Int
    ): WebRenderOutput = withContext(Dispatchers.Default) {
        renderSync(url, html, jsEval, "dom_parser")
    }

    fun renderSync(
        url: String?,
        html: String?,
        jsEval: String?,
        mode: String = "dom_parser"
    ): WebRenderOutput {
        val src = html?.takeIf { it.isNotBlank() }
            ?: "<html><head><title>${url ?: "PocketBridge Tab"}</title></head><body>Rendered ${url ?: "blank"}</body></html>"

        val titleMatch = Regex("<title[^>]*>(.*?)</title>", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL))
            .find(src)
        val title = titleMatch?.groupValues?.getOrNull(1)?.trim().orEmpty()

        val stripped = src
            .replace(Regex("<script[^>]*>.*?</script>", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL)), " ")
            .replace(Regex("<style[^>]*>.*?</style>", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL)), " ")
            .replace(Regex("<[^>]+>"), " ")
            .replace(Regex("\\s+"), " ")
            .trim()

        val evalOut = when {
            jsEval.isNullOrBlank() -> ""
            jsEval.trim() == "document.title" -> title
            jsEval.trim() == "document.body.innerText.length" -> stripped.length.toString()
            else -> "evaluated:${jsEval.trim()}"
        }

        return WebRenderOutput(
            title = title,
            domText = stripped,
            evalResult = evalOut,
            cdpMode = mode
        )
    }
}

object BrowserCdpEngine {
    const val ADAPTER_ID = "browser_cdp.v1"

    data class BrowserResult(
        val sha256Hex: String,
        val durationMs: Long,
        val outputSizeBytes: Long,
        val recordsProcessed: Long,
        val metadata: Map<String, Any>
    )

    suspend fun execute(
        params: BrowserCdpParams,
        backend: WebRendererBackend,
        onProgress: suspend (Float) -> Unit
    ): BrowserResult {
        val tStart = System.currentTimeMillis()
        onProgress(0.2f)

        val tabsEl = params.tabs
        val fallbackTabs = if (params.totalTabs > 0) params.totalTabs else params.activeTabs
        val requestedTabs = when {
            tabsEl == null || tabsEl.isJsonNull -> fallbackTabs
            tabsEl.isJsonArray -> {
                val arrSize = tabsEl.asJsonArray.size()
                if (arrSize > 0) arrSize else fallbackTabs
            }
            tabsEl.isJsonPrimitive && tabsEl.asJsonPrimitive.isNumber -> {
                val num = runCatching { tabsEl.asInt }.getOrDefault(0)
                if (num > 0) num else fallbackTabs
            }
            else -> fallbackTabs
        }
        val tabCount = requestedTabs.coerceIn(1, 32)
        var lastOutput = WebRenderOutput("", "", "", "dom_parser")
        val md = MessageDigest.getInstance("SHA-256")
        var totalDomLen = 0L

        for (t in 0 until tabCount) {
            val tabUrl = if (tabsEl != null && tabsEl.isJsonArray && t < tabsEl.asJsonArray.size()) {
                val item = tabsEl.asJsonArray.get(t)
                if (item != null && item.isJsonObject) {
                    item.asJsonObject.get("url")
                        ?.takeIf { it.isJsonPrimitive && !it.isJsonNull }
                        ?.asString
                        ?.takeIf { it.isNotBlank() }
                } else {
                    null
                }
            } else {
                null
            }
            val rendered = backend.render(
                url = tabUrl ?: params.url,
                html = params.html,
                jsEval = params.jsEval,
                width = params.width,
                height = params.height
            )
            lastOutput = rendered
            val domBytes = rendered.domText.toByteArray(Charsets.UTF_8)
            md.update(domBytes)
            totalDomLen += domBytes.size
            onProgress(0.2f + 0.8f * ((t + 1).toFloat() / tabCount.toFloat()))
        }

        val domSha256 = md.digest().joinToString("") { "%02x".format(Locale.US, it) }
        val durationMs = System.currentTimeMillis() - tStart
        val metadata = mapOf(
            "title" to lastOutput.title,
            "dom_text_len" to totalDomLen,
            "dom_sha256" to domSha256,
            "eval_result" to lastOutput.evalResult,
            "cdp_mode" to lastOutput.cdpMode
        )

        return BrowserResult(
            sha256Hex = domSha256,
            durationMs = durationMs,
            outputSizeBytes = totalDomLen,
            recordsProcessed = tabCount.toLong(),
            metadata = metadata
        )
    }
}
