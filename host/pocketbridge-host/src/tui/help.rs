use super::app::{ActionItem, App};
use super::theme::*;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

/// Render centered popup modal with percentage or minimum bounds
pub fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

pub fn render_help_modal(f: &mut Frame, app: &App, area: Rect) {
    let popup_area = if area.width < 90 {
        centered_rect(96, 92, area)
    } else {
        centered_rect(82, 84, area)
    };
    f.render_widget(Clear, popup_area);

    let lines = vec![
        Line::from(vec![Span::styled(
            "POCKETBRIDGE SHORTCUT & COMMAND CHEAT SHEET",
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(Span::styled(
            "─".repeat(popup_area.width.saturating_sub(4) as usize),
            Style::default().fg(color_muted()),
        )),
        Line::from(Span::raw("")),
        // 1. GLOBAL NAVIGATION
        Line::from(vec![Span::styled(
            "GLOBAL NAVIGATION:",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  1 .. 7         ", Style::default().fg(color_accent())),
            Span::styled(
                "Primary tabs: [1]Dash [2]Devs [3]Bridge [4]Tasks [5]Sched [6]Ins [7]Doctor",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  8/,, 9/0/l     ", Style::default().fg(color_accent())),
            Span::styled(
                "Secondary screens: [8/,] Settings  [9/0/l] Logs",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  F1 .. F10      ", Style::default().fg(color_accent())),
            Span::styled(
                "Direct function-key jump to any of the 9 screens (F1 .. F9/F10)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Tab / S-Tab    ", Style::default().fg(color_accent())),
            Span::styled(
                "Next / Previous screen (or cycle panes in Settings)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Space          ", Style::default().fg(color_accent())),
            Span::styled(
                "Open Command & Action Palette (search all commands)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  ?              ", Style::default().fg(color_accent())),
            Span::styled("Toggle this Help cheat sheet modal", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  q / Ctrl+C     ", Style::default().fg(color_accent())),
            Span::styled(
                "Quit application safely (restores terminal state)",
                style_value(),
            ),
        ]),
        Line::from(Span::raw("")),
        // 2. DASHBOARD & DEVICES
        Line::from(vec![Span::styled(
            "DASHBOARD & DEVICES (Screens 1 & 2):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  c              ", Style::default().fg(color_accent())),
            Span::styled(
                "Connect & authenticate worker phone (AOA 2.0 USB / LAN)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  p              ", Style::default().fg(color_accent())),
            Span::styled(
                "Open Pairing Modal (6-digit code & optional LAN IP:Port)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  d              ", Style::default().fg(color_accent())),
            Span::styled("Disconnect active worker session safely", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  j              ", Style::default().fg(color_accent())),
            Span::styled(
                "Run quick calibration job (50,000 records SIMD transform)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  r              ", Style::default().fg(color_accent())),
            Span::styled(
                "Refresh host & worker telemetry / heartbeat ping",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  ↑ / ↓          ", Style::default().fg(color_accent())),
            Span::styled("Select worker node in cluster devices table", style_value()),
        ]),
        Line::from(Span::raw("")),
        // 3. BRIDGE & WORKLOAD RUNNER
        Line::from(vec![Span::styled(
            "BRIDGE & WORKLOAD RUNNER (Screen 3):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  Enter / w      ", Style::default().fg(color_accent())),
            Span::styled(
                "Open / toggle interactive Workload Runner drawer",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  ↑ / ↓          ", Style::default().fg(color_accent())),
            Span::styled(
                "Select plugin in table or navigate configuration fields in drawer",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  ← / →          ", Style::default().fg(color_accent())),
            Span::styled(
                "Cycle execution mode (Local/Remote/Hybrid) or operation type",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  + / -          ", Style::default().fg(color_accent())),
            Span::styled(
                "Scale workload records / items quantity (10k to 1M)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Enter / r      ", Style::default().fg(color_accent())),
            Span::styled(
                "Launch workload asynchronously in the background",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  x              ", Style::default().fg(color_accent())),
            Span::styled("Safely cancel currently executing workload", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  i / u          ", Style::default().fg(color_accent())),
            Span::styled(
                "Install package from catalog / uninstall plugin",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Tab / Esc      ", Style::default().fg(color_accent())),
            Span::styled(
                "Return focus to plugins table or close drawer",
                style_value(),
            ),
        ]),
        Line::from(Span::raw("")),
        // 4. TASKS & QUEUE
        Line::from(vec![Span::styled(
            "TASKS & QUEUE HISTORY (Screen 4):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  ↑ / ↓          ", Style::default().fg(color_accent())),
            Span::styled(
                "Select task to inspect latency breakdown, speedup & SHA-256",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  x              ", Style::default().fg(color_accent())),
            Span::styled("Safely cancel running task / execution", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  j              ", Style::default().fg(color_accent())),
            Span::styled("Trigger fast calibration job across link", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  r              ", Style::default().fg(color_accent())),
            Span::styled("Refresh task queue status and history", style_value()),
        ]),
        Line::from(Span::raw("")),
        // 5. SCHEDULER & COST MODEL
        Line::from(vec![Span::styled(
            "SCHEDULER & COST MODEL (Screen 5):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  a              ", Style::default().fg(color_accent())),
            Span::styled(
                "Approve / revoke operator authorization for task dispatch",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Enter          ", Style::default().fg(color_accent())),
            Span::styled(
                "Dispatch task according to approved plan (offload or local)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  h              ", Style::default().fg(color_accent())),
            Span::styled(
                "Toggle simulated host load capacity (100%, 50%, 20%, 5%)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  + / -          ", Style::default().fg(color_accent())),
            Span::styled(
                "Adjust candidate workload scale (50k, 500k, 2M, 5M records)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  p              ", Style::default().fg(color_accent())),
            Span::styled(
                "Re-evaluate analytical cost-benefit decision and safety gates",
                style_value(),
            ),
        ]),
        Line::from(Span::raw("")),
        // 6. INSIGHTS & BENCHMARKS
        Line::from(vec![Span::styled(
            "INSIGHTS & BENCHMARKS (Screen 6):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  ↑ / ↓          ", Style::default().fg(color_accent())),
            Span::styled("Select benchmark target suite from menu", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  Enter          ", Style::default().fg(color_accent())),
            Span::styled(
                "Execute selected benchmark suite across physical USB link",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  + / -          ", Style::default().fg(color_accent())),
            Span::styled(
                "Adjust runs / repetitions per payload size (1 to 50)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  s              ", Style::default().fg(color_accent())),
            Span::styled(
                "Save reproducible benchmark results to JSON file",
                style_value(),
            ),
        ]),
        Line::from(Span::raw("")),
        // 7. DOCTOR & SYSTEM HEALTH
        Line::from(vec![Span::styled(
            "DOCTOR & SYSTEM HEALTH (Screen 7):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  ↑ / ↓          ", Style::default().fg(color_accent())),
            Span::styled(
                "Select diagnostic check in table to inspect remediation",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  r / Enter      ", Style::default().fg(color_accent())),
            Span::styled(
                "Trigger full preflight system health & connectivity audit",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Space          ", Style::default().fg(color_accent())),
            Span::styled("Open Action Menu for quick diagnostic jumps", style_value()),
        ]),
        Line::from(Span::raw("")),
        // 8. SETTINGS & PREFERENCES
        Line::from(vec![Span::styled(
            "SETTINGS & PREFERENCES (Screen 8 / ','):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  Tab / S-Tab    ", Style::default().fg(color_accent())),
            Span::styled(
                "Switch focus between Categories list and Settings pane",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  ↑ / ↓          ", Style::default().fg(color_accent())),
            Span::styled("Navigate categories or configuration items", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  ← / →          ", Style::default().fg(color_accent())),
            Span::styled(
                "Cycle options (themes, border styles, context sizes, margins)",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Space / Enter  ", Style::default().fg(color_accent())),
            Span::styled("Toggle boolean switches or advance option", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  s              ", Style::default().fg(color_accent())),
            Span::styled(
                "Save in-memory configuration to ~/.pocketbridge/config.json",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  r              ", Style::default().fg(color_accent())),
            Span::styled(
                "Revert uncommitted modifications to last saved configuration",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  d              ", Style::default().fg(color_accent())),
            Span::styled(
                "Restore clean factory default settings and theme",
                style_value(),
            ),
        ]),
        Line::from(Span::raw("")),
        // 9. DIAGNOSTICS & LOGS
        Line::from(vec![Span::styled(
            "DIAGNOSTICS & LOGS (Screen 9 / '0' / 'l'):",
            Style::default()
                .fg(color_success())
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(vec![
            Span::styled("  /              ", Style::default().fg(color_accent())),
            Span::styled("Focus log search filter input query", style_value()),
        ]),
        Line::from(vec![
            Span::styled("  f / F          ", Style::default().fg(color_accent())),
            Span::styled(
                "Toggle severity filter: All -> Info -> Warn -> Error",
                style_value(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  Esc            ", Style::default().fg(color_accent())),
            Span::styled(
                "Clear search filter and return to live log stream",
                style_value(),
            ),
        ]),
        Line::from(Span::raw("")),
        Line::from(Span::styled(
            "─".repeat(popup_area.width.saturating_sub(4) as usize),
            Style::default().fg(color_muted()),
        )),
        Line::from(Span::styled(
            "Press [↑/↓/PgUp/PgDn] to scroll  |  Press [Esc] or [?] to close",
            Style::default().fg(color_accent()),
        )),
    ];

    let total_lines = lines.len();
    let max_scroll = (total_lines as u16).saturating_sub(popup_area.height.saturating_sub(2));
    let scroll = app.help_scroll.min(max_scroll);

    let title = format!(
        " HELP & KEYBOARD REFERENCE [Line {}/{} — ↑/↓ Scroll, Esc/? Close] ",
        scroll + 1,
        total_lines
    );

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_focused())
        .style(Style::default().bg(color_bg()))
        .title(title);

    f.render_widget(
        Paragraph::new(lines).scroll((scroll, 0)).block(block),
        popup_area,
    );
}

pub fn render_action_palette(f: &mut Frame, app: &App, area: Rect) {
    let popup_area = if area.width < 90 {
        centered_rect(96, 75, area)
    } else {
        centered_rect(70, 60, area)
    };
    f.render_widget(Clear, popup_area);

    let query = app.action_palette_query.to_lowercase();
    let all_actions = App::actions_list();
    let filtered: Vec<&ActionItem> = all_actions
        .iter()
        .filter(|a| {
            if query.is_empty() {
                true
            } else {
                a.title.to_lowercase().contains(&query)
                    || a.description.to_lowercase().contains(&query)
            }
        })
        .collect();

    let mut lines = vec![
        Line::from(vec![
            Span::styled("Search Action: ", style_label()),
            Span::styled(
                format!("{}█", app.action_palette_query),
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            "─".repeat(popup_area.width.saturating_sub(4) as usize),
            Style::default().fg(color_muted()),
        )),
    ];

    if filtered.is_empty() {
        lines.push(Line::from(Span::styled(
            "No matching commands found.",
            Style::default().fg(color_muted()),
        )));
    } else {
        let max_visible = popup_area.height.saturating_sub(5) as usize;
        let sel = app
            .selected_action_index
            .min(filtered.len().saturating_sub(1));
        let scroll_offset = if max_visible > 0 && sel >= max_visible {
            sel.saturating_sub(max_visible.saturating_sub(1))
        } else {
            0
        };

        for (idx, action) in filtered
            .iter()
            .enumerate()
            .skip(scroll_offset)
            .take(max_visible)
        {
            let is_sel = idx == sel;
            let prefix = if is_sel { "▶ " } else { "  " };

            let title_style = if is_sel {
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD)
            } else {
                style_value()
            };

            let (title_width, shortcut_width) = if popup_area.width < 75 {
                (24, 7)
            } else {
                (28, 9)
            };

            lines.push(Line::from(vec![
                Span::styled(prefix, Style::default().fg(color_accent())),
                Span::styled(
                    format!("{:<width$} ", action.title, width = title_width),
                    title_style,
                ),
                Span::styled(
                    format!("[{:<width$}] ", action.shortcut, width = shortcut_width),
                    Style::default().fg(color_success()),
                ),
                Span::styled(action.description, Style::default().fg(color_muted())),
            ]));
        }
    }

    lines.push(Line::from(Span::raw("")));
    lines.push(Line::from(Span::styled(
        "Use [↑/↓] to navigate, [Enter] to run action, [Esc] to cancel.",
        Style::default().fg(color_muted()),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_focused())
        .style(Style::default().bg(color_bg()))
        .title(" COMMAND & ACTION PALETTE ");

    f.render_widget(Paragraph::new(lines).block(block), popup_area);
}

pub fn render_pair_worker_modal(f: &mut Frame, app: &App, area: Rect) {
    let popup_area = if area.width < 90 {
        centered_rect(94, 52, area)
    } else {
        centered_rect(64, 42, area)
    };
    f.render_widget(Clear, popup_area);

    if let super::app::ActiveModal::PairWorker {
        pairing_code,
        lan_endpoint,
        focused_field,
        error,
    } = &app.modal
    {
        let code_style = if *focused_field == 0 {
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            style_value()
        };
        let lan_style = if *focused_field == 1 {
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            style_value()
        };

        let code_cursor = if *focused_field == 0 { "█" } else { "" };
        let lan_cursor = if *focused_field == 1 { "█" } else { "" };
        let lan_display = if lan_endpoint.is_empty() && *focused_field != 1 {
            "<auto (AOA USB / mDNS)>".to_string()
        } else {
            format!("{}{}", lan_endpoint, lan_cursor)
        };

        let mut lines = vec![
            Line::from(Span::styled(
                "PAIR ANDROID WORKER (ZERO-ADB AUTHENTICATION)",
                Style::default()
                    .fg(color_success())
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Enter the 6-digit pairing code displayed in the PocketBridge Android app.",
                style_value(),
            )),
            Line::from(Span::raw("")),
            Line::from(vec![
                Span::styled(
                    if *focused_field == 0 { "▶ " } else { "  " },
                    Style::default().fg(color_accent()),
                ),
                Span::styled("6-Digit Pairing Code: ", style_label()),
                Span::styled(format!("[ {}{} ]", pairing_code, code_cursor), code_style),
            ]),
            Line::from(vec![
                Span::styled(
                    if *focused_field == 1 { "▶ " } else { "  " },
                    Style::default().fg(color_accent()),
                ),
                Span::styled("LAN IP:Port (opt):    ", style_label()),
                Span::styled(format!("[ {} ]", lan_display), lan_style),
            ]),
            Line::from(Span::raw("")),
        ];

        if let Some(err_msg) = error {
            lines.push(Line::from(vec![
                Span::styled(
                    "Error: ",
                    Style::default()
                        .fg(color_error())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(err_msg, Style::default().fg(color_error())),
            ]));
            lines.push(Line::from(Span::raw("")));
        }

        lines.push(Line::from(Span::styled(
            "[Tab/↑/↓] Switch Field   [Enter] Pair & Connect   [Esc] Cancel",
            Style::default().fg(color_muted()),
        )));

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(active_border_type())
            .border_style(style_border_focused())
            .style(Style::default().bg(color_bg()))
            .title(" WORKER PAIRING & AUTHENTICATION ");

        f.render_widget(Paragraph::new(lines).block(block), popup_area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_render_action_palette_tiny_canvas_no_overflow() {
        let _guard = THEME_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let app = App::new();
        // Test tiny heights (e.g. 1..=15) to verify no arithmetic underflow on saturating_sub
        for h in 1..=15 {
            let backend = TestBackend::new(50, h);
            let mut terminal = Terminal::new(backend).expect("Terminal init failed");
            let draw_res = terminal.draw(|f| render_action_palette(f, &app, f.area()));
            assert!(draw_res.is_ok(), "Failed at height {}", h);
        }
    }
}
