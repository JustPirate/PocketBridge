pub mod ai_whisper;
pub mod browser_cdp;
pub mod chunk_adapter;
pub mod chunk_transform;
pub mod data_analytics;
pub mod image_batch;
pub mod llm_llama;
pub mod media_ffmpeg;
pub mod phone_cluster;
pub mod registry;
pub mod rendering;
pub mod traits;
pub mod types;

pub use ai_whisper::{
    compute_log_mel_spectrogram, read_wav_mono_f32, AiWhisperAdapter, AiWhisperParams,
    AI_WHISPER_ADAPTER_ID,
};
pub use browser_cdp::{
    compute_ws_accept, render_local_html_dom, BrowserCdpAdapter, BrowserCdpParams,
    BROWSER_CDP_ADAPTER_ID,
};
pub use chunk_adapter::ChunkTransformAdapter;
pub use chunk_transform::{execute_chunk_transform, transform_record, ADAPTER_ID};
pub use data_analytics::{
    execute_analytics, DataAnalyticsAdapter, DataAnalyticsParams, DATA_ANALYTICS_ADAPTER_ID,
};
pub use image_batch::{
    execute_image_batch, generate_image_batch_manifest, process_single_image,
    validate_image_batch_manifest, ImageBatchAdapter, ImageBatchManifest, ImageBatchParams,
    ImageItemManifest, IMAGE_BATCH_ADAPTER_ID,
};
pub use llm_llama::{LlmLlamaAdapter, LlmLlamaParams, LLM_LLAMA_ADAPTER_ID};
pub use media_ffmpeg::{MediaFfmpegAdapter, MediaFfmpegParams, MEDIA_FFMPEG_ADAPTER_ID};
pub use phone_cluster::{PhoneClusterAdapter, PhoneClusterParams, PHONE_CLUSTER_ADAPTER_ID};
pub use registry::AdapterRegistry;
pub use rendering::{
    generate_renderer_command, partition_frame_range, partition_frames, slice_canvas_tiles,
    slice_tiles, stitch_tile_packets, stitch_tiles, DeviceWorker, DistributedRenderingAdapter,
    FramePartition, PixelFormat, RenderJob, RendererBackend, RenderingAdapter,
    RenderingAdapterImpl, RenderingError, TileCoordinates, TilePacket, RENDERING_ADAPTER_ID,
};
pub use traits::{AdapterExecutionResult, VerificationMode, WorkloadAdapter};
pub use types::{ChunkTransformParams, TransformOutput};
