use anyhow::{Context, Result};
use clap::Subcommand;
use pocketbridge_core::{
    collect_host_profile, find_catalog_plugin, DeviceProfile, PluginManager, PocketBridgeError,
    ADAPTER_ID, DEFAULT_PORT,
};

#[derive(Subcommand, Debug)]
pub enum PluginCommands {
    /// List installed plugins, built-in engines, and catalog plugins
    List,
    /// Install a plugin from the community catalog
    Install {
        /// Plugin identifier (e.g., 'image-batch', 'data-analytics', 'llm-llama', 'ai-whisper', 'browser-cdp', 'media-ffmpeg', 'phone-cluster', or 'all')
        id: String,
        /// Port for worker query and over-transport sync (default: 9876)
        #[arg(short, long, default_value_t = DEFAULT_PORT)]
        port: u16,
    },
    /// Remove an installed plugin
    Remove {
        /// Plugin identifier or adapter ID to remove
        id: String,
    },
    /// View detailed information and requirements for a plugin
    Info {
        /// Plugin identifier or adapter ID
        id: String,
    },
}

pub async fn execute(cmd: PluginCommands) -> Result<()> {
    let manager = PluginManager::default_manager();

    match cmd {
        PluginCommands::List => {
            println!("PocketBridge Plugin & Workload Hub");
            println!("==========================================================================");
            println!("Plugins Directory: {}\n", manager.plugins_dir().display());

            println!("[Built-in Core Hardware Engine] (Zero-download offline link verification)");
            println!(
                "  * {:<16} {:<10} SIMD Micro-Kernel Hardware Calibration & Benchmark",
                ADAPTER_ID, "[BUILT-IN]"
            );
            println!();

            let installed = manager.list_installed();
            println!("[Installed Plugins] ({})", installed.len());
            if installed.is_empty() {
                println!("  (No external plugins installed yet. Install one using: pocketbridge plugin install <id>)");
            } else {
                for p in &installed {
                    let size_mb = p.size_bytes as f64 / (1024.0 * 1024.0);
                    println!(
                        "  * {:<16} v{:<7} [{:?}] {:.2} MB - {}",
                        p.id, p.version, p.kind, size_mb, p.name
                    );
                }
            }
            println!();

            println!("[Available Community & Official Catalog]");
            let catalog = manager.list_catalog();
            for (p, is_installed) in catalog {
                let status_str = if is_installed {
                    "[INSTALLED]"
                } else {
                    "[AVAILABLE]"
                };
                let size_mb = p.size_bytes as f64 / (1024.0 * 1024.0);
                println!(
                    "  {:<12} {:<16} v{:<7} ({:.2} MB) - {}",
                    status_str, p.id, p.version, size_mb, p.name
                );
                println!("               Description: {}", p.description);
                println!(
                    "               Min RAM: Host {} MB / Worker {} MB",
                    p.requirements.min_host_ram_mb, p.requirements.min_worker_ram_mb
                );
            }
            println!("--------------------------------------------------------------------------");
            println!("To install:  pocketbridge plugin install <id>");
            println!("To inspect:  pocketbridge plugin info <id>");
            println!("To remove:   pocketbridge plugin remove <id>");
        }

        PluginCommands::Install { id, port } => {
            let plugins_to_install = if id.eq_ignore_ascii_case("all") {
                pocketbridge_core::default_catalog()
            } else {
                let manifest = find_catalog_plugin(&id)
                    .with_context(|| format!("Plugin '{}' not found in catalog. Run 'pocketbridge plugin list' to view available plugins.", id))?;
                vec![manifest]
            };

            let pair_code = std::env::var("POCKETBRIDGE_PAIR_CODE")
                .ok()
                .filter(|s| !s.trim().is_empty());

            // 1. Host profile
            let host_profile = collect_host_profile()
                .await
                .context("Failed to collect host hardware profile")?;
            let host_ram_mb = host_profile.ram_total_bytes / (1024 * 1024);

            // 2. Probe worker session once over authenticated zero-ADB UnifiedTransport (honoring --port & POCKETBRIDGE_PAIR_CODE)
            let mut worker_session = crate::cli::connect::probe_worker_session(port).await.ok();
            let worker_profile: Option<DeviceProfile> = worker_session
                .as_ref()
                .map(|(_, _, _, prof, _)| prof.clone());

            let mut installed_manifests = Vec::with_capacity(plugins_to_install.len());

            for manifest in plugins_to_install {
                println!("\nInstalling Plugin: '{}' ({})", manifest.id, manifest.name);
                println!(
                    "=========================================================================="
                );
                println!(">> [1/4] Host resources: {} MB RAM available", host_ram_mb);

                if let Some(worker) = &worker_profile {
                    let w_ram = worker.ram_total_bytes / (1024 * 1024);
                    println!(
                        ">> [2/4] Worker phone: {} ({} MB RAM)",
                        worker.device_model.as_deref().unwrap_or("Android"),
                        w_ram
                    );
                } else {
                    println!(">> [2/4] Worker phone not currently connected; skipping worker pre-flight.");
                }

                // 3. Pre-flight check
                print!(">> [3/4] Running pre-flight hardware requirement gates... ");
                manager
                    .check_preflight(&manifest, host_ram_mb, worker_profile.as_ref())
                    .context("Pre-flight hardware check failed")?;
                println!("[OK]");

                // 4. Install locally with real bundled payload.bin + SHA-256 verification
                print!(">> [4/4] Installing verified plugin payload to host... ");
                let installed_manifest = manager
                    .install_from_catalog(&manifest.id, host_ram_mb, worker_profile.as_ref())
                    .context("Failed to install plugin payload from catalog")?;
                println!(
                    "[OK] Installed at {}",
                    manager.plugin_dir_for(&installed_manifest.id)?.display()
                );

                installed_manifests.push(installed_manifest);
            }

            // 5. Sync all installed plugins over the single authenticated TransportStream (or honor --port)
            if let Some((ref mut stream, ref auth_info, kind, _, _)) = worker_session {
                let acks = manager
                    .sync_many_to_worker_over_stream(stream, &installed_manifests)
                    .await
                    .context("Failed to sync plugin(s) over authenticated worker stream")?;
                for (installed_manifest, ack) in installed_manifests.iter().zip(acks.iter()) {
                    println!(
                        ">> [Sync] Synced '{}' to worker '{}' via {} (success={})",
                        ack.plugin_id, auth_info.worker_id, kind, ack.success
                    );
                    println!(
                        "--------------------------------------------------------------------------"
                    );
                    println!(
                        "Plugin '{}' (v{}) successfully installed!",
                        installed_manifest.name, installed_manifest.version
                    );
                    println!(
                        "Adapter '{}' is now active. Run: pocketbridge run -a {}",
                        installed_manifest.adapter_id, installed_manifest.adapter_id
                    );
                }
            } else {
                for installed_manifest in &installed_manifests {
                    let sync_note = match manager
                        .sync_to_worker_with_target(
                            installed_manifest,
                            port,
                            None,
                            pair_code.as_deref(),
                            None,
                        )
                        .await
                    {
                        Ok(ack) => format!(
                            "Synced '{}' (success={}) to worker over authenticated transport (port {})",
                            ack.plugin_id, ack.success, port
                        ),
                        Err(e @ PocketBridgeError::AuthRequired(_))
                        | Err(e @ PocketBridgeError::AuthenticationFailed(_))
                        | Err(e @ PocketBridgeError::PluginError(_)) => {
                            return Err(e.into());
                        }
                        Err(_) => {
                            "Installed locally on host (worker sync queued when phone connects)"
                                .to_string()
                        }
                    };
                    println!(">> [Sync] {}", sync_note);
                    println!(
                        "--------------------------------------------------------------------------"
                    );
                    println!(
                        "Plugin '{}' (v{}) successfully installed!",
                        installed_manifest.name, installed_manifest.version
                    );
                    println!(
                        "Adapter '{}' is now active. Run: pocketbridge run -a {}",
                        installed_manifest.adapter_id, installed_manifest.adapter_id
                    );
                }
            }
        }

        PluginCommands::Remove { id } => {
            println!("Removing Plugin: '{}'...", id);
            let removed = manager.remove(&id)?;
            if removed {
                println!("Plugin '{}' removed successfully.", id);
            } else {
                println!("Plugin '{}' was not installed.", id);
            }
        }

        PluginCommands::Info { id } => {
            let manifest = manager.get_installed(&id)
                .or_else(|| find_catalog_plugin(&id))
                .or_else(|| pocketbridge_core::find_planned_plugin(&id))
                .with_context(|| format!("Plugin '{}' not found in installed plugins, official catalog, or planned roadmap.", id))?;

            let is_installed = manager.is_installed(&manifest.id);
            let size_mb = manifest.size_bytes as f64 / (1024.0 * 1024.0);
            let status_label = if is_installed {
                "Installed"
            } else if manifest.capability_status == pocketbridge_core::CapabilityStatus::Planned {
                "Planned Roadmap (Not Installed)"
            } else {
                "Available (Not Installed)"
            };

            println!("Plugin Details: {}", manifest.name);
            println!("==========================================================================");
            println!("ID:             {}", manifest.id);
            println!("Version:        {}", manifest.version);
            println!("Status:         {}", status_label);
            println!("Classification: {}", manifest.capability_status);
            println!("Engine Kind:    {:?}", manifest.kind);
            println!("Adapter ID:     {}", manifest.adapter_id);
            println!("Author:       {}", manifest.author);
            println!("License:      {}", manifest.license);
            println!(
                "Size:         {:.2} MB ({} bytes)",
                size_mb, manifest.size_bytes
            );
            if let Some(sha) = &manifest.sha256 {
                println!("SHA-256:      {}", sha);
            }
            if let Some(url) = &manifest.download_url {
                println!("Download URL: {}", url);
            }
            println!("Description:  {}", manifest.description);
            println!("--------------------------------------------------------------------------");
            println!("Requirements:");
            println!(
                "  * Min Host RAM:       {} MB",
                manifest.requirements.min_host_ram_mb
            );
            println!(
                "  * Min Worker RAM:     {} MB",
                manifest.requirements.min_worker_ram_mb
            );
            println!(
                "  * Min Worker Storage: {} MB",
                manifest.requirements.min_worker_storage_mb
            );
        }
    }

    Ok(())
}
