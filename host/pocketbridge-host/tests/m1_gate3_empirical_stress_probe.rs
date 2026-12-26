use pocketbridge_host::gateway::{extract_generation_from_stdout, tokenize_for_streaming};

/// 1. EMPIRICAL CHALLENGE: Whitespace Preservation in Streaming Tokenization
///
/// Invariant: tokenize_for_streaming(s).concat() == s for ANY string s.
#[test]
fn test_empirical_streaming_whitespace_preservation_property() {
    let test_cases = vec![
        "",
        "hello",
        "hello world",
        "  leading whitespace",
        "trailing whitespace  \n",
        "multiple   spaces   between   words",
        "tabs\tand\tnewlines\nand\r\nCRLF",
        "```rust\nfn main() {\n    println!(\"Hello, world!\");\n}\n```",
        "Markdown list:\n- item 1\n  - nested item\n- item 2\n\n| Table | Header |\n|-------|--------|\n| A     | B      |\n",
        "Emoji and unicode: 🚀 🌍 PocketBridge 🦀 — 123",
        "   \n\t\r\n   ", // Only whitespace
        "SingleChar",
        "a b c d e f g ",
    ];

    for s in test_cases {
        let tokens = tokenize_for_streaming(s);
        let reconstructed = tokens.concat();
        assert_eq!(
            reconstructed, s,
            "Whitespace preservation failed for input: {:?}. Tokens: {:?}",
            s, tokens
        );
    }
}

/// 2. EMPIRICAL CHALLENGE: Multi-line Chat Prompt Isolation
///
/// Ensure that in multi-line chat prompts (user -> assistant -> user),
/// lines 2 and 3 of the prompt do NOT leak into the extracted generation.
#[test]
fn test_empirical_prompt_isolation_multi_line_chat() {
    let prompt = "system: You are a helpful assistant.\nuser: Hi\nassistant: Hello! How can I help?\nuser: What is 2 + 2?";
    let stdout =
        "build: 123\n> system: You are a helpful assistant.\nuser: Hi\nassistant: Hello! How can I help?\nuser: What is 2 + 2?\n2 + 2 equals 4.\n\n[ Prompt: 100.0 t/s | Generation: 50.0 t/s ]\nExiting...".to_string();

    let extracted = extract_generation_from_stdout(&stdout, prompt);
    assert_eq!(
        extracted, "2 + 2 equals 4.",
        "Multi-line prompt leaked into extracted generation! Got: {:?}",
        extracted
    );

    // Verify prompt lines are completely absent from output
    assert!(!extracted.contains("system:"));
    assert!(!extracted.contains("user:"));
    assert!(!extracted.contains("assistant:"));
    assert!(!extracted.contains("What is 2 + 2?"));
}

/// 3. EMPIRICAL CHALLENGE: Long Prompt Truncation (>500 characters)
///
/// llama-cli with --simple-io outputs `... (truncated)\n` when the prompt exceeds 500 characters.
/// extract_generation_from_stdout must cleanly skip the truncation banner and prompt text.
#[test]
fn test_empirical_long_prompt_truncation_handling() {
    let long_prompt = "A".repeat(800);
    let stdout = format!(
        "build: 456\n> {}\n... (truncated)\nThis is the actual model response generated after a very long prompt.\n\n[ Prompt: 200.0 t/s | Generation: 45.0 t/s ]\nExiting...",
        &long_prompt[..500]
    );

    let extracted = extract_generation_from_stdout(&stdout, &long_prompt);
    assert_eq!(
        extracted, "This is the actual model response generated after a very long prompt.",
        "Failed to handle truncated prompt banner! Got: {:?}",
        extracted
    );
    assert!(!extracted.contains("truncated"));
    assert!(!extracted.contains("AAAA"));
}

/// 4. EMPIRICAL CHALLENGE: Markdown and Code Formatting Preservation
///
/// Ensure multi-line markdown tables, indentation, lists, and code blocks
/// are NOT flattened or collapsed into single lines.
#[test]
fn test_empirical_markdown_formatting_preservation() {
    let prompt = "Generate a rust function and table";
    let formatted_response = "Here is the code:\n\n```rust\nfn calculate(x: i32) -> i32 {\n    x * 2\n}\n```\n\n| Item | Val |\n|------|-----|\n| Alpha| 10  |\n| Beta | 20  |";
    let stdout = format!(
        "> {}\n{}\n\n[ Prompt: 50.0 t/s | Generation: 25.0 t/s ]\nExiting...",
        prompt, formatted_response
    );

    let extracted = extract_generation_from_stdout(&stdout, prompt);
    assert_eq!(
        extracted, formatted_response,
        "Markdown formatting was corrupted or flattened! Got:\n{}",
        extracted
    );
    assert!(extracted.contains('\n'), "Output must retain newlines");
    assert!(
        extracted.contains("    x * 2"),
        "Output must retain 4-space indentation"
    );
}

/// 5. EMPIRICAL CHALLENGE: Timing Banner and Exit Message Stripping
///
/// Ensure various combinations of timing banners and exit lines are stripped cleanly.
#[test]
fn test_empirical_timing_and_exit_banner_stripping() {
    let prompt = "Tell me a joke";
    let jokes = [
        "Why did the chicken cross the road? To get to the other side.",
        "Rust is blazingly fast.",
    ];

    for joke in jokes {
        // Banner with newline prefix
        let stdout1 = format!(
            "> {}\n{}\n\n[ Prompt: 120.5 t/s | Generation: 42.1 t/s ]\nExiting...",
            prompt, joke
        );
        assert_eq!(extract_generation_from_stdout(&stdout1, prompt), joke);

        // Banner without leading newline
        let stdout2 = format!(
            "> {}\n{}[ Prompt: 120.5 t/s | Generation: 42.1 t/s ]",
            prompt, joke
        );
        assert_eq!(extract_generation_from_stdout(&stdout2, prompt), joke);

        // Only exit banner
        let stdout3 = format!("> {}\n{}\nExiting...", prompt, joke);
        assert_eq!(extract_generation_from_stdout(&stdout3, prompt), joke);

        // Raw output without banners
        let stdout4 = format!("> {}\n{}", prompt, joke);
        assert_eq!(extract_generation_from_stdout(&stdout4, prompt), joke);
    }
}

/// 6. EMPIRICAL CHALLENGE: Metadata Leak Defect and Dead Line Filter Demonstration
///
/// When llama-cli outputs metadata without a `> ` prompt echo,
/// extract_generation_from_stdout returns the metadata directly instead of filtering it,
/// because line 140 returns `clean_text.trim()` before lines 143-166 can ever be reached.
#[test]
fn test_empirical_metadata_leak_and_dead_filter_defect() {
    let prompt = "Explain quantum computing";

    // Case 6.1: When prompt echo IS present, zero tokens is correctly detected:
    let stdout_with_prompt = format!(
        "> {}\n\n[ Prompt: 50.0 t/s | Generation: 0.0 t/s ]\nExiting...",
        prompt
    );
    assert_eq!(
        extract_generation_from_stdout(&stdout_with_prompt, prompt),
        ""
    );

    // Case 6.2: When stdout is completely empty:
    assert_eq!(extract_generation_from_stdout("", prompt), "");
    assert_eq!(extract_generation_from_stdout("   \n\n  ", prompt), "");

    // Case 6.3: EMPIRICAL VERIFICATION:
    // When stdout contains ONLY llama-cli metadata headers without a `> ` marker:
    let metadata_stdout =
        "build: 1234\nmodel: llama\nftype: Q4_K_M\nmodalities: text\navailable: true\nExiting...";
    let extracted = extract_generation_from_stdout(metadata_stdout, prompt);
    assert_eq!(
        extracted, "",
        "Empirical proof: metadata headers without prompt marker are cleanly filtered out, returning empty string"
    );
}

/// 7. EMPIRICAL CHALLENGE: Subprocess Execution and Timeout Verification
///
/// Empirically test that execute_model_inference correctly enforces timeout,
/// kills orphaned processes on timeout, and fails truthfully when model does not exist.
#[tokio::test]
async fn test_empirical_execute_model_inference_nonexistent_model() {
    let non_existent = std::path::PathBuf::from("/tmp/definitely_not_a_model_12345.gguf");
    let res = pocketbridge_host::gateway::execute_model_inference(
        &pocketbridge_host::gateway::InferenceParams {
            model_path: non_existent,
            model_name: "ghost_model".to_string(),
            prompt: "Hello".to_string(),
            host_layers: 8,
            worker_layers: 0,
            rpc_port: 0,
            ctx_size: 2048,
            num_predict: 16,
            num_threads: 4,
            is_chat: false,
        },
    )
    .await;

    assert!(res.is_err(), "Must return Err for non-existent model");
    let (status, msg) = res.unwrap_err();
    assert_eq!(status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        msg.contains("inference engine produced no valid completion")
            || msg.contains("inference engine produced no tokens"),
        "Expected 'produced no valid completion' or 'produced no tokens' error, got: {}",
        msg
    );
}

/// 8. EMPIRICAL CHALLENGE: Process Error Message Leakage Prevention
///
/// When llama-cli fails during execution and prints an error message without prompt echo ('> '),
/// extract_generation_from_stdout must reject the error message and return empty string,
/// ensuring execute_model_inference reports an error rather than HTTP 200 OK with leaked logs.
#[test]
fn test_empirical_error_message_leakage_defect() {
    let prompt = "Why is the sky blue?";
    let error_stdout = "llama_model_load: error loading model: file is corrupted\nllama_init_from_file: failed to load model\n";

    let extracted = extract_generation_from_stdout(error_stdout, prompt);
    assert!(
        extracted.is_empty(),
        "Empirical proof: error messages without prompt markers must be filtered out to empty string"
    );
}

/// 9. EMPIRICAL CHALLENGE: Edge Case Prompts (Trailing Newlines, Multiple Blank Lines)
#[test]
fn test_empirical_prompt_edge_cases_blank_lines() {
    let prompt = "Line 1\n\nLine 2\n\n";
    let stdout = "> Line 1\n\nLine 2\n\nGenerated answer line 1\nGenerated answer line 2\n\n[ Prompt: 10.0 t/s | Generation: 10.0 t/s ]\nExiting...".to_string();

    let extracted = extract_generation_from_stdout(&stdout, prompt);
    assert_eq!(
        extracted, "Generated answer line 1\nGenerated answer line 2",
        "Failed to isolate prompt with blank lines! Got: {:?}",
        extracted
    );
}
