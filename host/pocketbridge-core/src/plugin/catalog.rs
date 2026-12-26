use super::manifest::{CapabilityStatus, PluginKind, PluginManifest, PluginRequirements};

/// Return the verified, executable PocketBridge Community Hub plugin catalog.
/// All 7 plugins have real runnable host/worker backends and checksummed payload bundles.
pub fn default_catalog() -> Vec<PluginManifest> {
    vec![
        PluginManifest {
            id: "image-batch".to_string(),
            name: "Image Batch Processor".to_string(),
            version: "1.0.0".to_string(),
            description: "High-throughput parallel image resizing, inversion, and box-blur filtering".to_string(),
            author: "PocketBridge Core Team".to_string(),
            license: "Apache-2.0".to_string(),
            kind: PluginKind::Native,
            adapter_id: "image_batch.v1".to_string(),
            capability_status: CapabilityStatus::HardwareTested,
            requirements: PluginRequirements {
                min_host_ram_mb: 256,
                min_worker_ram_mb: 128,
                min_worker_storage_mb: 15,
            },
            sha256: Some("ea1ac84874c89648175eafd4cabceeb08de962206605f15b6932d6b18dd0d7e0".to_string()),
            size_bytes: 469,
            host_entrypoint: Some("image_batch".to_string()),
            worker_entrypoint: Some("libimage_batch.so".to_string()),
            download_url: None,
        },
        PluginManifest {
            id: "data-analytics".to_string(),
            name: "Data Analytics Engine".to_string(),
            version: "1.0.0".to_string(),
            description: "Structured CSV/TSV table reduction, sum, min/max, and numerical filtering".to_string(),
            author: "PocketBridge Core Team".to_string(),
            license: "Apache-2.0".to_string(),
            kind: PluginKind::Native,
            adapter_id: "data_analytics.v1".to_string(),
            capability_status: CapabilityStatus::HardwareTested,
            requirements: PluginRequirements {
                min_host_ram_mb: 128,
                min_worker_ram_mb: 64,
                min_worker_storage_mb: 10,
            },
            sha256: Some("f06524e3243e545102f32e4eb540ec566d2b09017d29188eb187e6805b085e6d".to_string()),
            size_bytes: 190,
            host_entrypoint: Some("data_analytics".to_string()),
            worker_entrypoint: Some("libdata_analytics.so".to_string()),
            download_url: None,
        },
        PluginManifest {
            id: "llm-llama".to_string(),
            name: "Distributed LLM Tensor Engine".to_string(),
            version: "1.0.0".to_string(),
            description: "Distributed transformer tensor inference via llama.cpp GGML RPC layer offloading".to_string(),
            author: "PocketBridge AI Hub".to_string(),
            license: "Apache-2.0".to_string(),
            kind: PluginKind::AiModel,
            adapter_id: "llm_pipeline.v1".to_string(),
            capability_status: CapabilityStatus::Implemented,
            requirements: PluginRequirements {
                min_host_ram_mb: 2048,
                min_worker_ram_mb: 2048,
                min_worker_storage_mb: 256,
            },
            sha256: Some("2c2d121225037095958a5a574a0322722238a6c664926c7bee15d76575110713".to_string()),
            size_bytes: 408,
            host_entrypoint: Some("llama-cli".to_string()),
            worker_entrypoint: Some("libggml_rpc_server.so".to_string()),
            download_url: None,
        },
        PluginManifest {
            id: "ai-whisper".to_string(),
            name: "Whisper Voice Transcription".to_string(),
            version: "1.0.0".to_string(),
            description: "16kHz Hann-windowed 80-band log-mel audio feature extraction and Whisper transcription".to_string(),
            author: "PocketBridge AI Hub".to_string(),
            license: "MIT".to_string(),
            kind: PluginKind::AiModel,
            adapter_id: "ai_whisper.v1".to_string(),
            capability_status: CapabilityStatus::Implemented,
            requirements: PluginRequirements {
                min_host_ram_mb: 512,
                min_worker_ram_mb: 512,
                min_worker_storage_mb: 64,
            },
            sha256: Some("473e3891fb475d69edd53cebcc9fccce7f9ecad4e8fdca9a27f8b0b36e311c19".to_string()),
            size_bytes: 42_328,
            host_entrypoint: Some("whisper_runner".to_string()),
            worker_entrypoint: Some("AiWhisperEngine".to_string()),
            download_url: None,
        },
        PluginManifest {
            id: "browser-cdp".to_string(),
            name: "Headless Browser CDP Renderer".to_string(),
            version: "1.0.0".to_string(),
            description: "Background tab offload via RFC 6455 CDP WebSocket bridge and Android WebView".to_string(),
            author: "PocketBridge Core Team".to_string(),
            license: "Apache-2.0".to_string(),
            kind: PluginKind::WebHeadless,
            adapter_id: "browser_cdp.v1".to_string(),
            capability_status: CapabilityStatus::Implemented,
            requirements: PluginRequirements {
                min_host_ram_mb: 256,
                min_worker_ram_mb: 256,
                min_worker_storage_mb: 32,
            },
            sha256: Some("ea1549136938cc3e8ed5d876de53275c12aad6bb77fd60be303a0906c1b6982f".to_string()),
            size_bytes: 439,
            host_entrypoint: Some("cdp_bridge".to_string()),
            worker_entrypoint: Some("BrowserCdpEngine".to_string()),
            download_url: None,
        },
        PluginManifest {
            id: "media-ffmpeg".to_string(),
            name: "FFmpeg Video Transcoder".to_string(),
            version: "1.0.0".to_string(),
            description: "Parallel H.264/HEVC video transcode pipeline via host ffmpeg and Android MediaCodec".to_string(),
            author: "PocketBridge Community".to_string(),
            license: "GPL-3.0".to_string(),
            kind: PluginKind::Native,
            adapter_id: "media_ffmpeg.v1".to_string(),
            capability_status: CapabilityStatus::Implemented,
            requirements: PluginRequirements {
                min_host_ram_mb: 512,
                min_worker_ram_mb: 512,
                min_worker_storage_mb: 64,
            },
            sha256: Some("562299c27526b83efa2f7de5c6fc4af6f1e807aebd3e15b5f868e7909312cb99".to_string()),
            size_bytes: 410,
            host_entrypoint: Some("ffmpeg".to_string()),
            worker_entrypoint: Some("MediaFfmpegEngine".to_string()),
            download_url: None,
        },
        PluginManifest {
            id: "phone-cluster".to_string(),
            name: "Multi-Phone Cluster Mesh".to_string(),
            version: "1.0.0".to_string(),
            description: "Multi-phone work-stealing coordinator, lease watchdog, and mesh failover".to_string(),
            author: "PocketBridge Core Team".to_string(),
            license: "Apache-2.0".to_string(),
            kind: PluginKind::Native,
            adapter_id: "phone_cluster.v1".to_string(),
            capability_status: CapabilityStatus::Implemented,
            requirements: PluginRequirements {
                min_host_ram_mb: 256,
                min_worker_ram_mb: 64,
                min_worker_storage_mb: 5,
            },
            sha256: Some("ebf60fa0a52b55042175806caa43d09d9b4975c9e06bf0675a87bf33128cf5e3".to_string()),
            size_bytes: 383,
            host_entrypoint: Some("cluster_orchestrator".to_string()),
            worker_entrypoint: Some("PhoneClusterEngine".to_string()),
            download_url: None,
        },
    ]
}

/// Planned roadmap plugins that do not yet have production backends.
/// All 5 M2 roadmap plugins have been promoted to `default_catalog()`, so this is empty.
pub fn planned_catalog() -> Vec<PluginManifest> {
    Vec::new()
}

/// Find a manifest from the active verified catalog by plugin id or adapter id.
pub fn find_catalog_plugin(query: &str) -> Option<PluginManifest> {
    default_catalog()
        .into_iter()
        .find(|m| m.id == query || m.adapter_id == query)
}

/// Find a manifest from the planned roadmap catalog by plugin id or adapter id.
pub fn find_planned_plugin(query: &str) -> Option<PluginManifest> {
    planned_catalog()
        .into_iter()
        .find(|m| m.id == query || m.adapter_id == query)
}
