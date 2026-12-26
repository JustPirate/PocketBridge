use super::app::{App, TaskStatus};
use super::doctor::DiagnosticStatus;
use super::theme::*;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    // Master 3-tier vertical cockpit partitioning
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8), // Tier 1: Host Panel & Fleet Panel (side-by-side)
            Constraint::Length(5), // Tier 2: 1-Click Plugin Toggles
            Constraint::Min(4),    // Tier 3: Live Activity Feed (Recent Events)
        ])
        .split(area);

    // Tier 1: Resources (Host & Connected Phone Fleet)
    if area.width >= 70 {
        let res_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[0]);
        render_host_panel(f, app, res_chunks[0]);
        render_fleet_panel(f, app, res_chunks[1]);
    } else {
        let res_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[0]);
        render_host_panel(f, app, res_chunks[0]);
        render_fleet_panel(f, app, res_chunks[1]);
    }

    // Tier 2: 1-Click Plugin Toggles
    render_plugin_toggles(f, app, chunks[1]);

    // Tier 3: Live Activity Feed
    render_activity_feed(f, app, chunks[2]);
}

/// Render the Host System Metrics Panel (Tier 1 Left)
pub fn render_host_panel(f: &mut Frame, app: &App, area: Rect) {
    let host = &app.host;
    let ram_ratio = if host.ram_total_bytes > 0 {
        (host.ram_used_bytes as f64 / host.ram_total_bytes as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cpu_ratio = (host.cpu_usage_pct / 100.0).clamp(0.0, 1.0);
    let bar_width = if area.width < 50 { 8 } else { 12 };

    // Line 0: Memory usage & available
    let line0 = Line::from(vec![
        Span::styled("Memory:   ", style_label()),
        Span::styled(
            format!(
                "{} / {}",
                format_bytes(host.ram_used_bytes),
                format_bytes(host.ram_total_bytes)
            ),
            style_value(),
        ),
        Span::raw(" "),
        render_mini_bar(ram_ratio, bar_width),
        Span::styled(
            format!(" (Avail: {})", format_bytes(host.ram_available_bytes)),
            Style::default().fg(color_muted()),
        ),
    ]);

    // Line 1: CPU utilization & threads/cores
    let line1 = Line::from(vec![
        Span::styled("CPU:      ", style_label()),
        Span::styled(format!("{:>4.1}% ", host.cpu_usage_pct), style_value()),
        render_mini_bar(cpu_ratio, bar_width),
        Span::styled(
            format!(" ({} threads / cores)", host.cpu_cores),
            Style::default().fg(color_muted()),
        ),
    ]);

    // Line 2: Processor model
    let proc_model = if host.cpu_model.is_empty() {
        "x86_64 / ARM Host Processor".to_string()
    } else {
        host.cpu_model.clone()
    };
    let line2 = Line::from(vec![
        Span::styled("Processor: ", style_label()),
        Span::styled(proc_model, Style::default().fg(color_accent())),
    ]);

    // Line 3: OS & Kernel Information
    let line3 = Line::from(vec![
        Span::styled("OS Info:   ", style_label()),
        Span::styled(
            format!("{} (Kernel {})", host.os, host.kernel),
            Style::default().fg(color_secondary()),
        ),
    ]);

    // Line 4: Virtual Memory & System Load
    let line4 = Line::from(vec![
        Span::styled("Swap:      ", style_label()),
        Span::styled(
            format!(
                "{} / {}   ",
                format_bytes(host.swap_used_bytes),
                format_bytes(host.swap_total_bytes)
            ),
            style_value(),
        ),
        Span::styled("Load: ", style_label()),
        Span::styled(
            format!(
                "{:.2}, {:.2}, {:.2}",
                host.load_1m, host.load_5m, host.load_15m
            ),
            style_value(),
        ),
    ]);

    // Line 5: Preflight Diagnostics & Task pool
    let (preflight_badge, preflight_detail) = if app.doctor_running {
        (badge_warn("AUDITING..."), "Auditing".to_string())
    } else if let Some(report) = &app.doctor_report {
        if report.checks.is_empty() {
            (badge_err("BLOCKED"), "0 checks".to_string())
        } else {
            let b = match report.overall_status() {
                DiagnosticStatus::Pass => badge_ok("PASS"),
                DiagnosticStatus::Warn => badge_warn("WARN"),
                DiagnosticStatus::Fail => badge_err("FAIL"),
                DiagnosticStatus::Blocked => badge_err("BLOCKED"),
            };
            let det = format!("{}/{} passed", report.pass_count(), report.checks.len());
            (b, det)
        }
    } else {
        (badge_warn("NOT RUN"), "Not run".to_string())
    };

    let active_tasks = app
        .tasks
        .iter()
        .filter(|t| matches!(t.status, TaskStatus::Running))
        .count();

    let line5 = Line::from(vec![
        Span::styled("Preflight: ", style_label()),
        preflight_badge,
        Span::styled(format!(" {}   ", preflight_detail), style_value()),
        Span::styled("Tasks: ", style_label()),
        Span::styled(
            format!("{} active", active_tasks),
            if active_tasks > 0 {
                Style::default().fg(color_accent())
            } else {
                style_value()
            },
        ),
    ]);

    let lines = vec![line0, line1, line2, line3, line4, line5];
    let title = format!(
        " HOST RESOURCES — {} ({}) ",
        host.os,
        std::env::consts::ARCH
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), area);
}

/// Render the Connected Phone Fleet Panel (Tier 1 Right)
pub fn render_fleet_panel(f: &mut Frame, app: &App, area: Rect) {
    let worker_prof = app.worker_profile.as_ref();
    let hb = app.transport.last_heartbeat.as_ref();

    let (status_badge, border_style) = if app.transport.is_connected {
        (badge_ok("ONLINE"), style_border_normal())
    } else if app.transport.is_connecting {
        (badge_warn("CONNECTING"), style_border_focused())
    } else {
        (badge_err("OFFLINE"), style_border_normal())
    };

    let (dev_str, dev_style) = if app.transport.is_connected {
        let name = worker_prof
            .and_then(|p| p.device_model.clone())
            .or_else(|| app.transport.adb_device.clone())
            .unwrap_or_else(|| "Phone Worker".to_string());
        (
            name,
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        )
    } else {
        let name = worker_prof
            .and_then(|p| p.device_model.clone())
            .or_else(|| app.transport.adb_device.clone())
            .unwrap_or_else(|| "No Phone Attached".to_string());
        (
            name,
            Style::default()
                .fg(color_muted())
                .add_modifier(Modifier::BOLD),
        )
    };

    let line0 = Line::from(vec![
        Span::styled("Device:    ", style_label()),
        Span::styled(format!("{:<18}", dev_str), dev_style),
        status_badge,
        Span::styled(
            format!(" (Port :{})", app.transport.port),
            Style::default().fg(color_muted()),
        ),
    ]);

    let line1 = if app.transport.is_connected {
        if let Some(p) = worker_prof {
            let soc = p.soc.as_deref().unwrap_or(p.cpu_model.as_str());
            let arch = if p.architecture.is_empty() {
                "aarch64"
            } else {
                &p.architecture
            };
            Line::from(vec![
                Span::styled("SoC / CPU: ", style_label()),
                Span::styled(
                    format!("{} ({} cores) [{}]", soc, p.cpu_cores, arch),
                    style_value(),
                ),
            ])
        } else {
            Line::from(vec![
                Span::styled("SoC / CPU: ", style_label()),
                Span::styled("N/A", Style::default().fg(color_muted())),
            ])
        }
    } else if let Some(p) = worker_prof {
        let soc = p.soc.as_deref().unwrap_or(p.cpu_model.as_str());
        let arch = if p.architecture.is_empty() {
            "aarch64"
        } else {
            &p.architecture
        };
        Line::from(vec![
            Span::styled("SoC / CPU: ", style_label()),
            Span::styled(
                format!("{} ({} cores) [{}]", soc, p.cpu_cores, arch),
                Style::default().fg(color_muted()),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("SoC / CPU: ", style_label()),
            Span::styled("N/A", Style::default().fg(color_muted())),
        ])
    };

    let (total_ram, free_ram, used_ram) = if app.transport.is_connected {
        if let Some(h) = hb {
            let u = h.memory_used_bytes.unwrap_or(0);
            let t = h.memory_total_bytes.unwrap_or(0);
            (t, t.saturating_sub(u), u)
        } else if let Some(p) = worker_prof {
            let t = p.ram_total_bytes;
            let a = p.ram_available_bytes.unwrap_or(t / 2);
            (t, a, t.saturating_sub(a))
        } else {
            (0, 0, 0)
        }
    } else {
        (0, 0, 0)
    };
    let ram_ratio = if total_ram > 0 {
        (used_ram as f64 / total_ram as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar_width = if area.width < 50 { 8 } else { 12 };

    let line2 = if total_ram > 0 {
        Line::from(vec![
            Span::styled("Free RAM:  ", style_label()),
            Span::styled(
                format!("{:<9}", format_bytes(free_ram)),
                Style::default()
                    .fg(color_success())
                    .add_modifier(Modifier::BOLD),
            ),
            render_mini_bar(ram_ratio, bar_width),
            Span::styled(
                format!(" (Used: {})", format_bytes(used_ram)),
                style_value(),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("Free RAM:  ", style_label()),
            Span::styled(format!("{:<9}", "N/A"), Style::default().fg(color_muted())),
            render_mini_bar(0.0, bar_width),
            Span::styled(" (Used: N/A)", Style::default().fg(color_muted())),
        ])
    };

    let (battery_pct, battery_chg) = if app.transport.is_connected {
        let pct = hb
            .and_then(|h| h.battery_percent)
            .or_else(|| worker_prof.and_then(|p| p.battery_percent));
        let chg = hb
            .and_then(|h| h.battery_charging)
            .or_else(|| worker_prof.and_then(|p| p.battery_charging));
        (pct, chg)
    } else {
        (None, None)
    };
    let uptime_s = if app.transport.is_connected {
        hb.map(|h| h.uptime_ms / 1000)
    } else {
        None
    };

    let line3 = if let Some(pct) = battery_pct {
        let bat_style = if pct < 20 {
            Style::default()
                .fg(color_error())
                .add_modifier(Modifier::BOLD)
        } else {
            style_value()
        };
        let chg_str = match battery_chg {
            Some(true) => " [Charging]",
            Some(false) => " [Discharging]",
            None => "",
        };
        let uptime_str = match uptime_s {
            Some(s) => format!("   Uptime: {}s", s),
            None => "   Uptime: -".to_string(),
        };
        Line::from(vec![
            Span::styled("Battery:   ", style_label()),
            Span::styled(format!("{}%", pct), bat_style),
            Span::styled(chg_str, Style::default().fg(color_accent())),
            Span::styled(uptime_str, Style::default().fg(color_muted())),
        ])
    } else {
        let uptime_str = match uptime_s {
            Some(s) => format!("   Uptime: {}s", s),
            None => "   Uptime: -".to_string(),
        };
        Line::from(vec![
            Span::styled("Battery:   ", style_label()),
            Span::styled("N/A", Style::default().fg(color_muted())),
            Span::styled(uptime_str, Style::default().fg(color_muted())),
        ])
    };

    let (temperature, thermal_status) = if app.transport.is_connected {
        let temp = hb.and_then(|h| h.temperature_celsius);
        let status = hb
            .and_then(|h| h.thermal_status.clone())
            .or_else(|| worker_prof.and_then(|p| p.thermal_status.clone()));
        (temp, status)
    } else {
        (None, None)
    };

    let rtt_str = if app.transport.is_connected {
        match app.transport.rtt_ms {
            Some(ms) => format_duration(ms),
            None => "-".to_string(),
        }
    } else {
        "-".to_string()
    };

    let link_kind = match app.transport.transport_kind {
        Some(pocketbridge_core::TransportKind::Aoa) => "AOA 2.0 USB",
        Some(pocketbridge_core::TransportKind::Lan) => "LAN TCP",
        Some(pocketbridge_core::TransportKind::Adb) => "ADB Tunnel",
        None => "AOA / LAN",
    };

    let line4 = if let Some(temp) = temperature {
        let temp_color = if temp > 45.0 {
            color_error()
        } else if temp > 40.0 {
            color_warning()
        } else {
            color_success()
        };
        let status_str = match thermal_status {
            Some(s) => format!(" ({})", s),
            None => "".to_string(),
        };
        Line::from(vec![
            Span::styled("Thermal:   ", style_label()),
            Span::styled(format!("{:.1} °C", temp), Style::default().fg(temp_color)),
            Span::styled(status_str, Style::default().fg(color_muted())),
            Span::styled(
                format!("   Link: {} ({})", link_kind, rtt_str),
                style_value(),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("Thermal:   ", style_label()),
            Span::styled("N/A", Style::default().fg(color_muted())),
            Span::styled(
                if app.transport.is_connected {
                    format!("   Link: {} ({})", link_kind, rtt_str)
                } else {
                    format!("   Link: Offline ({})", rtt_str)
                },
                Style::default().fg(color_muted()),
            ),
        ])
    };

    let line5 = if app.transport.is_connected {
        Line::from(vec![
            Span::styled("Heartbeat: ", style_label()),
            Span::styled(app.transport.age_string(), style_value()),
            Span::styled(
                " | Mode: Distributed Worker Online",
                Style::default().fg(color_success()),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("Offline:   ", style_label()),
            Span::styled(
                "Connect phone via USB-C and press 'c' to handshake worker",
                Style::default().fg(color_muted()),
            ),
        ])
    };

    let lines = vec![line0, line1, line2, line3, line4, line5];
    let title = format!(" PHONE RESOURCES — FLEET PANEL ({}) ", dev_str);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(border_style)
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), area);
}

/// Render the 1-Click Plugin Toggles Panel (Tier 2)
pub fn render_plugin_toggles(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(" 1-CLICK PLUGIN TOGGLES ([↑/↓] or [←/→] Select, [Space: Toggle]) ");

    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let card_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(inner);

    let llm_focused = app.dashboard_selected_plugin == 0;
    render_llm_card(f, app, card_chunks[0], llm_focused);

    let rend_focused = app.dashboard_selected_plugin == 1;
    render_rendering_card(f, app, card_chunks[1], rend_focused);
}

fn render_llm_card(f: &mut Frame, app: &App, area: Rect, is_focused: bool) {
    let last_llm_task = app
        .tasks
        .iter()
        .rev()
        .find(|t| t.adapter_id == "llm_pipeline.v1" || t.adapter_id == "model_plan.v1");

    let (status_badge, status_detail) = if app.benchmark_running {
        (
            badge_warn("INFERRING"),
            if !app.benchmark_stage.is_empty() {
                app.benchmark_stage.clone()
            } else {
                "Running Distributed Benchmark...".to_string()
            },
        )
    } else if let Some(task) = last_llm_task {
        if app.llm_plugin_active {
            (
                badge_ok("LISTENING"),
                format!(
                    "127.0.0.1:{} ({})",
                    app.llm_gateway_port, task.parameters_summary
                ),
            )
        } else {
            (
                badge_neutral("OFF"),
                format!("Standby ({})", task.parameters_summary),
            )
        }
    } else if app.llm_plugin_active {
        (
            badge_ok("LISTENING"),
            format!("127.0.0.1:{}", app.llm_gateway_port),
        )
    } else {
        (badge_neutral("OFF"), "Gateway Standby".to_string())
    };

    let title_style = if is_focused {
        Style::default()
            .fg(color_accent())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(color_secondary())
    };

    let toggle_hint = if is_focused {
        if area.width >= 45 {
            " [Space: Toggle]"
        } else {
            " [Space]"
        }
    } else {
        ""
    };

    let line0 = Line::from(vec![
        Span::styled(
            if is_focused {
                "▶ [1] LLM Auto-Split"
            } else {
                "  [1] LLM Auto-Split"
            },
            title_style,
        ),
        Span::styled(
            toggle_hint,
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let line1 = Line::from(vec![
        Span::styled("Status: ", style_label()),
        status_badge,
        Span::raw(" "),
        Span::styled(status_detail, style_value()),
    ]);

    let (target_label, target_detail) = if app.transport.is_connected {
        let dev = app
            .worker_profile
            .as_ref()
            .and_then(|p| p.soc.clone().or_else(|| p.device_model.clone()))
            .unwrap_or_else(|| "Phone Worker".to_string());
        (dev, format!(" (RPC :{})", app.transport.port))
    } else if let Some(p) = app.worker_profile.as_ref() {
        let dev = p
            .soc
            .clone()
            .or_else(|| p.device_model.clone())
            .unwrap_or_else(|| "Phone Worker".to_string());
        (dev, " (Offline)".to_string())
    } else {
        ("No Phone Attached".to_string(), " (Standby)".to_string())
    };

    let mut line2_spans = vec![
        Span::styled("Target: ", style_label()),
        Span::styled(
            target_label,
            if app.transport.is_connected {
                style_value()
            } else {
                Style::default().fg(color_muted())
            },
        ),
        Span::styled(target_detail, Style::default().fg(color_muted())),
    ];

    if let Some(task) = last_llm_task {
        let summary = if task.parameters_summary.contains("Split:") {
            let split_part = task
                .parameters_summary
                .split('|')
                .nth(1)
                .unwrap_or("")
                .trim();
            format!(" [{}]", split_part)
        } else if task.parameters_summary.contains("->") {
            let split_part = task
                .parameters_summary
                .split("->")
                .nth(1)
                .unwrap_or("")
                .trim();
            format!(" [{}]", split_part)
        } else {
            format!(" [{}]", task.parameters_summary)
        };
        line2_spans.push(Span::raw(" "));
        line2_spans.push(Span::styled(summary, Style::default().fg(color_success())));
    }

    let line2 = Line::from(line2_spans);

    let mut lines = vec![line0, line1, line2];
    if let Some(task) = last_llm_task {
        let line3 = Line::from(vec![
            Span::styled("Offload: ", style_label()),
            Span::styled(
                &task.parameters_summary,
                Style::default().fg(color_success()),
            ),
        ]);
        lines.push(line3);
    }

    f.render_widget(Paragraph::new(lines), area);
}

fn render_rendering_card(f: &mut Frame, app: &App, area: Rect, is_focused: bool) {
    let (status_badge, status_detail) = if app.rendering_plugin_active {
        (badge_ok("ACTIVE"), "Workers Ready".to_string())
    } else {
        (badge_neutral("INACTIVE"), "Dispatcher Standby".to_string())
    };

    let title_style = if is_focused {
        Style::default()
            .fg(color_accent())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(color_secondary())
    };

    let toggle_hint = if is_focused {
        if area.width >= 45 {
            " [Space: Toggle]"
        } else {
            " [Space]"
        }
    } else {
        ""
    };

    let line0 = Line::from(vec![
        Span::styled(
            if is_focused {
                "▶ [2] Rendering Dispatcher"
            } else {
                "  [2] Rendering Dispatcher"
            },
            title_style,
        ),
        Span::styled(
            toggle_hint,
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let line1 = Line::from(vec![
        Span::styled("Status: ", style_label()),
        status_badge,
        Span::raw(" "),
        Span::styled(status_detail, style_value()),
    ]);

    let line2 = Line::from(vec![
        Span::styled("Adapters: ", style_label()),
        Span::styled("Blender CLI / FFmpeg", style_value()),
        Span::styled(" (2D/1D)", Style::default().fg(color_muted())),
    ]);

    let line3 = Line::from(vec![
        Span::styled("Dispatch: ", style_label()),
        Span::styled("Dynamic Tile Slices", Style::default().fg(color_info())),
        Span::styled(" (Standby)", Style::default().fg(color_muted())),
    ]);

    f.render_widget(Paragraph::new(vec![line0, line1, line2, line3]), area);
}

/// Render the Live Activity Feed panel with auto-scrolling tail-follow (Tier 3)
pub fn render_activity_feed(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(" LIVE ACTIVITY FEED (Intercepted Runs, Layer Offloads & Dispatches) ");

    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let visible_capacity = inner.height as usize;
    let total = app.activity_feed.len();

    if total == 0 {
        let empty_msg = Line::from(Span::styled(
            " No activity recorded yet. Standing by for Ollama requests or render dispatches...",
            Style::default().fg(color_muted()),
        ));
        f.render_widget(Paragraph::new(vec![empty_msg]), inner);
        return;
    }

    // Auto-scroll / Tail-follow: take the newest events that fit in visible capacity
    let start_idx = total.saturating_sub(visible_capacity);
    let visible_slice = &app.activity_feed[start_idx..];

    let lines: Vec<Line> = visible_slice
        .iter()
        .map(|item| {
            let ts_span = Span::styled(
                format!("{} ", item.timestamp),
                Style::default().fg(color_muted()),
            );

            let (comp_badge, comp_color) = match item.component.to_uppercase().as_str() {
                "OLLAMA" | "GATEWAY" | "LLM_PROXY" => ("[OLLAMA ]", color_accent()),
                "OFFLOAD" | "LLM_SPLIT" => ("[OFFLOAD]", color_success()),
                "RENDER" | "DISPATCH" | "RENDERING" => ("[RENDER ]", color_warning()),
                "PLUGIN" => ("[PLUGIN ]", color_secondary()),
                "FLEET" | "WORKER" => ("[FLEET  ]", color_info()),
                _ => ("[SYSTEM ]", color_muted()),
            };
            let comp_span = Span::styled(
                format!("{} ", comp_badge),
                Style::default().fg(comp_color).add_modifier(Modifier::BOLD),
            );

            let event_span = Span::styled(
                format!("{:<15} ", format!("[{}]", item.event_type)),
                Style::default().fg(color_secondary()),
            );

            let desc_span = Span::styled(&item.description, style_value());

            Line::from(vec![ts_span, comp_span, event_span, desc_span])
        })
        .collect();

    f.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::App;
    use crate::tui::theme;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn buffer_to_string(buffer: &ratatui::buffer::Buffer) -> String {
        let mut s = String::new();
        for y in buffer.area.top()..buffer.area.bottom() {
            for x in buffer.area.left()..buffer.area.right() {
                s.push_str(buffer[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn test_dashboard_rendering_across_resolutions() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        app.host.cpu_cores = 16;
        app.host.cpu_usage_pct = 32.5;
        app.host.ram_used_bytes = 16 * 1024 * 1024 * 1024;
        app.host.ram_total_bytes = 64 * 1024 * 1024 * 1024;
        app.host.ram_available_bytes = 48 * 1024 * 1024 * 1024;

        app.record_activity_with_timestamp(
            "12:00:01",
            "OLLAMA",
            "INTERCEPT_REQ",
            "POST /api/chat: model=llama3:8b",
        );
        app.record_activity_with_timestamp(
            "12:00:02",
            "OFFLOAD",
            "LAYER_PLAN",
            "18/32 layers offloaded to Galaxy S25 Ultra (Adreno GPU)",
        );
        app.record_activity_with_timestamp(
            "12:00:03",
            "RENDER",
            "TILE_DISPATCH",
            "Dispatched tile (0,0,960,540) to S25 Ultra",
        );

        for (w, h) in [(80, 24), (100, 30), (120, 40)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
            terminal
                .draw(|f| render(f, &app, f.area()))
                .expect("Draw failed");
            let out = buffer_to_string(terminal.backend().buffer());

            // 1. Host Resources Panel
            assert!(
                out.contains("HOST RESOURCES"),
                "Missing Host Panel at {}x{}",
                w,
                h
            );
            assert!(out.contains("Memory:"), "Missing Memory at {}x{}", w, h);
            assert!(out.contains("CPU:"), "Missing CPU at {}x{}", w, h);

            // 2. Connected Phone Fleet Panel
            assert!(
                out.contains("PHONE RESOURCES") || out.contains("FLEET PANEL"),
                "Missing Phone Fleet Panel at {}x{}",
                w,
                h
            );

            // 3. 1-Click Plugin Toggles
            assert!(
                out.contains("PLUGIN TOGGLES"),
                "Missing Plugin Toggles at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("LLM Auto-Split"),
                "Missing LLM Toggle at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("Rendering Dispatcher"),
                "Missing Rendering Toggle at {}x{}",
                w,
                h
            );

            // 4. Live Activity Feed
            assert!(
                out.contains("LIVE ACTIVITY FEED"),
                "Missing Live Activity Feed at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("[OLLAMA ]"),
                "Missing OLLAMA badge at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("[OFFLOAD]"),
                "Missing OFFLOAD badge at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("llama3:8b"),
                "Missing intercepted model description at {}x{}",
                w,
                h
            );
        }
    }

    #[test]
    fn test_dashboard_space_key_plugin_toggling() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        assert!(!app.llm_plugin_active);
        assert!(!app.rendering_plugin_active);
        assert_eq!(app.dashboard_selected_plugin, 0);

        // 1. Toggle LLM Auto-Split ON with Space
        app.toggle_dashboard_selected_plugin();
        assert!(app.llm_plugin_active);
        assert!(app.current_status().unwrap_or("").contains("activated"));
        let last_event = app.activity_feed.last().expect("Activity recorded");
        assert_eq!(last_event.component, "OLLAMA");
        assert_eq!(last_event.event_type, "GATEWAY_START");
        assert!(last_event.description.contains("127.0.0.1:11434"));

        // 2. Toggle LLM Auto-Split OFF
        app.toggle_dashboard_selected_plugin();
        assert!(!app.llm_plugin_active);
        let last_event = app.activity_feed.last().expect("Activity recorded");
        assert_eq!(last_event.event_type, "GATEWAY_STOP");

        // 3. Navigate selection to Rendering Dispatcher (plugin index 1)
        app.dashboard_select_next_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);

        // 4. Toggle Rendering Dispatcher ON with Space
        app.toggle_dashboard_selected_plugin();
        assert!(app.rendering_plugin_active);
        let last_event = app.activity_feed.last().expect("Activity recorded");
        assert_eq!(last_event.component, "RENDER");
        assert_eq!(last_event.event_type, "DISPATCHER_ACTIVATE");

        // 5. Toggle Rendering Dispatcher OFF
        app.toggle_dashboard_selected_plugin();
        assert!(!app.rendering_plugin_active);
        let last_event = app.activity_feed.last().expect("Activity recorded");
        assert_eq!(last_event.event_type, "DISPATCHER_DEACTIVATE");

        // 6. Navigate back to plugin index 0
        app.dashboard_select_prev_plugin();
        assert_eq!(app.dashboard_selected_plugin, 0);
    }

    #[test]
    fn test_activity_feed_ring_buffer_bounds_and_auto_scroll() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        for i in 0..150 {
            app.record_activity_with_timestamp(
                &format!("10:{:02}:{:02}", i / 60, i % 60),
                "SYSTEM",
                "BENCH",
                format!("Benchmark payload run #{:03}", i),
            );
        }
        assert_eq!(app.activity_feed.len(), 100);
        assert_eq!(
            app.activity_feed.first().unwrap().description,
            "Benchmark payload run #050"
        );
        assert_eq!(
            app.activity_feed.last().unwrap().description,
            "Benchmark payload run #149"
        );

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
        terminal
            .draw(|f| render(f, &app, f.area()))
            .expect("Draw failed");
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("run #149"));
        assert!(out.contains("run #148"));
        assert!(!out.contains("run #001"));
        assert!(!out.contains("run #049"));
    }

    #[test]
    fn test_adversarial_m2_dashboard_multires_toggles_and_navigation() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        // Populate test data
        app.host.cpu_cores = 16;
        app.host.cpu_model = "AMD Ryzen 9 7950X 16-Core Processor".to_string();
        app.host.cpu_usage_pct = 42.8;
        app.host.ram_used_bytes = 18 * 1024 * 1024 * 1024;
        app.host.ram_total_bytes = 64 * 1024 * 1024 * 1024;
        app.host.ram_available_bytes = 46 * 1024 * 1024 * 1024;
        app.host.swap_used_bytes = 1024 * 1024 * 1024;
        app.host.swap_total_bytes = 32 * 1024 * 1024 * 1024;
        app.host.load_1m = 1.15;
        app.host.load_5m = 0.95;
        app.host.load_15m = 0.82;
        app.host.os = "Linux 6.8.0-arch1-1".to_string();
        app.host.kernel = "6.8.0".to_string();

        app.worker_profile = Some(pocketbridge_core::DeviceProfile {
            role: "worker".into(),
            hostname: Some("phone-worker-01".into()),
            os: "Android".into(),
            os_version: "15".into(),
            architecture: "aarch64".into(),
            cpu_model: "Snapdragon 8 Elite".into(),
            cpu_cores: 8,
            ram_total_bytes: 12 * 1024 * 1024 * 1024,
            ram_available_bytes: Some(6 * 1024 * 1024 * 1024),
            gpu: Some("Adreno 830".into()),
            storage_total_bytes: None,
            storage_available_bytes: None,
            android_api_level: Some(35),
            device_model: Some("Galaxy S25 Ultra".into()),
            soc: Some("Snapdragon 8 Elite".into()),
            battery_percent: Some(85),
            battery_charging: Some(true),
            thermal_status: Some("nominal".into()),
        });
        app.transport.is_connected = true;
        app.transport.port = 50052;
        app.transport.rtt_ms = Some(0.45);
        app.transport.last_heartbeat = Some(pocketbridge_core::HeartbeatPayload {
            uptime_ms: 3_600_000,
            cpu_usage_percent: Some(18.5),
            memory_used_bytes: Some(6 * 1024 * 1024 * 1024),
            memory_total_bytes: Some(12 * 1024 * 1024 * 1024),
            temperature_celsius: Some(31.5),
            battery_percent: Some(85),
            battery_charging: Some(true),
            thermal_status: Some("nominal".into()),
        });

        // Add activity events
        app.record_activity_with_timestamp(
            "14:10:01",
            "OLLAMA",
            "INTERCEPT",
            "GET /api/tags: 2 models returned",
        );
        app.record_activity_with_timestamp(
            "14:10:05",
            "OFFLOAD",
            "LAYER_SPLIT",
            "Offloaded 20/33 layers to Galaxy S25 Ultra",
        );
        app.record_activity_with_timestamp(
            "14:10:09",
            "RENDER",
            "TILE_PACKET",
            "Tile 0,0 stitched successfully",
        );

        // 1. Multi-resolution stress testing
        let test_resolutions = [
            (80, 24),  // Standard 80x24
            (100, 30), // 100x30
            (120, 40), // 120x40
            (160, 50), // Ultrawide
            (200, 60), // Giant terminal
            (69, 24),  // Narrow threshold (<70 cols, stacking trigger)
            (60, 24),  // Narrow
            (50, 24),  // Narrow 50 col
            (40, 20),  // Extreme narrow 40 col
            (30, 15),  // Extreme narrow 30 col
            (20, 10),  // Extreme small
            (10, 5),   // Extreme minimal
            (80, 10),  // Short terminal
            (80, 17),  // Exact budget
        ];

        for (w, h) in test_resolutions {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).expect("Terminal init failed");
            let draw_res = terminal.draw(|f| render(f, &app, f.area()));
            assert!(draw_res.is_ok(), "Panic during render at {}x{}", w, h);

            let out = buffer_to_string(terminal.backend().buffer());
            if (w == 80 && h == 24) || (w == 65 && h == 30) {
                eprintln!("=== BUFFER RENDERED AT {}x{} ===\n{}", w, h, out);
            }
            // For standard resolutions, verify all four panels are present
            if w >= 80 && h >= 24 {
                assert!(
                    out.contains("HOST RESOURCES"),
                    "Host panel missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("Memory:"),
                    "Memory line missing at {}x{}",
                    w,
                    h
                );
                assert!(out.contains("CPU:"), "CPU line missing at {}x{}", w, h);

                assert!(
                    out.contains("PHONE RESOURCES") || out.contains("FLEET PANEL"),
                    "Fleet panel missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("Galaxy S25 Ultra"),
                    "Device name missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("Snapdragon 8 Elite"),
                    "SoC missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("ONLINE"),
                    "Status badge missing at {}x{}",
                    w,
                    h
                );

                assert!(
                    out.contains("PLUGIN TOGGLES"),
                    "Plugin toggles missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("LLM Auto-Split"),
                    "LLM card missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("Rendering Dispatcher"),
                    "Rendering card missing at {}x{}",
                    w,
                    h
                );

                assert!(
                    out.contains("LIVE ACTIVITY FEED"),
                    "Activity feed missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("[OLLAMA ]"),
                    "Ollama badge missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("[OFFLOAD]"),
                    "Offload badge missing at {}x{}",
                    w,
                    h
                );
                assert!(
                    out.contains("[RENDER ]"),
                    "Render badge missing at {}x{}",
                    w,
                    h
                );
            }
        }

        // 2. Test narrow stacking (<70 cols)
        let backend_narrow = TestBackend::new(65, 30);
        let mut term_narrow = Terminal::new(backend_narrow).expect("Narrow terminal init failed");
        term_narrow
            .draw(|f| render(f, &app, f.area()))
            .expect("Narrow draw failed");
        let narrow_out = buffer_to_string(term_narrow.backend().buffer());
        assert!(narrow_out.contains("HOST RESOURCES"));
        assert!(narrow_out.contains("PHONE RESOURCES"));

        // 3. Navigation between plugins: Up/Down, Left/Right
        app.dashboard_selected_plugin = 0;
        app.dashboard_select_next_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);
        // Exceed max bounds
        app.dashboard_select_next_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);
        // Prev
        app.dashboard_select_prev_plugin();
        assert_eq!(app.dashboard_selected_plugin, 0);
        // Underflow bounds
        app.dashboard_select_prev_plugin();
        assert_eq!(app.dashboard_selected_plugin, 0);
        // Cycle
        app.dashboard_cycle_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);
        app.dashboard_cycle_plugin();
        assert_eq!(app.dashboard_selected_plugin, 0);

        // 4. Space key toggle state transitions
        assert!(!app.llm_plugin_active);
        assert!(!app.rendering_plugin_active);

        // Space on plugin 0 -> LLM active
        app.toggle_dashboard_selected_plugin();
        assert!(app.llm_plugin_active);
        assert_eq!(
            app.activity_feed.last().unwrap().event_type,
            "GATEWAY_START"
        );

        // Space on plugin 0 again -> LLM inactive
        app.toggle_dashboard_selected_plugin();
        assert!(!app.llm_plugin_active);
        assert_eq!(app.activity_feed.last().unwrap().event_type, "GATEWAY_STOP");

        // Navigate to plugin 1
        app.dashboard_select_next_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);

        // Space on plugin 1 -> Rendering active
        app.toggle_dashboard_selected_plugin();
        assert!(app.rendering_plugin_active);
        assert_eq!(
            app.activity_feed.last().unwrap().event_type,
            "DISPATCHER_ACTIVATE"
        );

        // Space on plugin 1 again -> Rendering inactive
        app.toggle_dashboard_selected_plugin();
        assert!(!app.rendering_plugin_active);
        assert_eq!(
            app.activity_feed.last().unwrap().event_type,
            "DISPATCHER_DEACTIVATE"
        );

        // 5. Rapid toggle stress (500 cycles)
        for _ in 0..500 {
            app.dashboard_cycle_plugin();
            app.toggle_dashboard_selected_plugin();
        }
        // Ensure activity feed stays bounded at 100 items
        assert_eq!(app.activity_feed.len(), 100);

        // 6. Offline phone fallback rendering
        app.worker_profile = None;
        app.transport.last_heartbeat = None;
        app.transport.is_connected = false;
        app.transport.is_connecting = false;
        let backend_offline = TestBackend::new(80, 24);
        let mut term_offline =
            Terminal::new(backend_offline).expect("Offline terminal init failed");
        term_offline
            .draw(|f| render(f, &app, f.area()))
            .expect("Offline draw failed");
        let offline_out = buffer_to_string(term_offline.backend().buffer());
        assert!(offline_out.contains("OFFLINE"));
        assert!(offline_out.contains("No Phone Attached"));
        assert!(offline_out.contains("N/A"));
    }

    #[test]
    fn test_empirical_challenger_m2_adversarial_oracle() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        // 1. Empirically verify state transitions and Space key toggling
        // Initial state: both plugins OFF, cursor at 0
        assert_eq!(app.dashboard_selected_plugin, 0);
        assert!(!app.llm_plugin_active);
        assert!(!app.rendering_plugin_active);
        assert!(app.activity_feed.is_empty());

        // Press Space on Dashboard (index 0: LLM Auto-Split)
        app.toggle_dashboard_selected_plugin();
        assert!(
            app.llm_plugin_active,
            "LLM plugin must be active after Space"
        );
        assert_eq!(app.activity_feed.len(), 1);
        assert_eq!(app.activity_feed[0].component, "OLLAMA");
        assert_eq!(app.activity_feed[0].event_type, "GATEWAY_START");
        assert!(app.activity_feed[0].description.contains("127.0.0.1:11434"));

        // Render and verify UI card 0 reflects LISTENING
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("Terminal init failed");
        terminal
            .draw(|f| render(f, &app, f.area()))
            .expect("Draw failed");
        let buf_str = buffer_to_string(terminal.backend().buffer());
        assert!(
            buf_str.contains("LISTENING"),
            "Card must display LISTENING badge"
        );
        assert!(
            buf_str.contains("127.0.0.1:11434"),
            "Card must display gateway address"
        );

        // Press Space again on LLM Auto-Split -> OFF
        app.toggle_dashboard_selected_plugin();
        assert!(
            !app.llm_plugin_active,
            "LLM plugin must be inactive after second Space"
        );
        assert_eq!(app.activity_feed.len(), 2);
        assert_eq!(app.activity_feed[1].component, "OLLAMA");
        assert_eq!(app.activity_feed[1].event_type, "GATEWAY_STOP");

        terminal
            .draw(|f| render(f, &app, f.area()))
            .expect("Draw failed");
        let buf_str = buffer_to_string(terminal.backend().buffer());
        assert!(buf_str.contains("OFF"), "Card must display OFF badge");
        assert!(
            buf_str.contains("Gateway Standby"),
            "Card must display Standby"
        );

        // Navigate cursor to Card 1 (Rendering Dispatcher)
        app.dashboard_select_next_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);

        // Press Space on Rendering Dispatcher -> ACTIVE
        app.toggle_dashboard_selected_plugin();
        assert!(
            app.rendering_plugin_active,
            "Rendering plugin must be active after Space"
        );
        assert_eq!(app.activity_feed.len(), 3);
        assert_eq!(app.activity_feed[2].component, "RENDER");
        assert_eq!(app.activity_feed[2].event_type, "DISPATCHER_ACTIVATE");

        terminal
            .draw(|f| render(f, &app, f.area()))
            .expect("Draw failed");
        let buf_str = buffer_to_string(terminal.backend().buffer());
        assert!(buf_str.contains("ACTIVE"), "Card must display ACTIVE badge");
        assert!(
            buf_str.contains("Workers Ready"),
            "Card must display Workers Ready"
        );

        // Press Space again on Rendering Dispatcher -> INACTIVE
        app.toggle_dashboard_selected_plugin();
        assert!(
            !app.rendering_plugin_active,
            "Rendering plugin must be inactive after second Space"
        );
        assert_eq!(app.activity_feed.len(), 4);
        assert_eq!(app.activity_feed[3].component, "RENDER");
        assert_eq!(app.activity_feed[3].event_type, "DISPATCHER_DEACTIVATE");

        terminal
            .draw(|f| render(f, &app, f.area()))
            .expect("Draw failed");
        let buf_str = buffer_to_string(terminal.backend().buffer());
        assert!(
            buf_str.contains("INACTIVE"),
            "Card must display INACTIVE badge"
        );
        assert!(
            buf_str.contains("Dispatcher Standby"),
            "Card must display Standby"
        );

        // 2. Cursor navigation bounds & clamp stress testing
        for _ in 0..100 {
            app.dashboard_select_next_plugin();
            assert_eq!(
                app.dashboard_selected_plugin, 1,
                "Cursor next must clamp at 1"
            );
        }
        for _ in 0..100 {
            app.dashboard_select_prev_plugin();
            assert_eq!(
                app.dashboard_selected_plugin, 0,
                "Cursor prev must clamp at 0"
            );
        }

        // 3. Stress-test ring buffer bounds: pushing 5,000 items strictly caps at 100
        app.clear_activity_feed();
        assert_eq!(app.activity_feed.len(), 0);

        for i in 0..5000 {
            app.record_activity_with_timestamp(
                "12:00:00",
                "STRESS",
                "BOUND_CHECK",
                format!("Stress payload sequence #{:05}", i),
            );
            assert!(
                app.activity_feed.len() <= 100,
                "Ring buffer breached 100 at iteration {}",
                i
            );
        }
        assert_eq!(
            app.activity_feed.len(),
            100,
            "Ring buffer must strictly cap at 100"
        );
        assert_eq!(
            app.activity_feed.first().unwrap().description,
            "Stress payload sequence #04900"
        );
        assert_eq!(
            app.activity_feed.last().unwrap().description,
            "Stress payload sequence #04999"
        );

        // 4. Auto-scrolling tail-follow in render_activity_feed
        // Terminal 80x24: activity feed gets 11 rows (border=2, inner=9)
        let backend = TestBackend::new(80, 24);
        let mut term = Terminal::new(backend).expect("Terminal init failed");
        term.draw(|f| render(f, &app, f.area()))
            .expect("Draw failed");
        let out = buffer_to_string(term.backend().buffer());

        // Must display the newest 9 items (#04991 through #04999)
        assert!(
            out.contains("sequence #04999"),
            "Must contain latest item #04999"
        );
        assert!(out.contains("sequence #04995"), "Must contain item #04995");
        assert!(out.contains("sequence #04991"), "Must contain item #04991");
        // Must NOT contain older items (#04900 through #04990)
        assert!(
            !out.contains("sequence #04900"),
            "Must NOT contain evicted/scrolled #04900"
        );
        assert!(
            !out.contains("sequence #04950"),
            "Must NOT contain scrolled-off #04950"
        );
        assert!(
            !out.contains("sequence #04990"),
            "Must NOT contain scrolled-off #04990"
        );

        // Verify explicit slice logic with a small render area (inner height = 2)
        // Draw activity feed directly into a 80x4 Rect (inner height = 2)
        let test_area = Rect::new(0, 0, 80, 4);
        term.draw(|f| render_activity_feed(f, &app, test_area))
            .expect("Draw failed");
        let out_small = buffer_to_string(term.backend().buffer());
        assert!(
            out_small.contains("sequence #04999"),
            "Height 2 slice must contain latest item #04999"
        );
        assert!(
            out_small.contains("sequence #04998"),
            "Height 2 slice must contain second latest #04998"
        );
        assert!(
            !out_small.contains("sequence #04997"),
            "Height 2 slice must NOT contain #04997"
        );

        // Zero-height and minimal height resilience
        for h in 0..4 {
            let zero_area = Rect::new(0, 0, 80, h);
            term.draw(|f| render_activity_feed(f, &app, zero_area))
                .expect("Draw failed");
        }
    }
}
