pub mod bench;
pub mod connect;
pub mod doctor;
pub mod exec;
pub mod fleet;
pub mod model;
pub mod plan;
pub mod plugin;
pub mod profile;
pub mod run;

use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Launch the interactive TUI dashboard (default)
    Tui,
    /// Execute a compute workload (chunk_transform, image_batch, data_analytics) locally and/or remotely
    Run {
        /// Workload adapter: chunk_transform (default), image_batch, data_analytics
        #[arg(short = 'a', long, default_value = "chunk_transform")]
        adapter: String,
        /// Number of records or images to process
        #[arg(short, long, default_value_t = 50_000)]
        records: u32,
        /// Number of mathematical rounds per record (for chunk_transform)
        #[arg(short = 'm', long, default_value_t = 20)]
        rounds: u32,
        /// PRNG seed for reproducible data generation
        #[arg(short, long, default_value_t = 0x123456789ABCDEF0)]
        seed: u64,
        /// Image processing operation (for image_batch: grayscale_invert, box_blur_3x3, downscale_half)
        #[arg(long, default_value = "grayscale_invert")]
        operation: String,
        /// Image width (for image_batch)
        #[arg(long, default_value_t = 256)]
        width: u32,
        /// Image height (for image_batch)
        #[arg(long, default_value_t = 256)]
        height: u32,
        /// Execute only on the local Linux host
        #[arg(long, default_value_t = false)]
        local_only: bool,
        /// Execute only on the remote phone worker
        #[arg(long, default_value_t = false)]
        remote_only: bool,
        /// Execute concurrently across both Host and Phone (Hybrid Co-Processing)
        #[arg(long, default_value_t = false)]
        hybrid: bool,
        /// Host workload ratio for hybrid co-processing (default: auto-calibrated from device hardware profiles)
        #[arg(long)]
        host_ratio: Option<f64>,
        /// Simulated host load capacity factor (1.0 = idle host, 0.2 = heavy host load)
        #[arg(long, default_value_t = 1.0)]
        host_load: f64,
        /// Required speedup margin to justify offloading (default: 1.15)
        #[arg(long, default_value_t = 1.15)]
        margin: f64,
        /// Port for ADB forwarding
        #[arg(short, long, default_value_t = 9876)]
        port: u16,
        /// Explicit operator approval for offload execution (required in non-interactive environments)
        #[arg(long, short = 'y', default_value_t = false)]
        approve: bool,
    },
    /// Run preflight system health diagnostics, ADB checks, and hardware audit (read-only)
    Doctor {
        /// Port for ADB worker communication
        #[arg(short, long, default_value_t = 9876)]
        port: u16,
        /// Output diagnostic report as JSON
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Evaluate explainable scheduler recommendations without executing
    Plan {
        /// Number of records to transform
        #[arg(short, long, default_value_t = 500_000)]
        records: u32,
        /// Number of mathematical rounds per record
        #[arg(short = 'm', long, default_value_t = 50)]
        rounds: u32,
        /// Simulated host load capacity factor (1.0 = idle host, 0.2 = heavy host load)
        #[arg(long, default_value_t = 1.0)]
        host_load: f64,
        /// Required speedup margin to justify offloading (default: 1.15)
        #[arg(long, default_value_t = 1.15)]
        margin: f64,
        /// Port for ADB forwarding
        #[arg(short, long, default_value_t = 9876)]
        port: u16,
    },
    /// Run ADB link throughput and latency benchmarks
    Bench {
        /// Number of repetitions per payload size
        #[arg(short, long, default_value_t = 20)]
        runs: u32,
        /// Port for ADB forwarding
        #[arg(short, long, default_value_t = 9876)]
        port: u16,
        /// Transport to benchmark: compare (default), aoa, adb, auto
        #[arg(short = 't', long, default_value = "compare")]
        transport: String,
    },
    /// Query and display hardware profiles of host and worker
    Profile {
        /// Port for ADB forwarding
        #[arg(short, long, default_value_t = 9876)]
        port: u16,
    },
    /// Verify connection with worker using HELLO and HEARTBEAT
    Connect {
        /// Port for ADB forwarding
        #[arg(short, long, default_value_t = 9876)]
        port: u16,
    },
    /// Discover connected ADB worker fleet and distribute workload with fault-tolerant work stealing
    Fleet {
        /// Workload adapter: chunk_transform (default), image_batch, data_analytics
        #[arg(short = 'a', long, default_value = "chunk_transform")]
        adapter: String,
        /// Total number of records or images to process across fleet
        #[arg(short, long, default_value_t = 100_000)]
        records: u32,
        /// Number of work chunks to divide the workload into
        #[arg(short = 'c', long, default_value_t = 8)]
        chunks: usize,
        /// Number of mathematical rounds per record
        #[arg(short = 'm', long, default_value_t = 20)]
        rounds: u32,
        /// PRNG seed
        #[arg(short, long, default_value_t = 0x123456789ABCDEF0)]
        seed: u64,
        /// Base port for ADB forwarding
        #[arg(short, long, default_value_t = 9876)]
        base_port: u16,
        /// Cancel workload after specified milliseconds (for cancellation verification)
        #[arg(long)]
        cancel_after_ms: Option<u64>,
        /// Include local host CPU as an active compute worker in the fleet
        #[arg(long)]
        include_host: bool,
    },
    /// Universal process partition proxy: divide any command between laptop and phone
    Exec {
        /// Partition strategy: line (default), byte, item
        #[arg(short = 's', long, default_value = "line")]
        strategy: String,
        /// Input file to slice and stream
        #[arg(short = 'i', long)]
        input_file: Option<String>,
        /// Explicit host ratio (e.g. 0.6 = 60% host), default: auto-calibrated from device profiles
        #[arg(long)]
        host_ratio: Option<f64>,
        /// Port for ADB forwarding
        #[arg(short, long, default_value_t = 9876)]
        port: u16,
        /// Explicit operator approval for offload execution
        #[arg(long, short = 'y', default_value_t = false)]
        approve: bool,
        /// Command and arguments to execute
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Manage modular compute plugins and AI model packages
    Plugin {
        #[command(subcommand)]
        action: plugin::PluginCommands,
    },
    /// Inspect and plan distributed neural network layers across host and worker devices
    Model {
        #[command(subcommand)]
        action: model::ModelCommands,
    },
}

pub async fn handle_command(cmd: Commands) -> Result<()> {
    match cmd {
        Commands::Tui => crate::tui::run().await,
        Commands::Run {
            adapter,
            records,
            rounds,
            seed,
            operation,
            width,
            height,
            local_only,
            remote_only,
            hybrid,
            host_ratio,
            host_load,
            margin,
            port,
            approve,
        } => {
            run::execute(
                &adapter,
                records,
                rounds,
                seed,
                &operation,
                width,
                height,
                local_only,
                remote_only,
                hybrid,
                host_ratio,
                host_load,
                margin,
                port,
                approve,
            )
            .await
        }
        Commands::Doctor { port, json } => doctor::run(port, json).await,
        Commands::Plan {
            records,
            rounds,
            host_load,
            margin,
            port,
        } => plan::run(records, rounds, host_load, margin, port).await,
        Commands::Bench {
            runs,
            port,
            transport,
        } => bench::run(runs, port, &transport).await,
        Commands::Profile { port } => profile::run(port).await,
        Commands::Connect { port } => connect::run(port).await,
        Commands::Fleet {
            adapter,
            records,
            chunks,
            rounds,
            seed,
            base_port,
            cancel_after_ms,
            include_host,
        } => {
            fleet::run(fleet::FleetRunOptions {
                adapter_name: adapter,
                records,
                chunks_count: chunks,
                rounds,
                seed,
                base_port,
                cancel_after_ms,
                include_host,
            })
            .await
        }
        Commands::Exec {
            strategy,
            input_file,
            host_ratio,
            port,
            approve,
            command,
        } => {
            exec::run(
                &command,
                &strategy,
                host_ratio,
                input_file.as_deref(),
                port,
                approve,
            )
            .await
        }
        Commands::Plugin { action } => plugin::execute(action).await,
        Commands::Model { action } => match action {
            model::ModelCommands::Inspect { model } => model::inspect(&model),
            model::ModelCommands::Plan {
                model,
                host_ram_gb,
                worker_ram_gb,
                worker_ram_mb,
                ctx_size,
                json,
                port,
            } => model::plan(
                &model,
                host_ram_gb,
                worker_ram_gb,
                worker_ram_mb,
                ctx_size,
                json,
                port,
            ).await,
            model::ModelCommands::Preflight {
                model,
                offline,
                port,
            } => model::preflight(&model, offline, port).await,
            model::ModelCommands::Run {
                model,
                layers,
                ctx_size,
                prompt,
                port,
                fallback_script,
            } => {
                model::run_inference(&model, &layers, ctx_size, &prompt, port, fallback_script)
                    .await
            }
        },
    }
}
