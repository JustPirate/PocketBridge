mod common;
use pocketbridge_host::gateway::{
    execute_model_inference, extract_generation_from_stdout, tokenize_for_streaming,
    InferenceParams,
};
use std::path::Path;

static FS_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// RAII Guard to ensure a file is renamed back to original name even on panic
struct FileRenameGuard {
    original_path: std::path::PathBuf,
    temp_path: std::path::PathBuf,
    active: bool,
}

impl FileRenameGuard {
    fn new(original: &Path, temp: &Path) -> std::io::Result<Self> {
        std::fs::rename(original, temp)?;
        Ok(Self {
            original_path: original.to_path_buf(),
            temp_path: temp.to_path_buf(),
            active: true,
        })
    }

    fn restore(&mut self) {
        if self.active {
            let _ = std::fs::rename(&self.temp_path, &self.original_path);
            self.active = false;
        }
    }
}

impl Drop for FileRenameGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

// ==============================================================================
// 1. EMPIRICAL TEST: execute_model_inference with build-host/bin/llama-cli
// ==============================================================================

#[tokio::test]
async fn test_empirical_execute_model_inference_with_build_host_binary() {
    let _lock = FS_TEST_LOCK.lock().await;
    let project_root = pocketbridge_core::resolve_project_root();
    let build_host_cli = project_root.join("third_party/llama.cpp/build-host/bin/llama-cli");
    assert!(
        build_host_cli.exists(),
        "build-host llama-cli binary must exist at {}",
        build_host_cli.display()
    );

    let Some(model_path_buf) = common::find_test_model_path() else {
        eprintln!("Skipping test_empirical_execute_model_inference_with_build_host_binary: no local GGUF model found");
        return;
    };
    let model_path = model_path_buf.as_path();

    // 1. Verify build-host binary execution directly without LD_LIBRARY_PATH reproduces exit 127
    let unconfigured_output = tokio::process::Command::new(&build_host_cli)
        .arg("--version")
        .output()
        .await
        .expect("Subprocess spawn must succeed");

    let code = unconfigured_output.status.code();
    assert!(
        code == Some(0) || code == Some(127),
        "Expected clean exit 0 or symbol lookup error 127, got: {:?}",
        code
    );
    if code == Some(127) {
        let stderr_str = String::from_utf8_lossy(&unconfigured_output.stderr);
        assert!(
            stderr_str.contains("symbol lookup error"),
            "Expected symbol lookup error without LD_LIBRARY_PATH, got: {}",
            stderr_str
        );
    }

    // 2. Verify that execute_model_inference succeeds without exit 127
    let prompt = "Reply with one word: Pong";
    let result = execute_model_inference(&InferenceParams {
        model_path: model_path.to_path_buf(),
        model_name: "Llama-3.2-1B-Instruct-Q4_K_M.gguf".to_string(),
        prompt: prompt.to_string(),
        host_layers: 16,  // all host layers
        worker_layers: 0, // 0 worker layers (local fallback mode)
        rpc_port: 0,      // rpc_port = 0
        ctx_size: 512,
        num_predict: 8,
        num_threads: 4,
        is_chat: false,
    })
    .await;

    assert!(
        result.is_ok(),
        "execute_model_inference must succeed with build-host binary, got error: {:?}",
        result.err()
    );

    let output = result.unwrap();
    println!("Inference output from build-host binary: {:?}", output);
    assert!(
        !output.starts_with("PocketBridge: "),
        "Must NOT prepend synthetic 'PocketBridge: ' prefix"
    );
    let tokens = output.trim();
    assert!(!tokens.is_empty(), "Generated tokens must not be empty");
    assert!(
        !tokens.contains("symbol lookup error"),
        "No linker errors should leak into output"
    );
}

// ==============================================================================
// 2. EMPIRICAL TEST: Clean Fallback to /usr/bin/llama-cli when build-host fails
// ==============================================================================

#[tokio::test]
async fn test_empirical_execute_model_inference_fallback_to_usr_bin() {
    let _lock = FS_TEST_LOCK.lock().await;
    let Some(model_path_buf) = common::find_test_model_path() else {
        eprintln!("Skipping test_empirical_execute_model_inference_fallback_to_usr_bin: no local GGUF model found");
        return;
    };
    let project_root = pocketbridge_core::resolve_project_root();
    let build_host_cli = project_root.join("third_party/llama.cpp/build-host/bin/llama-cli");
    let temp_rename_cli =
        project_root.join("third_party/llama.cpp/build-host/bin/llama-cli.challenger_tmp");
    let system_cli = std::path::PathBuf::from("/usr/bin/llama-cli");

    if !system_cli.exists() {
        eprintln!("Skipping test_empirical_execute_model_inference_fallback_to_usr_bin: /usr/bin/llama-cli not installed");
        return;
    }

    // Temporarily rename build-host binary so execute_model_inference must use /usr/bin/llama-cli
    let mut guard = FileRenameGuard::new(&build_host_cli, &temp_rename_cli)
        .expect("Temporary rename of build-host binary failed");

    assert!(
        !build_host_cli.exists(),
        "build-host binary should now be hidden"
    );
    assert!(temp_rename_cli.exists(), "temp binary must exist");

    let prompt = "Say the word Success";

    let result = execute_model_inference(&InferenceParams {
        model_path: model_path_buf,
        model_name: "Llama-3.2-1B-Instruct-Q4_K_M.gguf".to_string(),
        prompt: prompt.to_string(),
        host_layers: 16,
        worker_layers: 0,
        rpc_port: 0,
        ctx_size: 512,
        num_predict: 6,
        num_threads: 4,
        is_chat: false,
    })
    .await;

    // Restore binary immediately
    guard.restore();
    assert!(
        build_host_cli.exists(),
        "build-host binary must be restored"
    );

    assert!(
        result.is_ok(),
        "execute_model_inference must fall back cleanly to /usr/bin/llama-cli! Got: {:?}",
        result.err()
    );

    let output = result.unwrap();
    println!(
        "Inference output from /usr/bin/llama-cli fallback: {:?}",
        output
    );
    assert!(
        !output.starts_with("PocketBridge: "),
        "Fallback output must NOT prepend synthetic 'PocketBridge: ' prefix"
    );
    let content = output.trim();
    assert!(
        !content.is_empty(),
        "Fallback generation must produce non-empty tokens"
    );
}

// ==============================================================================
// 3. EMPIRICAL TEST: extract_generation_from_stdout on Metadata & Error Logs
// ==============================================================================

#[test]
fn test_empirical_extract_generation_metadata_and_fatal_errors_return_empty() {
    let prompt = "Explain distributed computing";

    // Subcase 3.1: Pure llama.cpp metadata banners without prompt marker
    let metadata_cases = [
        // Standard banner output
        "build: b11429-d812350493\nmodel: /models/Llama-3.2-1B.gguf\nftype: Q4_K - Medium\nmodalities: text\n",
        // System info banner
        "system_info: n_threads = 8 / 16 | AVX = 1 | AVX2 = 1 | FMA = 1 | NEON = 0 | ARM_FMA = 0\n",
        // Available commands
        "available commands:\n  /exit or Ctrl+C     stop or exit\n  /regen              regenerate\n  /clear              clear\n",
        // Box drawing banners
        "▄▄ ▄▄\n██ ██\n██ ██  ▀▀█▄ ███▄███▄\nLoading model... | - \\ | / -\n",
        // Combined metadata with exit
        "build: 11429\nmain: model loaded\nusing custom system prompt\nExiting...\n",
        // Only exit banner
        "Exiting...\n",
        // Empty or whitespace
        "",
        "   \n\t\n  ",
    ];

    for (i, meta) in metadata_cases.iter().enumerate() {
        let extracted = extract_generation_from_stdout(meta, prompt);
        assert_eq!(
            extracted, "",
            "Metadata case {} leaked into extracted output! Got: {:?}",
            i, extracted
        );
    }

    // Subcase 3.2: Fatal error logs without prompt marker
    let fatal_error_cases = [
        "llama_model_load: error loading model: file is corrupted\nllama_init_from_file: failed to load model\n",
        "third_party/llama.cpp/build-host/bin/llama-cli: symbol lookup error: /usr/lib/libllama-server-impl.so: undefined symbol: _ZN16common_peg_arena4load\n",
        "error: --model is required\nusage: llama-cli -m model.gguf\n",
        "segmentation fault (core dumped)\n",
        "the server exited before becoming ready\n",
        "ggml_init: failed to allocate memory\nerror: out of memory\n",
        "srv error: cannot open socket\nfailed to bind\n",
        "cannot access model file: Permission denied\n",
    ];

    for (i, err_log) in fatal_error_cases.iter().enumerate() {
        let extracted = extract_generation_from_stdout(err_log, prompt);
        assert_eq!(
            extracted, "",
            "Fatal error log case {} leaked into extracted output! Got: {:?}",
            i, extracted
        );
    }
}

// ==============================================================================
// 4. EMPIRICAL TEST: Markdown Code Blocks, Tables, and Lists Preservation
// ==============================================================================

#[test]
fn test_empirical_extract_generation_preserves_markdown_formatting() {
    let prompt = "Show me Rust examples, tables, and lists";

    // Complex Markdown containing code block with indentation, table, and nested list
    let genuine_generation = r#"Here is the requested information:

### 1. Code Block
```rust
pub fn process_tensor(input: &[f32]) -> Vec<f32> {
    input
        .iter()
        .map(|&x| {
            if x > 0.0 {
                x * 2.0
            } else {
                0.0
            }
        })
        .collect()
}
```

### 2. Markdown Table
| Layer Index | Partition Target | Memory (MB) |
|---|---|---|
| 0..7 | Host System | 1024 |
| 8..15 | Worker Phone | 768 |

### 3. Nested List
- Engine initialization
  - Step A: Verify GGUF header
  - Step B: Compute layer boundaries
- Dispatch execution
  1. Primary RPC handshake
  2. Stream chunk generation"#;

    // Simulate llama-cli stdout with prompt echo '> ', the markdown generation, and trailing banners
    let stdout = format!(
        "build: b11429\n> {}\n{}\n\n[ Prompt: 210.5 t/s | Generation: 52.8 t/s ]\nExiting...",
        prompt, genuine_generation
    );

    let extracted = extract_generation_from_stdout(&stdout, prompt);

    assert_eq!(
        extracted, genuine_generation,
        "Markdown formatting diverged from genuine generation!\n--- Expected ---\n{}\n--- Got ---\n{}",
        genuine_generation, extracted
    );

    // Verify critical formatting elements are preserved
    assert!(
        extracted.contains("```rust\npub fn process_tensor"),
        "Code fence preserved"
    );
    assert!(
        extracted.contains("        .map(|&x| {"),
        "Deep 8-space indentation preserved"
    );
    assert!(
        extracted.contains("| Layer Index | Partition Target | Memory (MB) |"),
        "Table header preserved"
    );
    assert!(
        extracted.contains("|---|---|---|"),
        "Table separator preserved"
    );
    assert!(
        extracted.contains("  - Step A: Verify GGUF header"),
        "Nested list indentation preserved"
    );
    assert!(
        !extracted.contains("[ Prompt:"),
        "Timing banner was stripped"
    );
    assert!(
        !extracted.contains("Exiting..."),
        "Exit banner was stripped"
    );
}

// ==============================================================================
// 5. EMPIRICAL TEST: Streaming Token Bit-Identity Invariant
// ==============================================================================

#[test]
fn test_empirical_streaming_token_bit_identity_property() {
    let test_inputs = vec![
        "",
        "a",
        "hello",
        "hello world",
        "   leading whitespace",
        "trailing whitespace   ",
        "multiple   spaces   and   tabs\t\tand\nnewlines\r\nCRLF",
        "{\n  \"model\": \"llama3\",\n  \"stream\": true\n}\n",
        "```rust\nfn main() {\n    println!(\"Hello!\");\n}\n```",
        "| A | B |\n|---|---|\n| 1 | 2 |\n",
        "- item 1\n  - subitem 1a\n  - subitem 1b\n- item 2\n",
        "🦀 Unicode 🚀 Test ⚡ PocketBridge 🌍 Galaxy S25 📱 Snapdragon 8 Elite",
        "Line 1\n\n\nLine 2 with trailing spaces    \nLine 3",
        "1234567890!@#$%^&*()_+~`-={}|[]\\:\";'<>?,./",
    ];

    for (i, input) in test_inputs.iter().enumerate() {
        let tokens = tokenize_for_streaming(input);
        let reconstructed = tokens.concat();
        assert_eq!(
            reconstructed, *input,
            "Bit-identity property (tokens.concat() == input) FAILED on case #{}: {:?}\nTokens: {:?}",
            i, input, tokens
        );

        // Also verify token bounds: every token must be non-empty unless original input was empty
        if !input.is_empty() {
            assert!(
                !tokens.is_empty(),
                "Non-empty input must yield non-empty tokens"
            );
            for (t_idx, token) in tokens.iter().enumerate() {
                assert!(
                    !token.is_empty(),
                    "Token #{} in case #{} is empty!",
                    t_idx,
                    i
                );
            }
        } else {
            assert!(tokens.is_empty(), "Empty input must yield empty token list");
        }
    }
}

// ==============================================================================
// 6. EMPIRICAL TEST: Generation Containing "error" Words Preserved with Prompt Echo
// ==============================================================================

#[test]
fn test_empirical_generation_containing_error_words_with_prompt_echo() {
    let prompt = "How do I handle errors in Rust?";
    let answer = "In Rust, errors are handled using the `Result<T, E>` enum. For example, `std::io::Error` represents I/O errors.";

    let stdout = format!(
        "> {}\n{}\n\n[ Prompt: 100.0 t/s | Generation: 40.0 t/s ]\nExiting...",
        prompt, answer
    );
    let extracted = extract_generation_from_stdout(&stdout, prompt);

    assert_eq!(
        extracted, answer,
        "Legitimate generation containing the word 'error' must NOT be filtered out when prompt echo is present! Got: {:?}",
        extracted
    );
}

// ==============================================================================
// 7. EMPIRICAL TEST: Fuzz / Property Stress Test for Streaming Bit-Identity
// ==============================================================================

#[test]
fn test_empirical_large_fuzz_streaming_token_identity() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let sample_chars = [
        'a', 'b', 'c', '1', '2', ' ', ' ', '\t', '\n', '\r', '🦀', '🔥', '⚙', '“', '”', '—', '\'',
        '"', '\\', '/', '<', '>', '|', '-', '_', '*', '#', '`', '\0',
    ];

    for seed in 0..100u64 {
        let mut hasher = DefaultHasher::new();
        seed.hash(&mut hasher);
        let h = hasher.finish();

        let len = (h % 500) as usize + 1;
        let mut s = String::with_capacity(len);
        for i in 0..len {
            let idx = ((h.wrapping_mul(i as u64 + 1)) as usize) % sample_chars.len();
            s.push(sample_chars[idx]);
        }

        let tokens = tokenize_for_streaming(&s);
        let reconstructed = tokens.concat();
        assert_eq!(
            reconstructed,
            s,
            "Fuzz property test failed on seed {}: length {}\nOriginal: {:?}\nReconstructed: {:?}",
            seed,
            s.len(),
            s,
            reconstructed
        );
    }
}
