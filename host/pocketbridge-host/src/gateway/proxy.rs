use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use pocketbridge_core::{discover_models, resolve_model_path, GgmlType, GgufModel};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use crate::gateway::types::{GatewayEvent, GatewayState};

pub fn is_hop_by_hop(header_name: &str) -> bool {
    matches!(
        header_name.to_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
            | "host"
    )
}

/// Compute a fast, deterministic SHA-256 digest of the GGUF model header
fn compute_model_digest(path: &Path) -> String {
    if let Ok(mut file) = File::open(path) {
        let mut buf = vec![0u8; 64 * 1024];
        if let Ok(n) = file.read(&mut buf) {
            let hash = Sha256::digest(&buf[..n]);
            return format!("sha256:{:x}", hash);
        }
    }
    format!("sha256:{:064x}", 0)
}

/// Convert a GgmlType into a standard quantization string
fn ggml_type_to_quant_string(t: GgmlType) -> &'static str {
    match t {
        GgmlType::F32 => "F32",
        GgmlType::F16 => "F16",
        GgmlType::BF16 => "BF16",
        GgmlType::Q4_0 => "Q4_0",
        GgmlType::Q4_1 => "Q4_1",
        GgmlType::Q5_0 => "Q5_0",
        GgmlType::Q5_1 => "Q5_1",
        GgmlType::Q8_0 => "Q8_0",
        GgmlType::Q8_1 => "Q8_1",
        GgmlType::Q2_K => "Q2_K",
        GgmlType::Q3_K => "Q3_K",
        GgmlType::Q4_K => "Q4_K_M",
        GgmlType::Q5_K => "Q5_K_M",
        GgmlType::Q6_K => "Q6_K",
        GgmlType::Q8_K => "Q8_K",
        _ => "unknown",
    }
}

/// Reverse proxies unintercepted endpoints to upstream Ollama daemon or provides clean fallback.
pub async fn handle_unintercepted_or_proxy(
    State(state): State<Arc<GatewayState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let path = uri.path();

    // 1. If upstream port is configured (or defaults to 11434 when gateway is on a different port),
    // attempt reverse proxying to real upstream Ollama
    let target_upstream_port = state.config.upstream_port.or_else(|| {
        if state.config.port != 11434 {
            Some(11434)
        } else {
            None
        }
    });

    if let Some(upstream_port) = target_upstream_port {
        let path_and_query = uri
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or_else(|| uri.path());
        let upstream_url = format!("http://127.0.0.1:{}{}", upstream_port, path_and_query);

        let reqwest_method = match reqwest::Method::from_bytes(method.as_str().as_bytes()) {
            Ok(m) => m,
            Err(_) => reqwest::Method::GET,
        };
        let mut req_builder = state.http_client.request(reqwest_method, &upstream_url);

        for (k, v) in headers.iter() {
            if !is_hop_by_hop(k.as_str()) {
                req_builder = req_builder.header(k.as_str(), v.as_bytes());
            }
        }
        req_builder = req_builder.header("host", format!("127.0.0.1:{}", upstream_port));

        if !body.is_empty() {
            req_builder = req_builder.body(body.clone());
        }

        match req_builder.send().await {
            Ok(upstream_resp) => {
                let status_code = StatusCode::from_u16(upstream_resp.status().as_u16())
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

                let mut resp_builder = Response::builder().status(status_code);
                for (k, v) in upstream_resp.headers().iter() {
                    if !is_hop_by_hop(k.as_str()) {
                        resp_builder = resp_builder.header(k.as_str(), v.as_bytes());
                    }
                }

                let _ = state.event_tx.send(GatewayEvent::UpstreamProxied {
                    endpoint: path.to_string(),
                    status: status_code.as_u16(),
                });

                let stream = upstream_resp.bytes_stream();
                return resp_builder
                    .body(Body::from_stream(stream))
                    .unwrap_or_else(|_| {
                        (StatusCode::BAD_GATEWAY, "Body streaming error").into_response()
                    });
            }
            Err(e) => {
                let _ = state.event_tx.send(GatewayEvent::Error(format!(
                    "Upstream Ollama on :{} unreachable: {}",
                    upstream_port, e
                )));
            }
        }
    }

    // 2. Truthful Standalone State Machine (Upstream offline or unconfigured)
    match (method.clone(), path) {
        (Method::GET, "/api/version") => (
            StatusCode::OK,
            [("content-type", "application/json")],
            json!({ "version": env!("CARGO_PKG_VERSION") }).to_string(),
        )
            .into_response(),

        (Method::GET, "/api/tags") => {
            let discovered = discover_models(&[]);
            let models_json: Vec<_> = discovered
                .into_iter()
                .map(|m| {
                    let meta = std::fs::metadata(&m.path).ok();
                    let modified_at = meta
                        .and_then(|meta| meta.modified().ok())
                        .map(|systime| chrono::DateTime::<chrono::Utc>::from(systime).to_rfc3339())
                        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string());

                    let digest = compute_model_digest(&m.path);

                    let (family, param_str, quant_level) = match GgufModel::open(&m.path) {
                        Ok(model) => {
                            let fam = if model.architecture.is_empty()
                                || model.architecture == "unknown"
                            {
                                "llama".to_string()
                            } else {
                                model.architecture
                            };
                            let total_params: u64 = model
                                .tensors
                                .iter()
                                .map(|t| t.dimensions.iter().product::<u64>())
                                .sum();
                            let p_str = if total_params >= 1_000_000_000 {
                                format!("{:.1}B", total_params as f64 / 1_000_000_000.0)
                            } else if total_params >= 1_000_000 {
                                format!("{}M", total_params / 1_000_000)
                            } else {
                                String::new()
                            };
                            let q_lvl = model
                                .tensors
                                .iter()
                                .find(|t| {
                                    t.name.ends_with(".weight") && t.ggml_type != GgmlType::F32
                                })
                                .map(|t| ggml_type_to_quant_string(t.ggml_type))
                                .unwrap_or_else(|| {
                                    if m.name.to_uppercase().contains("Q4_K_M") {
                                        "Q4_K_M"
                                    } else if m.name.to_uppercase().contains("Q4_0") {
                                        "Q4_0"
                                    } else if m.name.to_uppercase().contains("Q8_0") {
                                        "Q8_0"
                                    } else {
                                        "unknown"
                                    }
                                });
                            (fam, p_str, q_lvl)
                        }
                        Err(_) => ("unknown".to_string(), String::new(), "unknown"),
                    };

                    json!({
                        "name": m.name,
                        "model": m.name,
                        "modified_at": modified_at,
                        "size": m.size_bytes,
                        "digest": digest,
                        "details": {
                            "parent_model": "",
                            "format": "gguf",
                            "family": family,
                            "families": [family],
                            "parameter_size": param_str,
                            "quantization_level": quant_level
                        }
                    })
                })
                .collect();

            (
                StatusCode::OK,
                [("content-type", "application/json")],
                json!({ "models": models_json }).to_string(),
            )
                .into_response()
        }

        (Method::GET, "/api/ps") => (
            StatusCode::OK,
            [("content-type", "application/json")],
            json!({ "models": [] }).to_string(),
        )
            .into_response(),

        (Method::GET, "/") | (Method::HEAD, "/") => (
            StatusCode::OK,
            [("content-type", "text/plain; charset=utf-8")],
            "Ollama is running (PocketBridge Standalone)",
        )
            .into_response(),

        (Method::POST, "/api/show") => {
            #[derive(serde::Deserialize)]
            struct ShowReq {
                model: Option<String>,
                name: Option<String>,
            }
            let target = serde_json::from_slice::<ShowReq>(&body)
                .ok()
                .and_then(|r| r.model.or(r.name));
            if let Some(target_name) = target {
                if let Ok(path) = resolve_model_path(&target_name) {
                    let (family, param_str, quant_level, parameters, modelfile) =
                        match GgufModel::open(&path) {
                            Ok(m_info) => {
                                let fam = if m_info.architecture.is_empty()
                                    || m_info.architecture == "unknown"
                                {
                                    "llama".to_string()
                                } else {
                                    m_info.architecture.clone()
                                };
                                let total_params: u64 = m_info
                                    .tensors
                                    .iter()
                                    .map(|t| t.dimensions.iter().product::<u64>())
                                    .sum();
                                let p_str = if total_params >= 1_000_000_000 {
                                    format!("{:.1}B", total_params as f64 / 1_000_000_000.0)
                                } else if total_params >= 1_000_000 {
                                    format!("{}M", total_params / 1_000_000)
                                } else {
                                    String::new()
                                };
                                let q_lvl = m_info
                                    .tensors
                                    .iter()
                                    .find(|t| {
                                        t.name.ends_with(".weight") && t.ggml_type != GgmlType::F32
                                    })
                                    .map(|t| ggml_type_to_quant_string(t.ggml_type))
                                    .unwrap_or("unknown");
                                let params = format!(
                                "context_length\t{}\nembedding_length\t{}\nblock_count\t{}\nfeed_forward_length\t{}\nhead_count\t{}",
                                m_info.context_length, m_info.embedding_length, m_info.block_count, m_info.feed_forward_length, m_info.attention_head_count
                            );
                                let mf = format!(
                                "# PocketBridge GGUF: {}\n# Architecture: {}\n# Parameters: {}\n# Quantization: {}\n# Context Length: {}",
                                path.display(), fam, p_str, q_lvl, m_info.context_length
                            );
                                (fam, p_str, q_lvl, params, mf)
                            }
                            Err(_) => (
                                "unknown".to_string(),
                                String::new(),
                                "unknown",
                                String::new(),
                                format!("# PocketBridge GGUF: {}", path.display()),
                            ),
                        };

                    return (
                        StatusCode::OK,
                        [("content-type", "application/json")],
                        json!({
                            "modelfile": modelfile,
                            "parameters": parameters,
                            "template": "",
                            "details": {
                                "parent_model": "",
                                "format": "gguf",
                                "family": family,
                                "families": [family],
                                "parameter_size": param_str,
                                "quantization_level": quant_level
                            }
                        })
                        .to_string(),
                    )
                        .into_response();
                } else {
                    return (
                        StatusCode::NOT_FOUND,
                        [("content-type", "application/json")],
                        json!({ "error": format!("model '{}' not found", target_name) })
                            .to_string(),
                    )
                        .into_response();
                }
            }
            (
                StatusCode::BAD_REQUEST,
                [("content-type", "application/json")],
                json!({ "error": "model or name required" }).to_string(),
            )
                .into_response()
        }

        _ => {
            let upstream_desc = target_upstream_port
                .map(|p| format!("at 127.0.0.1:{}", p))
                .unwrap_or_else(|| "not configured".to_string());

            (
                StatusCode::BAD_GATEWAY,
                [("content-type", "application/json")],
                json!({
                    "error": format!(
                        "Upstream Ollama daemon unreachable ({}). PocketBridge gateway operating in standalone mode for /api/chat and /api/generate.",
                        upstream_desc
                    )
                })
                .to_string(),
            )
                .into_response()
        }
    }
}
