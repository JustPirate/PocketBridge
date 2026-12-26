use pocketbridge_core::{discover_models, DistributedLayerPlan, GgufModel};
use std::io::Write;
use std::path::{Path, PathBuf};

fn find_model_matching(pattern: &str) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("POCKETBRIDGE_TEST_MODEL") {
        let pb = PathBuf::from(p);
        if pb.is_file()
            && pb
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.contains(pattern))
                .unwrap_or(false)
        {
            return Some(pb);
        }
    }
    discover_models(&[])
        .into_iter()
        .find(|m| m.name.contains(pattern))
        .map(|m| m.path)
}

#[test]
fn test_invalid_model_path_fails_safely() {
    let non_existent = Path::new("/path/does/not/exist/model.gguf");
    let res = GgufModel::open(non_existent);
    assert!(res.is_err(), "Non-existent model path must return Err");
}

#[test]
fn test_corrupt_gguf_magic_fails_safely() {
    let mut temp = tempfile::NamedTempFile::new().unwrap();
    // Write 16 dummy bytes that are NOT GGUF magic ('GGUF' = 0x46554747)
    temp.write_all(b"NOT_A_VALID_GGUF").unwrap();
    temp.flush().unwrap();

    let res = GgufModel::open(temp.path());
    assert!(
        res.is_err(),
        "Corrupt file without GGUF magic must return Err"
    );
    let err_str = res.unwrap_err().to_string();
    assert!(
        err_str.contains("Invalid GGUF magic"),
        "Error should cite invalid magic: {}",
        err_str
    );
}

#[test]
fn test_low_phone_memory_rejection() {
    let Some(model_path) = find_model_matching("Llama-3.2-3B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("3B model should parse");

    // Host has 10 GB, but phone worker has only 250 MB safe RAM (far below even 1 layer + tied output requirements of ~387 MB)
    let host_ram = 10_000_000_000u64;
    let worker_ram = 250_000_000u64; // 250 MB
    let plan = DistributedLayerPlan::plan(&model, host_ram, worker_ram, 350.0);

    assert!(
        !plan.worker_ram_fits,
        "Worker partition must not fit in 250 MB"
    );
    assert!(
        !plan.can_execute_hybrid_distributed,
        "Hybrid execution must be rejected when worker RAM is insufficient"
    );
    assert!(
        !plan.execution_blockers.is_empty(),
        "Must record execution blockers when worker cannot fit assigned layers"
    );
    let blockers_text = plan.execution_blockers.join(" ");
    assert!(
        blockers_text.contains("Worker partition") || blockers_text.contains("exceeds available"),
        "Blocker message must describe worker partition overflow: {}",
        blockers_text
    );
}

#[test]
fn test_insufficient_safe_memory_combined_rejection() {
    let Some(model_path) = find_model_matching("Llama-3.2-3B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("3B model should parse");

    // Both host and worker have severely restricted memory (e.g. 500 MB each, total 1 GB for a 2 GB model)
    let host_ram = 500_000_000u64;
    let worker_ram = 500_000_000u64;
    let plan = DistributedLayerPlan::plan(&model, host_ram, worker_ram, 350.0);

    assert!(!plan.host_ram_fits);
    assert!(!plan.worker_ram_fits);
    assert!(!plan.can_execute_on_host_alone);
    assert!(!plan.can_execute_on_worker_alone);
    assert!(!plan.can_execute_hybrid_distributed);
    assert!(plan.execution_blockers.len() >= 2);
}

#[test]
fn test_real_1b_automatic_partitioning() {
    let Some(model_path) = find_model_matching("Llama-3.2-1B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("1B model should parse");
    assert_eq!(model.block_count, 16);
    assert_eq!(model.embedding_length, 2048);

    // Host 10.5 GB, Worker 2.8 GB
    let plan = DistributedLayerPlan::plan(&model, 10_500_000_000, 2_800_000_000, 350.0);

    assert_eq!(plan.total_layers, 16);
    assert_eq!(plan.host_layers_count, 8);
    assert_eq!(plan.worker_layers_count, 8);
    assert_eq!(plan.recommended_gpu_layers, 9);
    assert!(plan.host_ram_fits);
    assert!(plan.worker_ram_fits);
    assert!(plan.can_execute_hybrid_distributed);
    assert_eq!(plan.host_start_layer, 0);
    assert_eq!(plan.host_end_layer, 7);
    assert_eq!(plan.worker_start_layer, 8);
    assert_eq!(plan.worker_end_layer, 15);
}

#[test]
fn test_real_3b_automatic_partitioning() {
    let Some(model_path) = find_model_matching("Llama-3.2-3B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("3B model should parse");
    assert_eq!(model.block_count, 28);
    assert_eq!(model.embedding_length, 3072);

    // Host 10.5 GB, Worker 2.8 GB
    let plan = DistributedLayerPlan::plan(&model, 10_500_000_000, 2_800_000_000, 350.0);

    assert_eq!(plan.total_layers, 28);
    assert_eq!(plan.host_layers_count, 14);
    assert_eq!(plan.worker_layers_count, 14);
    assert_eq!(plan.recommended_gpu_layers, 15);
    assert!(plan.host_ram_fits);
    assert!(plan.worker_ram_fits);
    assert!(plan.can_execute_hybrid_distributed);
    assert_eq!(plan.host_start_layer, 0);
    assert_eq!(plan.host_end_layer, 13);
    assert_eq!(plan.worker_start_layer, 14);
    assert_eq!(plan.worker_end_layer, 27);
}

#[test]
fn test_tied_embeddings_accounted_on_worker() {
    let Some(model_path) = find_model_matching("Llama-3.2-3B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("3B model should parse");
    let plan = DistributedLayerPlan::plan(&model, 10_500_000_000, 2_800_000_000, 350.0);

    // In Llama 3.2, output.weight is tied to token_embd.weight.
    // The worker must allocate memory for this vocabulary projection matrix.
    assert!(
        plan.embedding_bytes > 0,
        "Embedding table size must be positive"
    );
    // Worker weights must exceed just the raw layer weights due to output projection
    let raw_layer_weights =
        plan.total_model_weights_bytes - plan.embedding_bytes - plan.output_norm_bytes;
    let expected_worker_half = raw_layer_weights / 2;
    assert!(
        plan.worker_weights_bytes >= expected_worker_half + plan.embedding_bytes,
        "Worker weights must include duplicated tied embedding table for LM head"
    );
}

#[test]
fn test_kv_cache_scaling_with_context() {
    let Some(model_path) = find_model_matching("Llama-3.2-3B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("3B model should parse");

    let kv_512 = model.kv_cache_bytes(512, 14);
    let kv_2048 = model.kv_cache_bytes(2048, 14);
    let kv_8192 = model.kv_cache_bytes(8192, 14);

    assert_eq!(
        kv_2048,
        kv_512 * 4,
        "KV cache must scale linearly with context size"
    );
    assert_eq!(
        kv_8192,
        kv_2048 * 4,
        "KV cache must scale linearly with context size"
    );
}

#[test]
fn test_plan_with_context_accounts_for_kv_and_compute() {
    let Some(model_path) = find_model_matching("Llama-3.2-3B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("3B model should parse");

    // Host 10.5 GB, Worker 2.8 GB, 2048 context size
    let plan =
        DistributedLayerPlan::plan_with_context(&model, 10_500_000_000, 2_800_000_000, 2048, 350.0);

    assert_eq!(plan.total_layers, 28);
    assert_eq!(plan.host_layers_count, 14);
    assert_eq!(plan.worker_layers_count, 14);
    assert_eq!(plan.recommended_gpu_layers, 15);
    assert!(plan.host_kv_bytes > 0, "Host KV cache must be positive");
    assert!(plan.worker_kv_bytes > 0, "Worker KV cache must be positive");
    assert!(
        plan.host_compute_bytes > 0,
        "Host compute buffer must be positive"
    );
    assert!(
        plan.worker_compute_bytes > 0,
        "Worker compute buffer must be positive"
    );
    assert_eq!(
        plan.host_total_bytes,
        plan.host_weights_bytes + plan.host_kv_bytes + plan.host_compute_bytes,
        "Host total must equal sum of weights, KV, and compute"
    );
    assert_eq!(
        plan.worker_total_bytes,
        plan.worker_weights_bytes + plan.worker_kv_bytes + plan.worker_compute_bytes,
        "Worker total must equal sum of weights, KV, and compute"
    );
    assert!(plan.worker_ram_fits);
    assert!(plan.host_ram_fits);
    assert!(plan.can_execute_hybrid_distributed);
}

#[test]
fn test_plan_with_context_constrains_worker_allocation_safely() {
    let Some(model_path) = find_model_matching("Llama-3.2-3B") else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("3B model should parse");

    // Worker only has 800 MB safe RAM.
    // 14 layers require ~1.23 GB (1065 weights + 104 KV + 66 compute).
    // The planner must reduce worker layers until it safely fits or reject.
    let plan =
        DistributedLayerPlan::plan_with_context(&model, 10_500_000_000, 800_000_000, 2048, 350.0);

    if plan.can_execute_hybrid_distributed {
        assert!(
            plan.worker_total_bytes <= 800_000_000,
            "Worker total bytes must not exceed 800 MB safe limit"
        );
        assert!(
            plan.worker_layers_count < 14,
            "Worker layers must be clamped to less than 14"
        );
    } else {
        assert!(!plan.worker_ram_fits);
    }
}
