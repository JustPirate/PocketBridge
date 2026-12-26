use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::traits::{AdapterExecutionResult, VerificationMode, WorkloadAdapter};
use crate::browser::{BrowserRendererRouter, BrowserTabDescriptor};
use crate::error::PocketBridgeError;

pub const BROWSER_CDP_ADAPTER_ID: &str = "browser_cdp.v1";

fn default_width() -> u32 {
    1280
}

fn default_height() -> u32 {
    720
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserCdpParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub js_eval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cdp_ws_url: Option<String>,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tabs: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tabs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tabs: Option<u32>,
}

impl Default for BrowserCdpParams {
    fn default() -> Self {
        Self {
            url: None,
            html: None,
            js_eval: None,
            cdp_ws_url: None,
            width: default_width(),
            height: default_height(),
            tabs: None,
            total_tabs: None,
            active_tabs: None,
        }
    }
}

pub struct BrowserCdpAdapter;

impl WorkloadAdapter for BrowserCdpAdapter {
    fn adapter_id(&self) -> &'static str {
        BROWSER_CDP_ADAPTER_ID
    }

    fn description(&self) -> &'static str {
        "Headless browser tab routing, RFC 6455 CDP WebSocket bridge, and local HTML/DOM extraction"
    }

    fn verification_mode(&self) -> VerificationMode {
        VerificationMode::SemanticStructural
    }

    fn validate_params(&self, params: &serde_json::Value) -> Result<(), PocketBridgeError> {
        let parsed: BrowserCdpParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid BrowserCdpParams: {e}"))
        })?;

        if parsed.width < 64 || parsed.width > 7680 || parsed.height < 64 || parsed.height > 4320 {
            return Err(PocketBridgeError::AdapterError(format!(
                "Viewport {}x{} out of valid bounds (64..7680 x 64..4320)",
                parsed.width, parsed.height
            )));
        }

        if let Some(ref ws) = parsed.cdp_ws_url {
            if !(ws.starts_with("ws://") || ws.starts_with("http://")) {
                return Err(PocketBridgeError::AdapterError(format!(
                    "Unsupported CDP endpoint URL '{}': expected ws:// or http://",
                    ws
                )));
            }
        }
        Ok(())
    }

    fn estimate_payload_sizes(
        &self,
        params: &serde_json::Value,
    ) -> Result<(usize, usize), PocketBridgeError> {
        let parsed: BrowserCdpParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid BrowserCdpParams: {e}"))
        })?;
        let in_bytes = parsed
            .html
            .as_ref()
            .map(|h| h.len())
            .or_else(|| parsed.url.as_ref().map(|u| u.len()))
            .unwrap_or(128);
        let out_bytes = (in_bytes / 2).max(128);
        Ok((in_bytes, out_bytes))
    }

    fn execute_local(
        &self,
        params: &serde_json::Value,
    ) -> Result<AdapterExecutionResult, PocketBridgeError> {
        let parsed: BrowserCdpParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid BrowserCdpParams: {e}"))
        })?;
        self.validate_params(params)?;

        let t_start = Instant::now();

        // Route tab descriptors via BrowserRendererRouter if provided
        let (host_tabs, worker_tabs) = route_param_tabs(&parsed);
        let (ram_saved_bytes, ram_saved_pct) =
            BrowserRendererRouter::calculate_ram_savings(&host_tabs, &worker_tabs);

        let (title, dom_text, eval_result, cdp_mode) = if let Some(ref cdp_url) = parsed.cdp_ws_url
        {
            run_async_blocking(execute_cdp_websocket(
                cdp_url.clone(),
                parsed.url.clone(),
                parsed.html.clone(),
                parsed.js_eval.clone(),
            ))?
        } else {
            render_local_html_dom(
                parsed.url.as_deref(),
                parsed.html.as_deref(),
                parsed.js_eval.as_deref(),
                parsed.width,
                parsed.height,
            )
        };

        let mut hasher = Sha256::new();
        hasher.update(dom_text.as_bytes());
        let dom_sha256 = format!("{:x}", hasher.finalize());
        let dom_text_len = dom_text.len();
        let duration_ms = t_start.elapsed().as_secs_f64() * 1000.0;

        Ok(AdapterExecutionResult {
            adapter_id: BROWSER_CDP_ADAPTER_ID.to_string(),
            status: "succeeded".to_string(),
            duration_ms,
            bytes_processed: dom_text_len,
            output_sha256: dom_sha256.clone(),
            summary: format!(
                "Rendered '{}' ({} DOM bytes, mode={}, host_tabs={}, worker_tabs={}) in {:.2} ms",
                title,
                dom_text_len,
                cdp_mode,
                host_tabs.len(),
                worker_tabs.len(),
                duration_ms
            ),
            metadata: Some(serde_json::json!({
                "title": title,
                "dom_text_len": dom_text_len,
                "dom_sha256": dom_sha256,
                "eval_result": eval_result,
                "cdp_mode": cdp_mode,
                "host_tabs": host_tabs.len(),
                "worker_tabs": worker_tabs.len(),
                "ram_saved_bytes": ram_saved_bytes,
                "ram_saved_pct": ram_saved_pct,
            })),
        })
    }
}

fn route_param_tabs(
    params: &BrowserCdpParams,
) -> (Vec<BrowserTabDescriptor>, Vec<BrowserTabDescriptor>) {
    if let Some(ref tabs_val) = params.tabs {
        if let Ok(descs) = serde_json::from_value::<Vec<BrowserTabDescriptor>>(tabs_val.clone()) {
            return BrowserRendererRouter::route_tabs(&descs);
        }
        if let Some(count) = tabs_val.as_u64() {
            let total = count.clamp(1, 64) as u32;
            let active = params.active_tabs.unwrap_or(1).min(total);
            let synthetic = build_synthetic_tabs(total, active, params.url.as_deref());
            return BrowserRendererRouter::route_tabs(&synthetic);
        }
    }

    if let Some(total) = params.total_tabs {
        let total_clamped = total.clamp(1, 64);
        let active = params.active_tabs.unwrap_or(1).min(total_clamped);
        let synthetic = build_synthetic_tabs(total_clamped, active, params.url.as_deref());
        return BrowserRendererRouter::route_tabs(&synthetic);
    }

    let single = vec![BrowserTabDescriptor {
        tab_id: 1,
        title: "Active Tab".to_string(),
        url: params
            .url
            .clone()
            .unwrap_or_else(|| "https://pocketbridge.local/".to_string()),
        is_active: true,
        is_audible: false,
        memory_estimate_bytes: 64 * 1024 * 1024,
    }];
    BrowserRendererRouter::route_tabs(&single)
}

fn build_synthetic_tabs(
    total: u32,
    active_count: u32,
    base_url: Option<&str>,
) -> Vec<BrowserTabDescriptor> {
    (0..total)
        .map(|i| BrowserTabDescriptor {
            tab_id: i + 1,
            title: format!("Tab {}", i + 1),
            url: base_url
                .unwrap_or("https://pocketbridge.local/")
                .to_string(),
            is_active: i < active_count,
            is_audible: false,
            memory_estimate_bytes: 64 * 1024 * 1024,
        })
        .collect()
}

/// Extract title, visible DOM text, and evaluate sanitized local JS snippets.
pub fn render_local_html_dom(
    url: Option<&str>,
    html: Option<&str>,
    js_eval: Option<&str>,
    width: u32,
    height: u32,
) -> (String, String, String, String) {
    let default_html;
    let src = match html.filter(|h| !h.trim().is_empty()) {
        Some(h) => h,
        None => {
            let u = url.unwrap_or("https://pocketbridge.local/");
            default_html = format!(
                "<html><head><title>PocketBridge Tab - {u}</title></head><body><main>Rendered {u}</main></body></html>"
            );
            &default_html
        }
    };

    let title = extract_tag_inner(src, "title").unwrap_or_default();
    let without_hidden = strip_tag_blocks(src, &["script", "style", "noscript"]);
    let without_comments = strip_html_comments(&without_hidden);
    let raw_text = strip_html_tags(&without_comments);
    let decoded = decode_basic_entities(&raw_text);
    let dom_text = normalize_whitespace(&decoded);

    let eval_result = evaluate_local_js(js_eval, src, &title, &dom_text, width, height);

    (title, dom_text, eval_result, "local_dom_engine".to_string())
}

fn extract_tag_inner(html: &str, tag: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let start_idx = lower.find(&open_pat)?;
    let gt_rel = lower[start_idx..].find('>')?;
    let content_start = start_idx + gt_rel + 1;
    let end_rel = lower[content_start..].find(&close_pat)?;
    let inner = &html[content_start..content_start + end_rel];
    Some(normalize_whitespace(&decode_basic_entities(
        &strip_html_tags(inner),
    )))
}

fn strip_tag_blocks(html: &str, tags: &[&str]) -> String {
    let mut current = html.to_string();
    for tag in tags {
        let open_pat = format!("<{tag}");
        let close_pat = format!("</{tag}>");
        loop {
            let lower = current.to_ascii_lowercase();
            let Some(start) = lower.find(&open_pat) else {
                break;
            };
            // Ensure tag boundary (space, '>', or '/')
            let after = lower.as_bytes().get(start + open_pat.len()).copied();
            if !matches!(
                after,
                Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'/')
            ) {
                break;
            }
            if let Some(end_rel) = lower[start..].find(&close_pat) {
                let end = start + end_rel + close_pat.len();
                current.replace_range(start..end, " ");
            } else {
                current.truncate(start);
                break;
            }
        }
    }
    current
}

fn strip_html_comments(html: &str) -> String {
    let mut out = html.to_string();
    while let Some(start) = out.find("<!--") {
        if let Some(end_rel) = out[start..].find("-->") {
            out.replace_range(start..start + end_rel + 3, " ");
        } else {
            out.truncate(start);
            break;
        }
    }
    out
}

fn strip_html_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn decode_basic_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn count_tag_occurrences(html: &str, selector: &str) -> usize {
    let clean = selector
        .trim()
        .trim_matches(|c| c == '\'' || c == '"')
        .to_ascii_lowercase();
    if clean.is_empty() || !clean.chars().all(|c| c.is_ascii_alphanumeric()) {
        return 0;
    }
    let lower = html.to_ascii_lowercase();
    let pat = format!("<{clean}");
    let mut count = 0;
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&pat) {
        let idx = pos + rel + pat.len();
        if matches!(
            lower.as_bytes().get(idx).copied(),
            Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'/')
        ) {
            count += 1;
        }
        pos = idx;
    }
    count
}

fn evaluate_local_js(
    js_eval: Option<&str>,
    html: &str,
    title: &str,
    dom_text: &str,
    width: u32,
    height: u32,
) -> String {
    let Some(raw_expr) = js_eval.map(str::trim).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    // Strip trailing semicolons and unsafe control characters
    let expr: String = raw_expr
        .trim_end_matches(';')
        .chars()
        .filter(|c| !c.is_control())
        .collect();

    match expr.as_str() {
        "document.title" => title.to_string(),
        "document.body.innerText" => dom_text.to_string(),
        "document.body.innerText.length" => dom_text.len().to_string(),
        "window.innerWidth" => width.to_string(),
        "window.innerHeight" => height.to_string(),
        _ => {
            if let Some(rest) = expr.strip_prefix("document.querySelectorAll(") {
                if let Some(inner) = rest.strip_suffix(").length") {
                    return count_tag_occurrences(html, inner).to_string();
                }
            }
            // Support simple sanitized integer arithmetic (+, -, *) with checked math
            if let Some((a, b)) = expr.split_once('+') {
                if let (Ok(lhs), Ok(rhs)) = (a.trim().parse::<i64>(), b.trim().parse::<i64>()) {
                    if let Some(val) = lhs.checked_add(rhs) {
                        return val.to_string();
                    }
                }
            }
            if let Some((a, b)) = expr.split_once('*') {
                if let (Ok(lhs), Ok(rhs)) = (a.trim().parse::<i64>(), b.trim().parse::<i64>()) {
                    if let Some(val) = lhs.checked_mul(rhs) {
                        return val.to_string();
                    }
                }
            }
            if let Some((idx, _)) = expr.char_indices().skip(1).find(|&(_, c)| c == '-') {
                let (a, b) = (&expr[..idx], &expr[idx + 1..]);
                if let (Ok(lhs), Ok(rhs)) = (a.trim().parse::<i64>(), b.trim().parse::<i64>()) {
                    if let Some(val) = lhs.checked_sub(rhs) {
                        return val.to_string();
                    }
                }
            }
            // Quoted string literal
            if expr.len() >= 2
                && ((expr.starts_with('"') && expr.ends_with('"'))
                    || (expr.starts_with('\'') && expr.ends_with('\'')))
            {
                return expr[1..expr.len() - 1].to_string();
            }
            format!("sanitized:{}", expr.chars().take(128).collect::<String>())
        }
    }
}

// ----------------------------------------------------------------------------
// Lightweight RFC 6455 WebSocket Client for Chromium DevTools Protocol (CDP)
// ----------------------------------------------------------------------------

fn run_async_blocking<F, T>(fut: F) -> Result<T, PocketBridgeError>
where
    F: std::future::Future<Output = Result<T, PocketBridgeError>> + Send + 'static,
    T: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        let join = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(PocketBridgeError::Io)?;
            rt.block_on(fut)
        });
        return join
            .join()
            .map_err(|_| PocketBridgeError::AdapterError("CDP worker thread panicked".into()))?;
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(PocketBridgeError::Io)?;
    rt.block_on(fut)
}

async fn execute_cdp_websocket(
    endpoint: String,
    target_url: Option<String>,
    html: Option<String>,
    js_eval: Option<String>,
) -> Result<(String, String, String, String), PocketBridgeError> {
    let ws_url = if endpoint.starts_with("http://") {
        discover_cdp_ws_url(&endpoint).await?
    } else {
        endpoint
    };

    let (host_port, path) = parse_ws_url(&ws_url)?;
    let mut ws = CdpWebSocket::connect(&host_port, &path).await?;

    let mut next_id = 1u64;
    let _ = ws
        .call(&mut next_id, "Page.enable", serde_json::json!({}))
        .await?;

    if let Some(u) = target_url.as_deref().filter(|u| !u.trim().is_empty()) {
        let _ = ws
            .call(
                &mut next_id,
                "Page.navigate",
                serde_json::json!({ "url": u }),
            )
            .await?;
    }

    if let Some(h) = html.as_deref().filter(|h| !h.trim().is_empty()) {
        let tree = ws
            .call(&mut next_id, "Page.getFrameTree", serde_json::json!({}))
            .await?;
        if let Some(frame_id) = tree.pointer("/frameTree/frame/id").and_then(|v| v.as_str()) {
            let _ = ws
                .call(
                    &mut next_id,
                    "Page.setDocumentContent",
                    serde_json::json!({ "frameId": frame_id, "html": h }),
                )
                .await?;
        }
    }

    let eval_title = ws
        .call(
            &mut next_id,
            "Runtime.evaluate",
            serde_json::json!({ "expression": "document.title || ''", "returnByValue": true }),
        )
        .await?;
    let title = eval_title
        .pointer("/result/value")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let eval_dom = ws
        .call(
            &mut next_id,
            "Runtime.evaluate",
            serde_json::json!({
                "expression": "document.body ? (document.body.innerText || '') : ''",
                "returnByValue": true
            }),
        )
        .await?;
    let dom_text = eval_dom
        .pointer("/result/value")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let eval_result = if let Some(expr) = js_eval.as_deref().filter(|s| !s.trim().is_empty()) {
        let eval_custom = ws
            .call(
                &mut next_id,
                "Runtime.evaluate",
                serde_json::json!({ "expression": expr, "returnByValue": true }),
            )
            .await?;
        match eval_custom.pointer("/result/value") {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => String::new(),
        }
    } else {
        String::new()
    };

    let _ = ws.close().await;
    Ok((title, dom_text, eval_result, "cdp_websocket".to_string()))
}

async fn discover_cdp_ws_url(http_base: &str) -> Result<String, PocketBridgeError> {
    let base = http_base.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| PocketBridgeError::ConnectionFailed(format!("HTTP client error: {e}")))?;

    for path in ["/json", "/json/version"] {
        let url = format!("{base}{path}");
        if let Ok(resp) = client.get(&url).send().await {
            if let Ok(val) = resp.json::<serde_json::Value>().await {
                if let Some(arr) = val.as_array() {
                    if let Some(ws) = arr
                        .iter()
                        .find_map(|item| item.get("webSocketDebuggerUrl").and_then(|v| v.as_str()))
                    {
                        return Ok(ws.to_string());
                    }
                }
                if let Some(ws) = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                    return Ok(ws.to_string());
                }
            }
        }
    }

    Err(PocketBridgeError::ConnectionFailed(format!(
        "No webSocketDebuggerUrl exposed at CDP HTTP endpoint {http_base}"
    )))
}

fn parse_ws_url(ws_url: &str) -> Result<(String, String), PocketBridgeError> {
    let rest = ws_url.strip_prefix("ws://").ok_or_else(|| {
        PocketBridgeError::AdapterError(format!("Expected ws:// URL, got '{ws_url}'"))
    })?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() {
        return Err(PocketBridgeError::AdapterError(format!(
            "Missing host in WebSocket URL '{ws_url}'"
        )));
    }
    Ok((host_port.to_string(), path.to_string()))
}

struct CdpWebSocket {
    stream: TcpStream,
}

impl CdpWebSocket {
    async fn connect(host_port: &str, path: &str) -> Result<Self, PocketBridgeError> {
        let mut stream =
            tokio::time::timeout(Duration::from_secs(4), TcpStream::connect(host_port))
                .await
                .map_err(|_| PocketBridgeError::Timeout(Duration::from_secs(4)))?
                .map_err(|e| {
                    PocketBridgeError::ConnectionFailed(format!(
                        "Failed to connect to CDP WebSocket {host_port}: {e}"
                    ))
                })?;

        let mut nonce = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ws_key = base64::engine::general_purpose::STANDARD.encode(nonce);

        let request = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {host_port}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;
        stream.flush().await?;

        let mut header_buf = Vec::with_capacity(1024);
        let mut byte = [0u8; 1];
        loop {
            let n = stream.read(&mut byte).await?;
            if n == 0 {
                return Err(PocketBridgeError::ConnectionFailed(
                    "CDP WebSocket closed during HTTP upgrade".into(),
                ));
            }
            header_buf.push(byte[0]);
            if header_buf.ends_with(b"\r\n\r\n") {
                break;
            }
            if header_buf.len() > 16 * 1024 {
                return Err(PocketBridgeError::ConnectionFailed(
                    "Oversized WebSocket upgrade response".into(),
                ));
            }
        }

        let header_str = String::from_utf8_lossy(&header_buf);
        let status_line = header_str.lines().next().unwrap_or("");
        if !status_line.contains("101") {
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "CDP WebSocket upgrade failed: {status_line}"
            )));
        }

        let expected_accept = compute_ws_accept(&ws_key);
        let actual_accept = header_str
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("Sec-WebSocket-Accept") {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
            .ok_or_else(|| {
                PocketBridgeError::ConnectionFailed(
                    "Missing Sec-WebSocket-Accept header in CDP handshake".into(),
                )
            })?;

        if actual_accept != expected_accept {
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "Sec-WebSocket-Accept mismatch: expected {expected_accept}, got {actual_accept}"
            )));
        }

        Ok(Self { stream })
    }

    async fn call(
        &mut self,
        next_id: &mut u64,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, PocketBridgeError> {
        let id = *next_id;
        *next_id += 1;

        let req = serde_json::json!({
            "id": id,
            "method": method,
            "params": params,
        });
        let text = serde_json::to_string(&req)?;
        self.send_frame(0x1, text.as_bytes()).await?;

        loop {
            let (opcode, payload) = self.read_frame().await?;
            match opcode {
                0x1 => {
                    let msg: serde_json::Value = serde_json::from_slice(&payload)?;
                    if msg.get("id").and_then(|v| v.as_u64()) == Some(id) {
                        if let Some(err) = msg.get("error") {
                            return Err(PocketBridgeError::AdapterError(format!(
                                "CDP error on {method}: {err}"
                            )));
                        }
                        return Ok(msg
                            .get("result")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null));
                    }
                    // Ignore async CDP event notifications while awaiting matching id
                }
                0x9 => {
                    // Ping -> Pong
                    self.send_frame(0xA, &payload).await?;
                }
                0x8 => {
                    return Err(PocketBridgeError::ConnectionFailed(
                        "CDP WebSocket closed by peer".into(),
                    ));
                }
                _ => {}
            }
        }
    }

    async fn close(&mut self) -> Result<(), PocketBridgeError> {
        let _ = self.send_frame(0x8, &[]).await;
        let _ = self.stream.shutdown().await;
        Ok(())
    }

    async fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), PocketBridgeError> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0F));

        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= 0xFFFF {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }

        let mut mask = [0u8; 4];
        rand::thread_rng().fill_bytes(&mut mask);
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }

        self.stream.write_all(&frame).await?;
        self.stream.flush().await?;
        Ok(())
    }

    async fn read_frame(&mut self) -> Result<(u8, Vec<u8>), PocketBridgeError> {
        let mut hdr = [0u8; 2];
        self.stream.read_exact(&mut hdr).await?;
        let opcode = hdr[0] & 0x0F;
        let masked = (hdr[1] & 0x80) != 0;
        let len_code = hdr[1] & 0x7F;

        let len: usize = match len_code {
            0..=125 => len_code as usize,
            126 => {
                let mut ext = [0u8; 2];
                self.stream.read_exact(&mut ext).await?;
                u16::from_be_bytes(ext) as usize
            }
            _ => {
                let mut ext = [0u8; 8];
                self.stream.read_exact(&mut ext).await?;
                u64::from_be_bytes(ext) as usize
            }
        };

        if len > 16 * 1024 * 1024 {
            return Err(PocketBridgeError::MessageTooLarge {
                size: len as u32,
                max: 16 * 1024 * 1024,
            });
        }

        let mask = if masked {
            let mut m = [0u8; 4];
            self.stream.read_exact(&mut m).await?;
            Some(m)
        } else {
            None
        };

        let mut payload = vec![0u8; len];
        if len > 0 {
            self.stream.read_exact(&mut payload).await?;
        }
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }

        Ok((opcode, payload))
    }
}

/// RFC 6455 Sec-WebSocket-Accept = Base64(SHA-1(key || "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")).
pub fn compute_ws_accept(ws_key: &str) -> String {
    const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut input = Vec::with_capacity(ws_key.len() + WS_GUID.len());
    input.extend_from_slice(ws_key.as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1_rfc3174(&input);
    base64::engine::general_purpose::STANDARD.encode(digest)
}

fn sha1_rfc3174(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let j = i * 4;
            *word = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h[0];
        let mut b = h[1];
        let mut c = h[2];
        let mut d = h[3];
        let mut e = h[4];

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, &word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}
