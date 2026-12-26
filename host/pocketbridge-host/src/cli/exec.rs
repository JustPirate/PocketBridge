use anyhow::{Context, Result};
use pocketbridge_core::{AdapterRegistry, PartitionStrategy};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[derive(Debug, PartialEq, Eq)]
pub enum ExecTarget {
    LocalBinary { program: String, args: Vec<String> },
    RegisteredAdapter { adapter_id: String },
}

/// Validate whether the given command can be executed locally or via an adapter,
/// rejecting arbitrary remote binary execution honestly and early.
pub fn validate_exec_target(
    program: &str,
    args: &[String],
    manual_ratio: Option<f64>,
) -> Result<ExecTarget> {
    if program.trim().is_empty() {
        anyhow::bail!("No command specified. Usage: pocketbridge exec -- [COMMAND] [ARGS...]");
    }

    let norm = program.to_lowercase();
    let registry = AdapterRegistry::with_all_standard();

    let matched_adapter = match norm.as_str() {
        "chunk_transform" | "chunk" | "chunk_transform.v1" => Some("chunk_transform.v1"),
        "image_batch" | "image" | "image-batch" | "image_batch.v1" => Some("image_batch.v1"),
        "data_analytics" | "analytics" | "data-analytics" | "data_analytics.v1" => {
            Some("data_analytics.v1")
        }
        "llm_pipeline" | "llm" | "llama" | "llm-llama" | "llm_pipeline.v1" => {
            Some("llm_pipeline.v1")
        }
        "ai_whisper" | "whisper" | "ai-whisper" | "ai_whisper.v1" => Some("ai_whisper.v1"),
        "browser_cdp" | "browser" | "browser-cdp" | "browser_cdp.v1" => Some("browser_cdp.v1"),
        "media_ffmpeg" | "ffmpeg" | "media-ffmpeg" | "media_ffmpeg.v1" => Some("media_ffmpeg.v1"),
        "phone_cluster" | "cluster" | "phone-cluster" | "phone_cluster.v1" => {
            Some("phone_cluster.v1")
        }
        other => {
            if registry.get(other).is_some() {
                Some(other)
            } else {
                None
            }
        }
    };

    if let Some(adapter_id) = matched_adapter {
        return Ok(ExecTarget::RegisteredAdapter {
            adapter_id: adapter_id.to_string(),
        });
    }

    if let Some(ratio) = manual_ratio {
        if ratio < 0.99 {
            anyhow::bail!(
                "Remote execution of arbitrary binary '{}' is not supported.\n\
                 Android worker devices cannot execute host Linux ELF binaries.\n\
                 Distributed execution is only supported for registered workload adapters \
                 (e.g., chunk_transform, image_batch, data_analytics, llm_pipeline, ai_whisper, browser_cdp, media_ffmpeg, phone_cluster) or pre-installed compute plugins.\n\
                 Use 'pocketbridge run -a <adapter>' for distributed execution, or run locally without offload.",
                program
            );
        }
    }

    Ok(ExecTarget::LocalBinary {
        program: program.to_string(),
        args: args.to_vec(),
    })
}

pub async fn run(
    cmd: &[String],
    strategy_str: &str,
    manual_ratio: Option<f64>,
    input_file: Option<&str>,
    port: u16,
    approve: bool,
) -> Result<()> {
    if cmd.is_empty() {
        anyhow::bail!("No command specified. Usage: pocketbridge exec -- [COMMAND] [ARGS...]");
    }

    let program = &cmd[0];
    let args = &cmd[1..];

    let target = validate_exec_target(program, args, manual_ratio)?;

    match target {
        ExecTarget::RegisteredAdapter { adapter_id } => {
            println!("PocketBridge Registered Adapter Proxy");
            println!("==========================================================================");
            println!("Dispatching to registered workload adapter: {}", adapter_id);
            println!(
                "For full configuration options, use: pocketbridge run -a {}",
                adapter_id
            );
            println!("--------------------------------------------------------------------------");
            crate::cli::run::execute(
                &adapter_id,
                50_000,
                20,
                0x123456789ABCDEF0,
                "grayscale_invert",
                256,
                256,
                false,
                false,
                true,
                manual_ratio,
                1.0,
                1.15,
                port,
                approve,
            )
            .await
        }
        ExecTarget::LocalBinary { program, args } => {
            let strategy = match strategy_str.to_lowercase().as_str() {
                "line" | "lines" | "text" => PartitionStrategy::LineRecord,
                "byte" | "bytes" | "stream" => PartitionStrategy::ByteChunk,
                "item" | "items" | "files" => PartitionStrategy::ItemList,
                _ => PartitionStrategy::LineRecord,
            };

            println!(
                "PocketBridge Process Execution Proxy (v{})",
                env!("CARGO_PKG_VERSION")
            );
            println!("==========================================================================");
            println!("Target Command:       {} {}", program, args.join(" "));
            println!("Stream Strategy:      {:?}", strategy);
            println!(
                "Execution Target:     Local Host (arbitrary remote binary offload unsupported)"
            );
            println!("--------------------------------------------------------------------------");

            let raw_input = if let Some(path) = input_file {
                tokio::fs::read_to_string(path)
                    .await
                    .context(format!("Failed reading input file {path}"))?
            } else {
                String::new()
            };

            let t_start = std::time::Instant::now();
            println!(">> Executing process on local host...");

            let mut child = Command::new(&program)
                .args(&args)
                .stdin(if !raw_input.is_empty() {
                    Stdio::piped()
                } else {
                    Stdio::inherit()
                })
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .context(format!("Failed executing '{program}'"))?;

            if !raw_input.is_empty() {
                if let Some(mut stdin) = child.stdin.take() {
                    stdin.write_all(raw_input.as_bytes()).await?;
                }
            }

            let status = child.wait().await?;
            println!(
                "\n--------------------------------------------------------------------------"
            );
            println!(
                "Local Wall-Clock Time: {:.2} ms (exit code: {:?})",
                t_start.elapsed().as_secs_f64() * 1000.0,
                status.code()
            );
            println!("==========================================================================");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_empty_command() {
        assert!(validate_exec_target("", &[], None).is_err());
        assert!(validate_exec_target("   ", &[], None).is_err());
    }

    #[test]
    fn test_validate_arbitrary_binary_local() {
        let res = validate_exec_target("tr", &[":lower:".into(), ":upper:".into()], None).unwrap();
        match res {
            ExecTarget::LocalBinary { program, args } => {
                assert_eq!(program, "tr");
                assert_eq!(args.len(), 2);
            }
            _ => panic!("Expected LocalBinary"),
        }

        let res_100 = validate_exec_target("awk", &["{print $1}".into()], Some(1.0)).unwrap();
        match res_100 {
            ExecTarget::LocalBinary { program, .. } => assert_eq!(program, "awk"),
            _ => panic!("Expected LocalBinary"),
        }
    }

    #[test]
    fn test_validate_arbitrary_binary_remote_rejection() {
        let err = validate_exec_target("tr", &[], Some(0.5)).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Remote execution of arbitrary binary 'tr' is not supported"));
        assert!(msg.contains("Android worker devices cannot execute host Linux ELF binaries"));
        assert!(msg.contains("pocketbridge run -a <adapter>"));

        let err_zero = validate_exec_target("grep", &[], Some(0.0)).unwrap_err();
        assert!(err_zero
            .to_string()
            .contains("Remote execution of arbitrary binary 'grep' is not supported"));
    }

    #[test]
    fn test_validate_registered_adapter_dispatch() {
        let res = validate_exec_target("chunk_transform", &[], Some(0.5)).unwrap();
        match res {
            ExecTarget::RegisteredAdapter { adapter_id } => {
                assert_eq!(adapter_id, "chunk_transform.v1");
            }
            _ => panic!("Expected RegisteredAdapter"),
        }

        let res_img = validate_exec_target("image_batch.v1", &[], None).unwrap();
        match res_img {
            ExecTarget::RegisteredAdapter { adapter_id } => {
                assert_eq!(adapter_id, "image_batch.v1");
            }
            _ => panic!("Expected RegisteredAdapter"),
        }

        let res_whisper = validate_exec_target("ai_whisper", &[], Some(0.5)).unwrap();
        match res_whisper {
            ExecTarget::RegisteredAdapter { adapter_id } => {
                assert_eq!(adapter_id, "ai_whisper.v1");
            }
            _ => panic!("Expected RegisteredAdapter"),
        }
    }
}
