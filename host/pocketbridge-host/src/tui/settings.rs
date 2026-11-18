use super::app::{App, SettingsCategory, SettingsPane};
use super::theme::*;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let border_type = app.config.appearance.border_style.to_ratatui();

    // Split main area into Top Summary/Notification (3 lines), Main Split (Min 10), and Bottom Help (3 lines)
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Screen Header & Persistence Status
            Constraint::Min(12),   // Categories (Left) + Details/Controls (Right)
            Constraint::Length(3), // Screen Specific Quick Bar
        ])
        .split(area);

    // 1. Top Header & Persistence Status
    render_header_bar(f, app, chunks[0], border_type);

    // 2. Main 2-column layout
    let main_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(32), // Category selection pane
            Constraint::Min(40),    // Settings items & Live Preview pane
        ])
        .split(chunks[1]);

    render_categories_pane(f, app, main_cols[0], border_type);
    render_details_pane(f, app, main_cols[1], border_type);

    // 3. Bottom Quick Bar
    render_quick_bar(f, app, chunks[2], border_type);
}

fn render_header_bar(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
) {
    let (status_badge, status_color) = if app.has_unsaved_changes() {
        ("● UNSAVED CHANGES — Press [s] to Persist", color_warning())
    } else {
        (
            "✓ CONFIG PERSISTED (~/.pocketbridge/config.json)",
            color_success(),
        )
    };

    let title_line = Line::from(vec![
        Span::styled("SYSTEM PREFERENCES & WORKLOAD DEFAULTS", style_header()),
        Span::raw("    "),
        Span::styled(
            format!("[{status_badge}]"),
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(style_border_normal());

    f.render_widget(Paragraph::new(title_line).block(block), area);
}

fn render_categories_pane(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
) {
    let is_focused = app.settings_pane == SettingsPane::Categories;
    let border_style = if is_focused {
        style_border_focused()
    } else {
        style_border_normal()
    };

    let categories = SettingsCategory::all();
    let mut lines = Vec::new();

    for cat in categories.iter() {
        let is_selected = *cat == app.settings_category;
        let prefix = if is_selected { "▶ " } else { "  " };

        let style = if is_selected && is_focused {
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else if is_selected {
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            style_value()
        };

        lines.push(Line::from(vec![
            Span::styled(prefix, Style::default().fg(color_accent())),
            Span::styled(cat.title(), style),
        ]));
        lines.push(Line::from(Span::raw("")));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(if is_focused {
            " CATEGORIES [FOCUSED] "
        } else {
            " CATEGORIES "
        });

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_details_pane(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
) {
    let is_focused = app.settings_pane == SettingsPane::Settings;
    let border_style = if is_focused {
        style_border_focused()
    } else {
        style_border_normal()
    };

    let title = format!(
        " {} — {} ",
        app.settings_category.title(),
        if is_focused { "[FOCUSED]" } else { "" }
    );

    match app.settings_category {
        SettingsCategory::Appearance => {
            render_appearance_settings(f, app, area, border_type, border_style, &title)
        }
        SettingsCategory::Connectivity => {
            render_connectivity_settings(f, app, area, border_type, border_style, &title)
        }
        SettingsCategory::Inference => {
            render_inference_settings(f, app, area, border_type, border_style, &title)
        }
        SettingsCategory::Scheduler => {
            render_scheduler_settings(f, app, area, border_type, border_style, &title)
        }
        SettingsCategory::Logging => {
            render_logging_settings(f, app, area, border_type, border_style, &title)
        }
        SettingsCategory::Reset => {
            render_reset_settings(f, app, area, border_type, border_style, &title)
        }
    }
}

fn render_item_row(
    label: &str,
    value: &str,
    description: &str,
    is_selected: bool,
    is_pane_focused: bool,
) -> Vec<Line<'static>> {
    let pointer = if is_selected { "▶ " } else { "  " };
    let val_style = if is_selected && is_pane_focused {
        Style::default()
            .fg(color_accent())
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else if is_selected {
        Style::default()
            .fg(color_accent())
            .add_modifier(Modifier::BOLD)
    } else {
        style_value()
    };

    vec![
        Line::from(vec![
            Span::styled(pointer, Style::default().fg(color_accent())),
            Span::styled(format!("{:<28}: ", label), style_label()),
            Span::styled(format!("[ {value} ]"), val_style),
        ]),
        Line::from(vec![
            Span::raw("     "),
            Span::styled(description.to_string(), Style::default().fg(color_muted())),
        ]),
        Line::from(Span::raw("")),
    ]
}

fn render_appearance_settings(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
    border_style: Style,
    title: &str,
) {
    let is_focused = app.settings_pane == SettingsPane::Settings;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8), // Appearance Controls
            Constraint::Min(8),    // Live Palette Preview
        ])
        .split(area);

    let mut lines = Vec::new();
    lines.extend(render_item_row(
        "Theme Preset",
        app.config.appearance.theme.name(),
        app.config.appearance.theme.description(),
        app.settings_item_index == 0,
        is_focused,
    ));
    lines.extend(render_item_row(
        "Border Style",
        app.config.appearance.border_style.label(),
        "Controls corner rounding and border stroke weight across all panels",
        app.settings_item_index == 1,
        is_focused,
    ));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), chunks[0]);

    // Live Palette Preview
    render_palette_preview(f, app, chunks[1], border_type);
}

fn render_palette_preview(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
) {
    let t = &app.theme;

    let lines = vec![
        Line::from(vec![
            Span::styled("LIVE THEME PALETTE PREVIEW: ", style_label()),
            Span::styled(
                format!("{} (Active)", t.name),
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::raw("")),
        Line::from(vec![
            Span::styled("Color Swatches: ", style_label()),
            Span::styled(" ██ ", Style::default().fg(t.accent)),
            Span::styled("Accent  ", style_value()),
            Span::styled(" ██ ", Style::default().fg(t.foreground)),
            Span::styled("Foreground  ", style_value()),
            Span::styled(" ██ ", Style::default().fg(t.secondary)),
            Span::styled("Secondary  ", style_value()),
            Span::styled(" ██ ", Style::default().fg(t.muted)),
            Span::styled("Muted  ", style_value()),
            Span::styled(" ██ ", Style::default().fg(t.border_focused)),
            Span::styled("Border Focused", style_value()),
        ]),
        Line::from(vec![
            Span::styled("Status Colors:  ", style_label()),
            Span::styled(" ██ ", Style::default().fg(t.success)),
            Span::styled("Success  ", style_value()),
            Span::styled(" ██ ", Style::default().fg(t.warning)),
            Span::styled("Warning  ", style_value()),
            Span::styled(" ██ ", Style::default().fg(t.error)),
            Span::styled("Error  ", style_value()),
            Span::styled(" ██ ", Style::default().fg(t.info)),
            Span::styled("Info / Auxiliary", style_value()),
        ]),
        Line::from(Span::raw("")),
        Line::from(vec![
            Span::styled("Sample Badges:  ", style_label()),
            t.badge_ok("ONLINE"),
            Span::raw("  "),
            t.badge_warn("OFFLOAD MARGINAL"),
            Span::raw("  "),
            t.badge_err("LINK DISCONNECTED"),
            Span::raw("  "),
            t.badge_accent("HYBRID CO-PROC"),
        ]),
        Line::from(Span::raw("")),
        Line::from(vec![
            Span::styled("Sample Metric:  ", style_label()),
            t.render_mini_bar(0.72, 20),
            Span::styled("  72% Compute Load (Nominal)", style_value()),
        ]),
    ];

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(style_border_normal())
        .title(" PALETTE & COMPONENT INSPECTOR ");

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_connectivity_settings(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
    border_style: Style,
    title: &str,
) {
    let is_focused = app.settings_pane == SettingsPane::Settings;
    let mut lines = Vec::new();

    lines.extend(render_item_row(
        "ADB Daemon Port",
        &app.config.connectivity.adb_port.to_string(),
        "Port for Android Debug Bridge server (default: 5037)",
        app.settings_item_index == 0,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Worker RPC Port",
        &app.config.connectivity.rpc_port.to_string(),
        "TCP Port forwarded to phone companion agent (default: 24145)",
        app.settings_item_index == 1,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Auto-Reconnect Worker",
        if app.config.connectivity.auto_reconnect {
            "ENABLED"
        } else {
            "DISABLED"
        },
        "Automatically probe and re-establish USB link upon cable re-insertion",
        app.settings_item_index == 2,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Heartbeat Ping Interval",
        &format!("{}s", app.config.connectivity.ping_interval_secs),
        "Frequency of RTT telemetry pings sent to mobile co-processor",
        app.settings_item_index == 3,
        is_focused,
    ));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_inference_settings(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
    border_style: Style,
    title: &str,
) {
    let is_focused = app.settings_pane == SettingsPane::Settings;
    let mut lines = Vec::new();

    lines.extend(render_item_row(
        "Default Models Directory",
        &app.config.inference.default_models_dir,
        "Base search directory when resolving GGUF weights and tokenizer assets",
        app.settings_item_index == 0,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Default Context Size",
        &format!("{} tokens", app.config.inference.default_context_size),
        "Initial sequence context buffer allocated for distributed inference runs",
        app.settings_item_index == 1,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Safety RAM Headroom Margin",
        &format!("{} MiB", app.config.inference.safety_margin_ram_mb),
        "Reserved memory headroom on phone before offloading transformer layers",
        app.settings_item_index == 2,
        is_focused,
    ));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_scheduler_settings(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
    border_style: Style,
    title: &str,
) {
    let is_focused = app.settings_pane == SettingsPane::Settings;
    let mut lines = Vec::new();

    lines.extend(render_item_row(
        "Battery Cutoff Threshold",
        &format!("{}%", app.config.scheduler.battery_cutoff_pct),
        "Offload rejected if phone battery drops below this level (unless charging)",
        app.settings_item_index == 0,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Reject Severe Thermal",
        if app.config.scheduler.reject_severe_thermal {
            "ENABLED"
        } else {
            "DISABLED"
        },
        "Halt mobile offload if worker reports Severe or Critical thermal throttling",
        app.settings_item_index == 1,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Minimum Speedup Margin",
        &format!("{:.2}x", app.config.scheduler.speedup_margin),
        "Offload only approved if predicted distributed speedup exceeds local execution by margin",
        app.settings_item_index == 2,
        is_focused,
    ));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_logging_settings(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
    border_style: Style,
    title: &str,
) {
    let is_focused = app.settings_pane == SettingsPane::Settings;
    let mut lines = Vec::new();

    lines.extend(render_item_row(
        "Default Diagnostic Level",
        &app.config.logging.default_log_level,
        "Minimum severity logged to the diagnostic ring buffer (Info, Warn, Error, Debug)",
        app.settings_item_index == 0,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Persistent Event Logging",
        if app.config.logging.log_persistence {
            "ENABLED"
        } else {
            "DISABLED"
        },
        "Persist execution traces and benchmark summaries to ~/.pocketbridge/logs/",
        app.settings_item_index == 1,
        is_focused,
    ));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_reset_settings(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
    border_style: Style,
    title: &str,
) {
    let is_focused = app.settings_pane == SettingsPane::Settings;
    let mut lines = Vec::new();

    lines.extend(render_item_row(
        "Restore Factory Defaults",
        "EXECUTE [d]",
        "Reset all preferences, themes, and policies to clean default installation state",
        app.settings_item_index == 0,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Revert Unsaved Changes",
        "EXECUTE [r]",
        "Discard any uncommitted adjustments and reload last saved config from disk",
        app.settings_item_index == 1,
        is_focused,
    ));

    lines.extend(render_item_row(
        "Save Configuration Now",
        "EXECUTE [s]",
        "Immediately write current in-memory preferences to ~/.pocketbridge/config.json",
        app.settings_item_index == 2,
        is_focused,
    ));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(border_style)
        .title(title);

    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_quick_bar(
    f: &mut Frame,
    app: &App,
    area: Rect,
    border_type: ratatui::widgets::BorderType,
) {
    let guide = if app.settings_pane == SettingsPane::Settings {
        Line::from(vec![
            Span::styled(
                "[Esc/BS] ",
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Back to Categories   ", style_value()),
            Span::styled("[↑/↓] ", style_label()),
            Span::styled("Select Item   ", style_value()),
            Span::styled("[←/→] ", style_label()),
            Span::styled("Adjust Value   ", style_value()),
            Span::styled("[Space/Enter] ", style_label()),
            Span::styled("Toggle/Select   ", style_value()),
            Span::styled("[s] ", Style::default().fg(color_success())),
            Span::styled("Save Config   ", style_value()),
            Span::styled("[r] ", Style::default().fg(color_warning())),
            Span::styled("Revert   ", style_value()),
            Span::styled("[d] ", Style::default().fg(color_error())),
            Span::styled("Defaults", style_value()),
        ])
    } else {
        Line::from(vec![
            Span::styled("[↑/↓] ", style_label()),
            Span::styled("Choose Category   ", style_value()),
            Span::styled(
                "[Enter/Tab/→] ",
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Configure Category   ", style_value()),
            Span::styled("[s] ", Style::default().fg(color_success())),
            Span::styled("Save Config   ", style_value()),
            Span::styled("[r] ", Style::default().fg(color_warning())),
            Span::styled("Revert   ", style_value()),
            Span::styled("[d] ", Style::default().fg(color_error())),
            Span::styled("Defaults   ", style_value()),
            Span::styled("[1-8] ", style_label()),
            Span::styled("Switch Tab", style_value()),
        ])
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(style_border_normal());

    f.render_widget(Paragraph::new(guide).block(block), area);
}
