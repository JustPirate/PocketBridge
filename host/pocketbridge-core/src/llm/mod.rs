pub mod activation;
pub mod gguf;
pub mod partitioner;
pub mod runner;

pub use activation::{ActivationFrame, DistributedTokenResult};
pub use gguf::{GgmlType, GgufModel, GgufTensorInfo, GgufValue, GGUF_MAGIC};
pub use partitioner::{DistributedLayerPlan, LayerFootprint};
pub use runner::{
    check_preflight, parse_llama_output, resolve_project_root, validate_context_size,
    validate_layers, validate_model_path, validate_prompt, InferenceMessage, InferenceOptions,
    InferencePreflightResult, InferenceResult, InferenceSupervisor, ValidationError,
};

use crate::error::PocketBridgeError;
use std::path::{Path, PathBuf};

/// Automatically locate a model GGUF file from a path, filename, or Ollama model name.
pub fn resolve_model_path(query: &str) -> Result<PathBuf, PocketBridgeError> {
    let clean = query.trim();
    let expanded = if clean.starts_with("~/") || clean == "~" {
        if let Ok(home) = std::env::var("HOME") {
            format!("{}{}", home, &clean[1..])
        } else {
            clean.to_string()
        }
    } else {
        clean.to_string()
    };

    let p = Path::new(&expanded);
    if p.exists() && p.is_file() {
        return Ok(p.to_path_buf());
    }

    // Direct check in local project model directories
    let direct_dirs = ["models", "../models"];
    for dir in &direct_dirs {
        let candidate = PathBuf::from(dir).join(query);
        if candidate.exists() && candidate.is_file() {
            return Ok(candidate);
        }
        let with_ext = PathBuf::from(dir).join(format!("{query}.gguf"));
        if with_ext.exists() && with_ext.is_file() {
            return Ok(with_ext);
        }
    }

    // Dynamic search across all discovered model paths on the system
    for m in discover_models(&[]) {
        if m.name.eq_ignore_ascii_case(query)
            || m.name.to_lowercase().contains(&query.to_lowercase())
            || m.path.file_name().and_then(|n| n.to_str()) == Some(query)
        {
            return Ok(m.path);
        }
    }

    // Try finding in Ollama model store
    let candidate_dirs = [
        "/usr/share/ollama/.ollama/models",
        "/var/lib/ollama/.ollama/models",
        &format!(
            "{}/.ollama/models",
            std::env::var("HOME").unwrap_or_default()
        ),
    ];

    for base in &candidate_dirs {
        let manifest_path = if query.contains(':') {
            let parts: Vec<&str> = query.split(':').collect();
            PathBuf::from(base)
                .join("manifests/registry.ollama.ai/library")
                .join(parts[0])
                .join(parts[1])
        } else {
            PathBuf::from(base)
                .join("manifests/registry.ollama.ai/library")
                .join(query)
                .join("latest")
        };

        if manifest_path.exists() {
            if let Ok(manifest_content) = std::fs::read_to_string(&manifest_path) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&manifest_content) {
                    if let Some(layers) = json.get("layers").and_then(|l| l.as_array()) {
                        for layer in layers {
                            if layer.get("mediaType").and_then(|m| m.as_str())
                                == Some("application/vnd.ollama.image.model")
                            {
                                if let Some(digest) = layer.get("digest").and_then(|d| d.as_str()) {
                                    let clean_digest = digest.replace(':', "-");
                                    let blob_path =
                                        PathBuf::from(base).join("blobs").join(clean_digest);
                                    if blob_path.exists() {
                                        return Ok(blob_path);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Err(PocketBridgeError::ModelError(format!(
        "Model '{}' not found. Please provide an absolute path to a .gguf file or an installed Ollama model tag (e.g., 'gemma2:27b').",
        query
    )))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiscoveredModel {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
}

/// Automatically discover .gguf models on the local system and external volumes.
pub fn discover_models(extra_dirs: &[PathBuf]) -> Vec<DiscoveredModel> {
    let mut search_dirs = Vec::new();

    // 1. User/configured extra directories
    for d in extra_dirs {
        if d.exists() && d.is_dir() && !search_dirs.contains(d) {
            search_dirs.push(d.clone());
        }
    }

    // 2. Standard project locations
    for s in ["models", "../models"] {
        let p = PathBuf::from(s);
        if p.exists() && p.is_dir() && !search_dirs.contains(&p) {
            search_dirs.push(p);
        }
    }

    // 3. Dynamic scan of /media, /run/media, and user mount points
    let mut mount_roots = vec![PathBuf::from("/media"), PathBuf::from("/run/media")];
    if let Ok(user) = std::env::var("USER") {
        mount_roots.push(PathBuf::from(format!("/media/{user}")));
        mount_roots.push(PathBuf::from(format!("/run/media/{user}")));
    }
    for mount_root in mount_roots {
        if let Ok(entries) = std::fs::read_dir(&mount_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let models_sub = path.join("models");
                    if models_sub.exists()
                        && models_sub.is_dir()
                        && !search_dirs.contains(&models_sub)
                    {
                        search_dirs.push(models_sub);
                    }
                }
            }
        }
    }

    // 4. Home directory model caches
    if let Ok(home) = std::env::var("HOME") {
        for sub in [".pocketbridge/models", "models", ".ollama/models"] {
            let p = PathBuf::from(&home).join(sub);
            if p.exists() && p.is_dir() && !search_dirs.contains(&p) {
                search_dirs.push(p);
            }
        }
    }

    let mut results: Vec<DiscoveredModel> = Vec::new();
    let mut seen_canonical = std::collections::HashSet::new();

    for dir in search_dirs {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let is_gguf = path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .map(|ext| ext.eq_ignore_ascii_case("gguf"))
                        .unwrap_or(false);

                    if is_gguf {
                        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                        if seen_canonical.insert(canonical) {
                            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                            let name = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("unknown.gguf")
                                .to_string();

                            results.push(DiscoveredModel {
                                name,
                                path,
                                size_bytes: size,
                            });
                        }
                    }
                }
            }
        }
    }

    // Sort by name for deterministic order
    results.sort_by(|a, b| a.name.cmp(&b.name));
    results
}
