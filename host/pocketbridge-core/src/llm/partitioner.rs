use super::gguf::GgufModel;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Layer breakdown and memory footprint for a single transformer block
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerFootprint {
    pub layer_index: usize,
    pub tensor_count: usize,
    pub weights_bytes: u64,
}

/// Distributed execution layer allocation plan
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DistributedLayerPlan {
    pub model_name: String,
    pub architecture: String,
    pub total_layers: usize,
    pub total_model_weights_bytes: u64,
    pub embedding_bytes: u64,
    pub output_norm_bytes: u64,
    pub lm_head_bytes: u64,
    #[serde(default)]
    pub context_size: u64,

    // Host allocation (e.g. Layers 0..K)
    pub host_start_layer: usize,
    pub host_end_layer: usize,
    pub host_layers_count: usize,
    pub host_weights_bytes: u64,
    #[serde(default)]
    pub host_kv_bytes: u64,
    #[serde(default)]
    pub host_compute_bytes: u64,
    #[serde(default)]
    pub host_total_bytes: u64,
    pub host_ram_fits: bool,

    // Phone Worker allocation (e.g. Layers K+1..N-1)
    pub worker_start_layer: usize,
    pub worker_end_layer: usize,
    pub worker_layers_count: usize,
    pub worker_weights_bytes: u64,
    #[serde(default)]
    pub worker_kv_bytes: u64,
    #[serde(default)]
    pub worker_compute_bytes: u64,
    #[serde(default)]
    pub worker_total_bytes: u64,
    pub worker_ram_fits: bool,
    #[serde(default)]
    pub recommended_gpu_layers: usize,

    // Wire transfer characteristics
    pub activation_tensor_bytes_per_token: u64,
    pub activation_transfer_ms_est: f64,
    pub adb_link_bandwidth_mbps: f64,

    // Feasibility & blockers
    pub can_execute_on_host_alone: bool,
    pub can_execute_on_worker_alone: bool,
    pub can_execute_hybrid_distributed: bool,
    pub execution_blockers: Vec<String>,
}

impl DistributedLayerPlan {
    /// Calculate the optimal distributed layer partition plan based on actual GGUF tensors
    /// and device physical memory limits.
    pub fn plan(
        model: &GgufModel,
        host_available_ram_bytes: u64,
        worker_available_ram_bytes: u64,
        adb_link_bandwidth_mbps: f64,
    ) -> Self {
        Self::plan_with_context(
            model,
            host_available_ram_bytes,
            worker_available_ram_bytes,
            0,
            adb_link_bandwidth_mbps,
        )
    }

    /// Calculate the optimal distributed layer partition plan accounting for phone and host memory,
    /// model tensors, tied embeddings, KV cache, compute buffers, and context size.
    pub fn plan_with_context(
        model: &GgufModel,
        host_available_ram_bytes: u64,
        worker_available_ram_bytes: u64,
        context_size: u64,
        adb_link_bandwidth_mbps: f64,
    ) -> Self {
        let mut layer_map: BTreeMap<usize, (usize, u64)> = BTreeMap::new();
        let mut embedding_bytes: u64 = 0;
        let mut output_norm_bytes: u64 = 0;
        let mut lm_head_bytes: u64 = 0;
        let mut total_model_weights_bytes: u64 = 0;

        for t in &model.tensors {
            total_model_weights_bytes += t.estimated_bytes;

            if t.name == "token_embd.weight" {
                embedding_bytes += t.estimated_bytes;
            } else if t.name == "output_norm.weight" {
                output_norm_bytes += t.estimated_bytes;
            } else if t.name == "output.weight" {
                lm_head_bytes += t.estimated_bytes;
            } else if t.name.starts_with("blk.") {
                // Parse layer index from "blk.X...."
                let parts: Vec<&str> = t.name.split('.').collect();
                if parts.len() >= 2 {
                    if let Ok(idx) = parts[1].parse::<usize>() {
                        let entry = layer_map.entry(idx).or_insert((0, 0));
                        entry.0 += 1;
                        entry.1 += t.estimated_bytes;
                    }
                }
            }
        }

        let total_layers = if model.block_count > 0 {
            model.block_count
        } else {
            layer_map.len()
        };

        let effective_ctx = if context_size > 0 { context_size } else { 2048 };

        // In true distributed co-processing, both devices must execute at least 1 layer:
        // Host gets: Embedding + Layers 0..=K (at least layer 0)
        // Worker gets: Layers (K+1)..=(total_layers-1) + OutputNorm + LMHead (at least layer total_layers-1)
        let max_k = if total_layers > 1 {
            total_layers - 2
        } else {
            0
        };
        let mut best_split_k = total_layers.saturating_sub(1) / 2;
        let mut min_load_diff = u64::MAX;
        let mut found_valid_split = false;

        for k in 0..=max_k {
            let host_l = k + 1;
            let worker_l = total_layers.saturating_sub(k + 1);

            let mut host_bytes = embedding_bytes;
            for i in 0..=k {
                if let Some((_, bytes)) = layer_map.get(&i) {
                    host_bytes += bytes;
                }
            }

            // If the model has tied embeddings (output.weight == token_embd.weight),
            // the worker must duplicate and load embedding_bytes for the output projection layer.
            let worker_lm_head_bytes = if lm_head_bytes > 0 {
                lm_head_bytes
            } else {
                embedding_bytes
            };
            let mut worker_bytes = output_norm_bytes + worker_lm_head_bytes;
            for i in (k + 1)..total_layers {
                if let Some((_, bytes)) = layer_map.get(&i) {
                    worker_bytes += bytes;
                }
            }

            let host_kv = model.kv_cache_bytes(effective_ctx, host_l);
            let worker_kv = model.kv_cache_bytes(effective_ctx, worker_l);
            let host_compute = if host_l > 0 {
                model.compute_buffer_bytes(512)
            } else {
                0
            };
            let worker_compute = if worker_l > 0 {
                model.compute_buffer_bytes(512)
            } else {
                0
            };

            let host_total = host_bytes + host_kv + host_compute;
            let worker_total = worker_bytes + worker_kv + worker_compute;

            let (host_fits, worker_fits, diff) = if context_size > 0 {
                let h_fits = host_total <= host_available_ram_bytes;
                let w_fits = worker_total <= worker_available_ram_bytes;
                let d = host_total.abs_diff(worker_total);
                (h_fits, w_fits, d)
            } else {
                let h_fits = host_bytes <= host_available_ram_bytes;
                let w_fits = worker_bytes <= worker_available_ram_bytes;
                let d = host_bytes.abs_diff(worker_bytes);
                (h_fits, w_fits, d)
            };

            if host_fits && worker_fits {
                found_valid_split = true;
                if diff < min_load_diff {
                    min_load_diff = diff;
                    best_split_k = k;
                }
            }
        }

        // Compute final allocations using best_split_k
        let final_host_layers = best_split_k + 1;
        let final_worker_layers = total_layers.saturating_sub(best_split_k + 1);

        let mut host_weights = embedding_bytes;
        for i in 0..=best_split_k {
            if let Some((_, b)) = layer_map.get(&i) {
                host_weights += b;
            }
        }

        let worker_lm_head_bytes = if lm_head_bytes > 0 {
            lm_head_bytes
        } else {
            embedding_bytes
        };
        let mut worker_weights = output_norm_bytes + worker_lm_head_bytes;
        for i in (best_split_k + 1)..total_layers {
            if let Some((_, b)) = layer_map.get(&i) {
                worker_weights += b;
            }
        }

        let host_kv_bytes = model.kv_cache_bytes(effective_ctx, final_host_layers);
        let worker_kv_bytes = model.kv_cache_bytes(effective_ctx, final_worker_layers);
        let host_compute_bytes = if final_host_layers > 0 {
            model.compute_buffer_bytes(512)
        } else {
            0
        };
        let worker_compute_bytes = if final_worker_layers > 0 {
            model.compute_buffer_bytes(512)
        } else {
            0
        };

        let host_total_bytes = host_weights + host_kv_bytes + host_compute_bytes;
        let worker_total_bytes = worker_weights + worker_kv_bytes + worker_compute_bytes;

        let host_ram_fits = found_valid_split
            && (if context_size > 0 {
                host_total_bytes <= host_available_ram_bytes
            } else {
                host_weights <= host_available_ram_bytes
            });
        let worker_ram_fits = found_valid_split
            && (if context_size > 0 {
                worker_total_bytes <= worker_available_ram_bytes
            } else {
                worker_weights <= worker_available_ram_bytes
            });

        let full_kv = model.kv_cache_bytes(effective_ctx, total_layers);
        let full_compute = model.compute_buffer_bytes(512);
        let can_execute_on_host_alone = if context_size > 0 {
            (total_model_weights_bytes + full_kv + full_compute) <= host_available_ram_bytes
        } else {
            total_model_weights_bytes <= host_available_ram_bytes
        };
        let can_execute_on_worker_alone = if context_size > 0 {
            (total_model_weights_bytes + full_kv + full_compute) <= worker_available_ram_bytes
        } else {
            total_model_weights_bytes <= worker_available_ram_bytes
        };
        let can_execute_hybrid_distributed = found_valid_split && host_ram_fits && worker_ram_fits;

        // Activation tensor size per token:
        // In llama.cpp RPC layer splitting, activations are transferred in FP32 (4 bytes per element)
        // across two distinct tensors (ffn_inp and ffn_out):
        let activation_tensor_bytes_per_token = model.embedding_length * 4 * 2;
        let bytes_per_sec = (adb_link_bandwidth_mbps * 1_000_000.0) / 8.0;
        let activation_transfer_ms_est = if bytes_per_sec > 0.0 {
            (activation_tensor_bytes_per_token as f64 / bytes_per_sec) * 1000.0
        } else {
            1.0
        };

        let mut execution_blockers = Vec::new();
        if !can_execute_on_host_alone {
            execution_blockers.push(format!(
                "Standalone Host OOM: Model weights ({:.2} GB) exceed available laptop RAM ({:.2} GB). Standalone loading will trigger kernel oom-killer.",
                total_model_weights_bytes as f64 / 1e9,
                host_available_ram_bytes as f64 / 1e9
            ));
        }
        if !can_execute_hybrid_distributed {
            if !host_ram_fits {
                let req_gb = (if context_size > 0 {
                    host_total_bytes
                } else {
                    host_weights
                }) as f64
                    / 1e9;
                execution_blockers.push(format!(
                    "Host partition ({:.2} GB required) exceeds available laptop RAM ({:.2} GB).",
                    req_gb,
                    host_available_ram_bytes as f64 / 1e9
                ));
            }
            if !worker_ram_fits {
                let req_gb = (if context_size > 0 {
                    worker_total_bytes
                } else {
                    worker_weights
                }) as f64
                    / 1e9;
                execution_blockers.push(format!(
                    "Worker partition ({:.2} GB required) exceeds available mobile worker RAM ({:.2} GB).",
                    req_gb, worker_available_ram_bytes as f64 / 1e9
                ));
            }
        }
        execution_blockers.push(
            "Worker Runtime: Android phone requires an active on-device llama-rpc-server binary listening on forwarded port (tcp:50052) for genuine tensor offload.".to_string()
        );

        // In llama.cpp, --gpu-layers offloads the output projection layer first (+1)
        // plus (N - 1) repeating transformer blocks from the top of the network down.
        // Therefore, offloading final_worker_layers transformer blocks plus the output layer
        // requires passing (final_worker_layers + 1) to llama.cpp's --gpu-layers / -ngl flag.
        let recommended_gpu_layers = if final_worker_layers > 0 {
            final_worker_layers + 1
        } else {
            0
        };

        Self {
            model_name: model.model_name.clone(),
            architecture: model.architecture.clone(),
            total_layers,
            total_model_weights_bytes,
            embedding_bytes,
            output_norm_bytes,
            lm_head_bytes,
            context_size: effective_ctx,
            host_start_layer: 0,
            host_end_layer: best_split_k,
            host_layers_count: final_host_layers,
            host_weights_bytes: host_weights,
            host_kv_bytes,
            host_compute_bytes,
            host_total_bytes,
            host_ram_fits,
            worker_start_layer: best_split_k + 1,
            worker_end_layer: total_layers.saturating_sub(1),
            worker_layers_count: final_worker_layers,
            worker_weights_bytes: worker_weights,
            worker_kv_bytes,
            worker_compute_bytes,
            worker_total_bytes,
            worker_ram_fits,
            recommended_gpu_layers,
            activation_tensor_bytes_per_token,
            activation_transfer_ms_est,
            adb_link_bandwidth_mbps,
            can_execute_on_host_alone,
            can_execute_on_worker_alone,
            can_execute_hybrid_distributed,
            execution_blockers,
        }
    }
}
