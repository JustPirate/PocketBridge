use super::app::{App, ExecutionMode, PluginRunnerField, WorkloadRunnerState};
use super::theme::*;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Row, Table},
    Frame,
};

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(10), // Plugins Table
            Constraint::Min(10),    // Split Pane: Manifest (Left) + Workload Runner Drawer (Right)
        ])
        .split(area);

    // 1. Plugins Table
    render_plugins_table(f, app, chunks[0]);

    // 2. Bottom Split: Plugin Details Pane (Left) + Workload Runner Drawer (Right)
    let bottom_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[1]);

    render_plugin_details(f, app, bottom_chunks[0]);
    render_workload_runner_drawer(f, app, bottom_chunks[1]);
}

fn render_plugins_table(f: &mut Frame, app: &App, area: Rect) {
    let is_wide = area.width >= 110;
    let header = if is_wide {
        Row::new(vec![
            "PLUGIN ID",
            "NAME",
            "STATUS",
            "CLASSIFICATION",
            "KIND",
            "MIN HOST RAM",
            "MIN WORKER RAM",
            "PACKAGE SIZE",
        ])
        .style(
            Style::default()
                .fg(color_secondary())
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Row::new(vec![
            "PLUGIN ID",
            "NAME",
            "STATUS",
            "CLASSIFICATION",
            "KIND",
        ])
        .style(
            Style::default()
                .fg(color_secondary())
                .add_modifier(Modifier::BOLD),
        )
    };

    let mut rows = Vec::new();

    // 1. Built-in Core Engine (Zero-download calibration)
    let is_core_sel = app.selected_plugin_index == 0;
    if is_wide {
        rows.push(
            Row::new(vec![
                Span::styled(
                    if is_core_sel {
                        "▶ chunk_transform"
                    } else {
                        "  chunk_transform"
                    },
                    Style::default().fg(color_accent()),
                ),
                Span::styled("SIMD Micro-Kernel Core", style_value()),
                Span::styled(
                    "BUILT-IN",
                    Style::default()
                        .fg(color_success())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("Benchmark", Style::default().fg(color_info())),
                Span::styled("Native SIMD", style_value()),
                Span::styled("64 MB", style_value()),
                Span::styled("32 MB", style_value()),
                Span::styled("< 4 MB (Core)", Style::default().fg(color_muted())),
            ])
            .style(if is_core_sel {
                Style::default()
                    .bg(Color::Rgb(25, 35, 45))
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            }),
        );
    } else {
        rows.push(
            Row::new(vec![
                Span::styled(
                    if is_core_sel {
                        "▶ chunk_transform"
                    } else {
                        "  chunk_transform"
                    },
                    Style::default().fg(color_accent()),
                ),
                Span::styled("SIMD Kernel Core", style_value()),
                Span::styled(
                    "BUILT-IN",
                    Style::default()
                        .fg(color_success())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("Benchmark", Style::default().fg(color_info())),
                Span::styled("Native SIMD", style_value()),
            ])
            .style(if is_core_sel {
                Style::default()
                    .bg(Color::Rgb(25, 35, 45))
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            }),
        );
    }

    // 2. Catalog & Installed Plugins
    for (i, (plugin, is_installed)) in app.catalog_plugins.iter().enumerate() {
        let row_idx = i + 1;
        let is_sel = row_idx == app.selected_plugin_index;
        let prefix = if is_sel { "▶ " } else { "  " };

        let (status_str, status_style) =
            if plugin.capability_status == pocketbridge_core::CapabilityStatus::Planned {
                ("ROADMAP", Style::default().fg(color_muted()))
            } else if *is_installed {
                (
                    "INSTALLED",
                    Style::default()
                        .fg(color_success())
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                ("AVAILABLE", Style::default().fg(color_secondary()))
            };

        let (class_label, class_style) = match plugin.capability_status {
            pocketbridge_core::CapabilityStatus::HardwareTested
            | pocketbridge_core::CapabilityStatus::Implemented
            | pocketbridge_core::CapabilityStatus::BenchmarkVerified => {
                ("Native Compute", Style::default().fg(color_accent()))
            }
            pocketbridge_core::CapabilityStatus::Experimental => {
                ("Experimental", Style::default().fg(color_warning()))
            }
            pocketbridge_core::CapabilityStatus::Planned => {
                ("Planned Roadmap", Style::default().fg(color_muted()))
            }
            pocketbridge_core::CapabilityStatus::Scaffolded => {
                ("Scaffolded", Style::default().fg(color_warning()))
            }
        };

        let size_mb = plugin.size_bytes as f64 / (1024.0 * 1024.0);

        let row_style = if is_sel {
            Style::default()
                .bg(Color::Rgb(25, 35, 45))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };

        if is_wide {
            rows.push(
                Row::new(vec![
                    Span::styled(format!("{}{}", prefix, plugin.id), style_value()),
                    Span::styled(&plugin.name, Style::default().fg(color_accent())),
                    Span::styled(status_str, status_style),
                    Span::styled(class_label, class_style),
                    Span::styled(format!("{:?}", plugin.kind), style_value()),
                    Span::styled(
                        format!("{} MB", plugin.requirements.min_host_ram_mb),
                        style_value(),
                    ),
                    Span::styled(
                        format!("{} MB", plugin.requirements.min_worker_ram_mb),
                        style_value(),
                    ),
                    Span::styled(
                        format!("{:.1} MB", size_mb),
                        Style::default().fg(color_muted()),
                    ),
                ])
                .style(row_style),
            );
        } else {
            rows.push(
                Row::new(vec![
                    Span::styled(format!("{}{}", prefix, plugin.id), style_value()),
                    Span::styled(&plugin.name, Style::default().fg(color_accent())),
                    Span::styled(status_str, status_style),
                    Span::styled(class_label, class_style),
                    Span::styled(format!("{:?}", plugin.kind), style_value()),
                ])
                .style(row_style),
            );
        }
    }

    let table_title = if app.plugin_runner_open {
        " BRIDGE & WORKLOAD PLUGIN HUB ([Tab] Switch to Table, [i] Install, [u] Remove) "
    } else {
        " BRIDGE & WORKLOAD PLUGIN HUB (FOCUSED: [↑/↓] Select, [Enter/w] Open Workload Runner, [i] Install, [u] Remove) "
    };
    let table_border_style = if app.plugin_runner_open {
        style_border_normal()
    } else {
        style_border_focused()
    };

    let table = if is_wide {
        Table::new(
            rows,
            [
                Constraint::Length(20),
                Constraint::Length(26),
                Constraint::Length(14),
                Constraint::Length(18),
                Constraint::Length(14),
                Constraint::Length(14),
                Constraint::Length(16),
                Constraint::Length(16),
            ],
        )
    } else {
        Table::new(
            rows,
            [
                Constraint::Length(16),
                Constraint::Length(24),
                Constraint::Length(11),
                Constraint::Length(15),
                Constraint::Length(10),
            ],
        )
    }
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(active_border_type())
            .border_style(table_border_style)
            .title(table_title),
    );

    f.render_widget(table, area);
}

fn render_plugin_details(f: &mut Frame, app: &App, area: Rect) {
    let lines = if app.selected_plugin_index == 0 {
        // Built-in core description
        vec![
            Line::from(vec![
                Span::styled("Plugin ID:        ", style_label()),
                Span::styled("chunk_transform.v1 (Micro-Kernel Architecture)", Style::default().fg(color_accent()).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled("Classification:   ", style_label()),
                Span::styled("Built-in Baseline Hardware Calibration Benchmark", Style::default().fg(color_success())),
            ]),
            Line::from(vec![
                Span::styled("Supported Source: ", style_label()),
                Span::styled("Synthetic Stream — PRNG deterministic bit diffusion", Style::default().fg(color_accent())),
            ]),
            Line::from(vec![
                Span::styled("Description:      ", style_label()),
                Span::styled("Compiled directly into pocketbridge-core. Provides instantaneous, zero-download offline link calibration and NDK SIMD verification.", style_value()),
            ]),
            Line::from(vec![
                Span::styled("Hardware Target:  ", style_label()),
                Span::styled({
                    let worker_target = if let Some(worker) = &app.worker_profile {
                        let soc = worker.soc.as_deref().unwrap_or(&worker.architecture);
                        format!("{} (ARM64 NDK C++)", soc)
                    } else if let Some(dev) = &app.transport.adb_device {
                        format!("{} (ARM64 NDK C++)", dev)
                    } else {
                        "Android Worker (Disconnected)".to_string()
                    };
                    format!("Host: {} (Native SIMD)  |  Worker: {}", app.host.cpu_model, worker_target)
                }, style_value()),
            ]),
            Line::from(vec![
                Span::styled("Integrity Status: ", style_label()),
                Span::styled("Active, verified bit-for-bit with cryptographic SHA-256 digest matching.", Style::default().fg(color_success())),
            ]),
        ]
    } else {
        let cat_idx = app.selected_plugin_index - 1;
        if let Some((plugin, is_installed)) = app.catalog_plugins.get(cat_idx) {
            let status_note = if plugin.capability_status
                == pocketbridge_core::CapabilityStatus::Planned
            {
                Span::styled("Roadmap Item — Architecture defined; native worker backend is planned for future release.", Style::default().fg(color_muted()))
            } else if *is_installed {
                Span::styled(
                    "Installed in ~/.pocketbridge/plugins/ — Ready to execute",
                    Style::default().fg(color_success()),
                )
            } else {
                Span::styled(
                    "Available in Community Hub — Press 'i' to install package",
                    Style::default().fg(color_warning()),
                )
            };

            let source_desc = match plugin.adapter_id.as_str() {
                "image_batch.v1" => {
                    "Image Batch Directory — Raw RGBA multi-frame buffer transforms"
                }
                "data_analytics.v1" => {
                    "Tabular CSV Data Stream — Structured records & column aggregations"
                }
                "model_plan.v1" => "GGUF Model Weights — Dynamic tensor layer memory partition",
                "llm_pipeline.v1" => "Prompt & KV Cache Stream — Distributed GGML RPC inference",
                "ai_whisper.v1" => "16kHz PCM Audio Stream — Hann-windowed log-mel & Whisper ASR",
                "browser_cdp.v1" => {
                    "HTML / URL / CDP WebSocket — Distributed headless DOM rendering"
                }
                "media_ffmpeg.v1" => "Raw Y4M / Video Stream — H.264 / HEVC hardware transcoding",
                "phone_cluster.v1" => "Multi-Worker Fleet — Work-stealing cluster coordinator",
                _ => "Custom Staged Workload Data Stream",
            };

            let sha_str = plugin.sha256.as_deref().unwrap_or("Unverified");
            let size_mb = plugin.size_bytes as f64 / (1024.0 * 1024.0);

            vec![
                Line::from(vec![
                    Span::styled("Package Name:     ", style_label()),
                    Span::styled(format!("{} (v{})", plugin.name, plugin.version), Style::default().fg(color_accent()).add_modifier(Modifier::BOLD)),
                    Span::styled("    Adapter ID:   ", style_label()),
                    Span::styled(&plugin.adapter_id, style_value()),
                ]),
                Line::from(vec![
                    Span::styled("Supported Source: ", style_label()),
                    Span::styled(source_desc, Style::default().fg(color_accent())),
                ]),
                Line::from(vec![
                    Span::styled("Lifecycle Status: ", style_label()),
                    status_note,
                ]),
                Line::from(vec![
                    Span::styled("Description:      ", style_label()),
                    Span::styled(&plugin.description, style_value()),
                ]),
                Line::from(vec![
                    Span::styled("Author & License: ", style_label()),
                    Span::styled(format!("{} ({})", plugin.author, plugin.license), style_value()),
                    Span::styled("    Size:         ", style_label()),
                    Span::styled(format!("{:.2} MB ({} bytes)", size_mb, plugin.size_bytes), style_value()),
                ]),
                Line::from(vec![
                    Span::styled("SHA-256 Digest:   ", style_label()),
                    Span::styled(sha_str, Style::default().fg(color_muted())),
                ]),
                Line::from(vec![
                    Span::styled("Requirements:     ", style_label()),
                    Span::styled(
                        format!(
                            "Min Host RAM: {} MB  |  Min Worker RAM: {} MB  |  Min Storage: {} MB",
                            plugin.requirements.min_host_ram_mb,
                            plugin.requirements.min_worker_ram_mb,
                            plugin.requirements.min_worker_storage_mb
                        ),
                        style_value(),
                    ),
                ]),
                Line::from(vec![
                    Span::styled("Pre-Flight Gate:  ", style_label()),
                    Span::styled("Enforces host RAM allocation and worker battery/thermal headroom before activation.", Style::default().fg(color_secondary())),
                ]),
            ]
        } else {
            vec![Line::from(Span::raw("No plugin selected."))]
        }
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(" PLUGIN MANIFEST & PREREQUISITES ");

    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}

fn render_workload_runner_drawer(f: &mut Frame, app: &App, area: Rect) {
    let (adapter_id, name, capability_status, _is_installed) = app.current_selected_plugin_info();
    let is_focused = app.plugin_runner_open;

    let border_style = if is_focused {
        style_border_focused()
    } else {
        style_border_normal()
    };

    let title = if is_focused {
        " 🚀 WORKLOAD RUNNER & LAUNCHER (ACTIVE: [↑/↓] Field, [←/→] Tune, [Enter/r] Run) "
    } else {
        " 🚀 WORKLOAD RUNNER & LAUNCHER (Press [Enter] or [w] to Tune & Run) "
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(border_style)
        .title(title);

    let inner_area = block.inner(area);
    f.render_widget(block, area);

    if inner_area.height < 5 || inner_area.width < 10 {
        return;
    }

    // Header: Target workload info
    let (cap_badge, cap_style) = match capability_status {
        pocketbridge_core::CapabilityStatus::HardwareTested
        | pocketbridge_core::CapabilityStatus::Implemented
        | pocketbridge_core::CapabilityStatus::BenchmarkVerified => (
            "[READY TO RUN]",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        ),
        pocketbridge_core::CapabilityStatus::Experimental => (
            "[EXPERIMENTAL]",
            Style::default()
                .fg(color_warning())
                .add_modifier(Modifier::BOLD),
        ),
        pocketbridge_core::CapabilityStatus::Planned => (
            "[PLANNED ROADMAP]",
            Style::default()
                .fg(color_muted())
                .add_modifier(Modifier::BOLD),
        ),
        _ => ("[SCAFFOLDED]", Style::default().fg(color_muted())),
    };

    let mut lines = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("Target: ", style_label()),
        Span::styled(
            &name,
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!(" ({})  ", adapter_id), style_value()),
        Span::styled(cap_badge, cap_style),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Staging Policy: ", style_label()),
        Span::styled(
            "Parameters staged. Dispatch requires operator action ([Enter] or [r]).",
            Style::default().fg(color_secondary()),
        ),
    ]));

    if capability_status == pocketbridge_core::CapabilityStatus::Planned {
        lines.push(Line::from(vec![
            Span::styled(
                "⚠️  ROADMAP NOTICE: ",
                Style::default()
                    .fg(color_warning())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Architecture defined; on-device worker backend planned.",
                style_value(),
            ),
        ]));
    }

    // Field 1: Execution Mode
    let is_mode_sel = is_focused && app.plugin_runner_field == PluginRunnerField::ExecutionMode;
    let mode_bullet = if is_mode_sel { "▶ " } else { "  " };
    let mode_label_style = if is_mode_sel {
        Style::default()
            .fg(color_accent())
            .add_modifier(Modifier::BOLD)
    } else {
        style_label()
    };

    let m_local = if app.plugin_runner_mode == ExecutionMode::Local {
        Span::styled(
            "[Host-Only]",
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(" Host-Only ", style_value())
    };
    let m_remote = if app.plugin_runner_mode == ExecutionMode::Remote {
        Span::styled(
            "[Phone Worker]",
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(" Phone Worker ", style_value())
    };
    let m_hybrid = if app.plugin_runner_mode == ExecutionMode::Hybrid {
        Span::styled(
            "[Hybrid Co-Proc]",
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(" Hybrid Co-Proc ", style_value())
    };

    lines.push(Line::from(vec![
        Span::styled(mode_bullet, Style::default().fg(color_accent())),
        Span::styled("Execution Mode:  ◄ ", mode_label_style),
        m_local,
        Span::raw(" | "),
        m_remote,
        Span::raw(" | "),
        m_hybrid,
        Span::styled(" ►", mode_label_style),
    ]));

    // Field 2: Record / Quantity Count
    let is_rec_sel = is_focused && app.plugin_runner_field == PluginRunnerField::RecordCount;
    let rec_bullet = if is_rec_sel { "▶ " } else { "  " };
    let rec_label_style = if is_rec_sel {
        Style::default()
            .fg(color_accent())
            .add_modifier(Modifier::BOLD)
    } else {
        style_label()
    };
    let rec_count = app.selected_runner_record_count();
    let rec_unit = match adapter_id.as_str() {
        "image_batch.v1" => "images (256x256)",
        "llm_pipeline.v1" => "tokens",
        "ai_whisper.v1" => "samples (16kHz)",
        "browser_cdp.v1" => "tabs",
        "media_ffmpeg.v1" => "frames",
        _ => "records",
    };
    lines.push(Line::from(vec![
        Span::styled(rec_bullet, Style::default().fg(color_accent())),
        Span::styled("Workload Scale:  ◄ ", rec_label_style),
        Span::styled(
            format!("{} {}", rec_count, rec_unit),
            Style::default()
                .fg(color_secondary())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ► (←/→ or +/-)", rec_label_style),
    ]));

    // Field 3: Operation
    let is_op_sel = is_focused && app.plugin_runner_field == PluginRunnerField::OperationType;
    let op_bullet = if is_op_sel { "▶ " } else { "  " };
    let op_label_style = if is_op_sel {
        Style::default()
            .fg(color_accent())
            .add_modifier(Modifier::BOLD)
    } else {
        style_label()
    };
    let op_str = app.selected_runner_operation();
    lines.push(Line::from(vec![
        Span::styled(op_bullet, Style::default().fg(color_accent())),
        Span::styled("Operation Type:  ◄ ", op_label_style),
        Span::styled(
            op_str,
            Style::default()
                .fg(color_secondary())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ► (←/→ to cycle)", op_label_style),
    ]));

    // Field 4: Run Workload Action
    let is_run_sel = is_focused && app.plugin_runner_field == PluginRunnerField::RunAction;
    let run_btn_style = if is_run_sel {
        Style::default()
            .bg(Color::Rgb(40, 60, 90))
            .fg(color_accent())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(color_accent())
    };
    lines.push(Line::from(vec![
        Span::styled(
            if is_run_sel { "▶ " } else { "  " },
            Style::default().fg(color_accent()),
        ),
        Span::styled(
            "[  ► RUN WORKLOAD NOW (Press Enter or 'r')  ]",
            run_btn_style,
        ),
    ]));

    // Status Section
    lines.push(Line::raw(""));

    match &app.plugin_runner_state {
        WorkloadRunnerState::Idle => {
            lines.push(Line::from(vec![
                Span::styled("Status: ", style_label()),
                Span::styled(
                    "Idle. Tune parameters above, then press [Enter] or [r] to launch.",
                    style_value(),
                ),
            ]));
        }
        WorkloadRunnerState::Running {
            stage,
            progress,
            started_at,
        } => {
            let elapsed_s = started_at.elapsed().as_secs_f32();
            lines.push(Line::from(vec![
                Span::styled("Status: ", style_label()),
                Span::styled(
                    format!("RUNNING ({:.1}s) — ", elapsed_s),
                    Style::default()
                        .fg(color_warning())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(stage, style_value()),
            ]));
            let pct = (progress * 100.0) as u16;
            let bar_width = (inner_area.width.saturating_sub(12) as usize).min(30);
            let filled = ((bar_width as f32) * progress.clamp(0.0, 1.0)) as usize;
            let empty = bar_width.saturating_sub(filled);
            lines.push(Line::from(vec![
                Span::styled("Progress: [", style_label()),
                Span::styled("█".repeat(filled), Style::default().fg(color_accent())),
                Span::styled("░".repeat(empty), Style::default().fg(color_muted())),
                Span::styled(
                    format!("] {:>3}%  [x] Cancel", pct),
                    Style::default().fg(color_accent()),
                ),
            ]));
        }
        WorkloadRunnerState::Finished {
            duration_ms,
            records,
            speedup,
            sha256,
            summary,
        } => {
            lines.push(Line::from(vec![
                Span::styled("Status: ", style_label()),
                Span::styled(
                    "SUCCESS",
                    Style::default()
                        .fg(color_success())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        " — Finished in {:.2} ms ({} records/items)",
                        duration_ms, records
                    ),
                    style_value(),
                ),
            ]));
            let speedup_str = speedup
                .map(|s| format!("  Speedup: {:.2}x", s))
                .unwrap_or_default();
            let sha_short = if sha256.len() >= 16 {
                &sha256[..16]
            } else {
                sha256
            };
            lines.push(Line::from(vec![Span::styled(
                format!("SHA-256: {}...{}", sha_short, speedup_str),
                Style::default().fg(color_secondary()),
            )]));
            lines.push(Line::from(vec![Span::styled(
                format!("Summary: {}", summary),
                style_value(),
            )]));
        }
        WorkloadRunnerState::Failed { error } => {
            lines.push(Line::from(vec![
                Span::styled("Status: ", style_label()),
                Span::styled(
                    "FAILED",
                    Style::default()
                        .fg(color_error())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!(" — {}", error), Style::default().fg(color_error())),
            ]));
        }
        WorkloadRunnerState::Cancelled => {
            lines.push(Line::from(vec![
                Span::styled("Status: ", style_label()),
                Span::styled(
                    "CANCELLED by operator",
                    Style::default().fg(color_warning()),
                ),
            ]));
        }
    }

    // Legend
    lines.push(Line::raw(""));
    let legend_str = if is_focused {
        "[↑/↓] Select Field  [←/→] Adjust  [Enter/r] Run  [x] Cancel  [Tab/Esc] Table Focus"
    } else {
        "[Enter/w] Focus & Tune Drawer  [i] Install  [u] Remove  [r] Refresh"
    };
    lines.push(Line::from(Span::styled(
        legend_str,
        Style::default().fg(color_muted()),
    )));

    let p = Paragraph::new(lines);
    f.render_widget(p, inner_area);
}
