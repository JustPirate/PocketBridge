use super::app::App;
use super::theme::*;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(12), // Decision Card, Approval Gate & Partition Plan
            Constraint::Length(8),  // Cost Model & Transfer Estimates
            Constraint::Min(4),     // Scheduler Controls & Operator Disclaimers
        ])
        .split(area);

    // 1. Decision Card
    render_decision_card(f, app, chunks[0]);

    // 2. Cost Model Equations & Estimates
    render_cost_model(f, app, chunks[1]);

    // 3. Controls & Notes
    render_controls_and_notes(f, app, chunks[2]);
}

fn render_decision_card(f: &mut Frame, app: &App, area: Rect) {
    let dec_opt = app.scheduler_decision.as_ref();

    let lines = if let Some(d) = dec_opt {
        let (decision_badge, reason_color) = if d.approved_for_offload {
            (badge_ok("OFFLOAD RECOMMENDED"), color_success())
        } else {
            (badge_warn("EXECUTE LOCALLY ON HOST"), color_warning())
        };

        let (approval_badge, approval_text) = if app.is_scheduler_dispatch_approved() {
            (
                badge_ok("APPROVED BY OPERATOR"),
                "Dispatch policy approved. Workload authorized for execution (Press [Enter]).",
            )
        } else if app.scheduler_approved {
            (
                badge_warn("PLAN MODIFIED - RE-APPROVAL REQUIRED"),
                "Plan parameters changed after approval. Press 'a' to re-authorize.",
            )
        } else {
            (
                badge_warn("STAGED - AWAITING APPROVAL"),
                "Press 'a' to grant operator approval before dispatch.",
            )
        };

        let mem_check = if d.constraints.memory_ok {
            "[✓] Passed (Memory headroom OK)"
        } else {
            "[✗] Failed or unverified memory headroom"
        };
        let bat_check = if d.constraints.battery_ok {
            "[✓] Passed (Battery > 15% / Charging)"
        } else {
            "[✗] Failed or unverified battery gate"
        };
        let thermal_check = if d.constraints.thermal_ok {
            "[✓] Passed (Thermals: Normal)"
        } else {
            "[!] Thermal warning / throttle detected"
        };
        let rtt_check = if d.constraints.link_ok {
            "[✓] Passed (USB RTT < 50ms)"
        } else {
            "[✗] Failed (Link RTT > 50ms or offline)"
        };

        let payload_bytes = (app.scheduler_records as usize) * 16;
        let chunk_count = (payload_bytes / 65536).max(1);

        vec![
            Line::from(vec![
                Span::styled("EVALUATED TASK:     ", style_label()),
                Span::styled(format!("chunk_transform ({} records, {} rounds)", app.scheduler_records, app.scheduler_rounds), style_value()),
                Span::styled("  Payload: ", style_label()),
                Span::styled(format!("{} ({} chunks @ 64 KB)", format_bytes(payload_bytes as u64), chunk_count), Style::default().fg(color_secondary())),
            ]),
            Line::from(vec![
                Span::styled("ANALYTICAL MODEL:   ", style_label()),
                decision_badge,
                Span::raw("   "),
                Span::styled(format!("Predicted Speedup: {:.2}x", d.estimates.predicted_speedup), Style::default().fg(reason_color).add_modifier(Modifier::BOLD)),
                Span::styled(format!(" (Required margin: {:.2}x)", app.scheduler_margin), Style::default().fg(color_muted())),
            ]),
            Line::from(vec![
                Span::styled("OPERATOR APPROVAL:  ", style_label()),
                approval_badge,
                Span::raw("   "),
                Span::styled(approval_text, style_value()),
            ]),
            Line::from(vec![
                Span::styled("FAULT & LEASE POLICY:", style_label()),
                Span::styled(" Lease: 5,000 ms | Heartbeat: 2,500 ms | Retries: 3 attempts | Cancel Target: <= 500 ms", Style::default().fg(color_muted())),
            ]),
            Line::from(vec![
                Span::styled("PRIMARY RATIONALE:  ", style_label()),
                Span::styled(&d.decision_reason, Style::default().fg(color_fg())),
            ]),
            Line::from(vec![
                Span::styled("SAFETY GATES:       ", style_label()),
                Span::styled("  * Memory: ", style_label()),
                Span::styled(mem_check, Style::default().fg(color_success())),
                Span::styled("    * Battery: ", style_label()),
                Span::styled(bat_check, Style::default().fg(color_success())),
            ]),
            Line::from(vec![
                Span::styled("                    ", style_label()),
                Span::styled("  * Thermals: ", style_label()),
                Span::styled(thermal_check, Style::default().fg(color_success())),
                Span::styled("  * Link RTT: ", style_label()),
                Span::styled(rtt_check, Style::default().fg(color_success())),
            ]),
        ]
    } else {
        vec![
            Line::from(Span::styled("Scheduler has not evaluated a task plan yet.", Style::default().fg(color_muted()))),
            Line::from(Span::raw("Press 'p' or adjust workload parameters with '+/-' to trigger explainable evaluation.")),
        ]
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_focused())
        .title(" EXPLAINABLE SCHEDULING DECISION & SAFETY GATES ");

    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}

fn render_cost_model(f: &mut Frame, app: &App, area: Rect) {
    let dec_opt = app.scheduler_decision.as_ref();

    let lines = if let Some(d) = dec_opt {
        vec![
            Line::from(vec![
                Span::styled("ANALYTICAL COST MODEL: ", style_label()),
                Span::styled(
                    "Speedup = T_local / (T_transfer_in + T_remote_compute + T_transfer_out)",
                    Style::default().fg(color_accent()),
                ),
            ]),
            Line::from(vec![
                Span::styled("  * Predicted Local Compute:   ", style_label()),
                Span::styled(format_duration(d.estimates.local_compute_ms), style_value()),
                Span::styled(
                    " (Host capacity factor: ",
                    Style::default().fg(color_muted()),
                ),
                Span::styled(
                    format!("{:.0}%", app.scheduler_host_load * 100.0),
                    Style::default().fg(color_accent()),
                ),
                Span::styled(")", Style::default().fg(color_muted())),
            ]),
            Line::from(vec![
                Span::styled("  * Predicted Remote Compute:  ", style_label()),
                Span::styled(
                    format_duration(d.estimates.remote_compute_ms),
                    style_value(),
                ),
                Span::styled(
                    " (ARM NDK C++ SIMD engine)",
                    Style::default().fg(color_muted()),
                ),
            ]),
            Line::from(vec![
                Span::styled("  * Predicted USB Transfer:    ", style_label()),
                Span::styled(
                    format_duration(d.estimates.transfer_in_ms + d.estimates.transfer_out_ms),
                    style_value(),
                ),
                Span::styled(
                    " (Link RTT + Payload framing)",
                    Style::default().fg(color_muted()),
                ),
            ]),
            Line::from(vec![
                Span::styled("  * Total Remote Overhead:     ", style_label()),
                Span::styled(
                    format_duration(d.estimates.remote_total_ms),
                    Style::default().fg(color_warning()),
                ),
            ]),
        ]
    } else {
        vec![Line::from(Span::styled(
            "Awaiting scheduler calculation...",
            Style::default().fg(color_muted()),
        ))]
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(" COST MODEL LATENCY BREAKDOWN ");

    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}

fn render_controls_and_notes(f: &mut Frame, app: &App, area: Rect) {
    let lines = vec![
        Line::from(vec![
            Span::styled("CONTROLS: ", style_label()),
            Span::styled("[a] ", Style::default().fg(color_accent())),
            Span::styled(if app.scheduler_approved { "Revoke Approval   " } else { "Approve Dispatch   " }, style_value()),
            Span::styled("[h] ", Style::default().fg(color_accent())),
            Span::styled(format!("Host Load ({:.0}%)   ", app.scheduler_host_load * 100.0), style_value()),
            Span::styled("[+/-] ", Style::default().fg(color_accent())),
            Span::styled(format!("Records ({})   ", app.scheduler_records), style_value()),
            Span::styled("[p] ", Style::default().fg(color_accent())),
            Span::styled("Re-evaluate Plan", style_value()),
        ]),
        Line::from(Span::styled(
            "Note: Analytical resource-allocation based on hardware capabilities and measured USB link latency.",
            Style::default().fg(color_muted()),
        )),
        Line::from(Span::styled(
            "It establishes safety bounds; state transitions require operator approval before dispatch.",
            Style::default().fg(color_muted()),
        )),
    ];

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(" POLICY PARAMETERS & OPERATOR DISPATCH GATES ");

    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
}
