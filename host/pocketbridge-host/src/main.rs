use clap::Parser;
use anyhow::Result;

use pocketbridge_host::{cli, tui};


#[derive(Parser, Debug)]
#[command(
    name = "pocketbridge",
    version = "0.1.0",
    about = "PocketBridge — Android compute offloader & link feasibility toolkit"
)]
struct Args {
    #[command(subcommand)]
    command: Option<cli::Commands>,
}

#[tokio::main]
async fn main() -> Result<()> {
    pocketbridge_core::ensure_adb_on_path();
    let args = Args::parse();

    match args.command {
        Some(cmd) => {
            let _ = tracing_subscriber::fmt::try_init();
            cli::handle_command(cmd).await
        }
        None => tui::run().await, // Default to interactive TUI
    }
}
