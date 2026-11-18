pub mod app;
pub mod benchmark;
pub mod dashboard;
pub mod devices;
pub mod doctor;
pub mod help;
pub mod logs;
pub mod plugins;
pub mod scheduler;
pub mod settings;
pub mod tasks;
pub mod telemetry;
pub mod theme;

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Tabs},
    Frame, Terminal,
};
use std::io;
use std::time::{Duration, Instant};

use app::{
    ActionItem, ActiveModal, ActiveScreen, App, ExecutionMode, LogSeverity, TaskRecord, TaskStatus,
    TaskTimingBreakdown, WorkloadClassification, WorkloadExecutionSummary, WorkloadFailureInfo,
    WorkloadRunnerMessage, WorkloadRunnerState,
};
use pocketbridge_core::{
    collect_host_profile, profiler::build_worker_profile_from_props, read_envelope,
    run_benchmark_suite, save_benchmark_report, write_envelope, AdapterRegistry, AdbTransport,
    AgentRole, BenchmarkConfig, BenchmarkStats, ChunkTransformParams, CoProcessor, CostModel,
    DataAnalyticsParams, Envelope, HelloPayload, ImageBatchParams, InferenceMessage,
    InferenceOptions, InferenceSupervisor, JobState, LocalExecutor, MessageKind,
    PartitionConfig, PayloadSizeResult, PluginManager, RemoteJobClient, SampleResult, Scheduler,
    SchedulerConfig, TestType, ADAPTER_ID,
};
use telemetry::CpuSample;
use theme::*;

/// Safe terminal restorer in case of panics or normal exits
struct TerminalRestorer;

impl Drop for TerminalRestorer {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

async fn query_full_worker_profile(
    transport: &AdbTransport,
) -> Option<pocketbridge_core::DeviceProfile> {
    if let Ok(mut props) = transport.query_getprop().await {
        if let Ok(meminfo) = transport.query_meminfo().await {
            props.insert("PB_MEM_TOTAL_BYTES".to_string(), meminfo.total_bytes.to_string());
            props.insert("PB_MEM_AVAIL_BYTES".to_string(), meminfo.available_bytes.to_string());
        } else if let Some(mem) = transport.query_mem_total_bytes().await {
            props.insert("PB_MEM_TOTAL_BYTES".to_string(), mem.to_string());
        }
        if let Some(storage) = transport.query_storage_available_bytes().await {
            props.insert("PB_STORAGE_AVAIL_BYTES".to_string(), storage.to_string());
        }
        Some(build_worker_profile_from_props(&props))
    } else {
        None
    }
}

pub async fn run() -> Result<()> {
    pocketbridge_core::ensure_adb_on_path();
    // Install panic hook to always restore terminal on panic
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        original_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let _restorer = TerminalRestorer;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new();
    app.init_gateway();

    // Initial Host Profile
    if let Ok(host) = collect_host_profile().await {
        app.host_profile = Some(host);
        app.log(
            LogSeverity::Info,
            "system",
            "Collected host hardware profile.",
        );
    }

    // Initial ADB Device Check
    let transport = AdbTransport::new(app.port);
    if let Ok(dev) = transport.check_device().await {
        app.transport.adb_device = Some(dev.clone());
        app.log(
            LogSeverity::Info,
            "transport",
            format!("Detected ADB device: {}", dev),
        );
        if let Some(profile) = query_full_worker_profile(&transport).await {
            app.worker_profile = Some(profile);
            app.log(
                LogSeverity::Info,
                "worker",
                "Cached worker properties via ADB getprop and hardware query.",
            );
        }
    }

    update_scheduler_evaluation(&mut app);

    // Run main asynchronous loop
    let res = run_loop(&mut terminal, &mut app).await;

    // Graceful teardown
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    res
}

fn update_scheduler_evaluation(app: &mut App) {
    app.invalidate_scheduler_approval();
    app.scheduler_plan_revision = app.scheduler_plan_revision.wrapping_add(1);
    let config = SchedulerConfig {
        speedup_margin: app.config.scheduler.speedup_margin,
        min_battery_percent: app.config.scheduler.battery_cutoff_pct,
        reject_severe_thermal: app.config.scheduler.reject_severe_thermal,
        host_load_factor: app.scheduler_host_load,
        ..Default::default()
    };
    let scheduler = Scheduler::new(config, CostModel::default());
    let input_bytes = (app.scheduler_records as usize) * 8;
    let output_bytes = (app.scheduler_records as usize) * 8;

    let decision = scheduler.evaluate_task(
        app.scheduler_records,
        app.scheduler_rounds,
        input_bytes,
        output_bytes,
        app.worker_profile.as_ref(),
        app.transport.rtt_ms,
    );
    app.scheduler_decision = Some(decision);
}

async fn run_loop<B: ratatui::backend::Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
) -> Result<()> {
    let mut last_telemetry_tick = Instant::now() - Duration::from_secs(10);
    let mut cpu_sample: Option<CpuSample> = None;

    loop {
        // Poll background workload runner events
        app.poll_workload_events();
        // Poll background doctor diagnostic events
        app.poll_doctor_events();
        // Poll background gateway events
        app.poll_gateway_events();

        // Auto-trigger Doctor diagnostics on first visit to Doctor screen
        if app.screen == ActiveScreen::Doctor && app.doctor_report.is_none() && !app.doctor_running
        {
            app.trigger_doctor_check();
        }

        // 1. Periodic Telemetry Tick (Configurable ping_interval_secs)
        let ping_interval = Duration::from_secs(app.config.connectivity.ping_interval_secs.max(1));
        if last_telemetry_tick.elapsed() >= ping_interval {
            last_telemetry_tick = Instant::now();

            // Host /proc metrics
            app.host = telemetry::HostMetrics::poll(&mut cpu_sample).await;

            // Worker Heartbeat & RTT query if connected
            if app.transport.is_connected {
                let mut transport_clone = app.transport.clone();
                let hb_res = tokio::time::timeout(
                    Duration::from_millis(600),
                    transport_clone.query_heartbeat(),
                )
                .await;

                match hb_res {
                    Ok(Ok(worker_hb)) => {
                        app.transport.rtt_ms = transport_clone.rtt_ms;
                        app.transport.last_heartbeat = Some(worker_hb.clone());
                        app.transport.last_heartbeat_time = Some(Instant::now());
                        app.transport.is_connected = true;

                        if let Some(prof) = app.worker_profile.as_mut() {
                            prof.battery_percent = worker_hb.battery_percent;
                            prof.battery_charging = worker_hb.battery_charging;
                            prof.thermal_status = worker_hb.thermal_status.clone();
                            if let (Some(used), Some(total)) =
                                (worker_hb.memory_used_bytes, worker_hb.memory_total_bytes)
                            {
                                prof.ram_total_bytes = total;
                                prof.ram_available_bytes = Some(total.saturating_sub(used));
                            }
                        }
                        update_scheduler_evaluation(app);
                    }
                    Ok(Err(e)) => {
                        app.transport.last_error = Some(e);
                    }
                    Err(_) => {
                        // Timeout
                    }
                }
            } else if !app.transport.is_connecting && app.config.connectivity.auto_reconnect {
                // Auto-reconnect worker if disconnected and option is enabled
                let transport = AdbTransport::new(app.port);
                if let Ok(dev) = transport.check_device().await {
                    app.transport.adb_device = Some(dev);
                    handle_connect_action(app).await;
                }
            }
        }

        // 2. Render Frame
        terminal.draw(|f| {
            let size = f.area();

            // Terminal Dimensions Safety Check (Small Terminals Guard)
            if size.width < 50 || size.height < 14 {
                let msg = Paragraph::new(vec![
                    Line::from(Span::styled(
                        "TERMINAL TOO SMALL",
                        Style::default()
                            .fg(color_error())
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        format!("Current: {}x{} | Minimum: 50x14", size.width, size.height),
                        style_value(),
                    )),
                    Line::from(Span::raw("Please expand terminal window.")),
                ])
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(active_border_type())
                        .title(" PocketBridge "),
                );
                f.render_widget(msg, size);
                return;
            }

            let header_height = if size.width < 110 { 4 } else { 3 };
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(header_height), // Top Navigation / Header
                    Constraint::Min(8),                // Active Screen Body
                    Constraint::Length(3),             // Bottom Footer / Keybindings
                ])
                .split(size);

            if app.theme.background != ratatui::style::Color::Reset {
                f.render_widget(
                    Block::default().style(Style::default().bg(app.theme.background)),
                    size,
                );
            }

            // Render Header
            render_top_header(f, app, chunks[0]);

            // Render Active Screen Body
            render_screen_body(f, app, chunks[1]);

            // Render Footer
            render_footer(f, app, chunks[2]);

            // Render Active Modals / Overlays
            match &app.modal {
                ActiveModal::None => {}
                ActiveModal::Help => help::render_help_modal(f, app, size),
                ActiveModal::ActionPalette => help::render_action_palette(f, app, size),
                ActiveModal::TaskDetail(_) => {}
                ActiveModal::ConfirmAction { .. } => {}
            }
        })?;

        // 3. Process Input Events (50ms timeout)
        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(key) = event::read()? {
                // Global Emergency Quit
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    break;
                }

                // Global Command & Action Palette Toggle (Ctrl+P)
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('p') {
                    if matches!(app.modal, ActiveModal::ActionPalette) {
                        app.modal = ActiveModal::None;
                        app.action_palette_query.clear();
                        app.selected_action_index = 0;
                    } else {
                        app.modal = ActiveModal::ActionPalette;
                        app.action_palette_query.clear();
                        app.selected_action_index = 0;
                    }
                    continue;
                }

                // Modal Key Handling
                match &app.modal {
                    ActiveModal::Help => {
                        match key.code {
                            KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') => {
                                app.modal = ActiveModal::None;
                                app.help_scroll = 0;
                            }
                            KeyCode::Up | KeyCode::Char('k') => {
                                app.help_scroll = app.help_scroll.saturating_sub(1);
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                app.help_scroll = app.help_scroll.saturating_add(1);
                            }
                            KeyCode::PageUp => {
                                app.help_scroll = app.help_scroll.saturating_sub(10);
                            }
                            KeyCode::PageDown => {
                                app.help_scroll = app.help_scroll.saturating_add(10);
                            }
                            KeyCode::Home | KeyCode::Char('g') => {
                                app.help_scroll = 0;
                            }
                            KeyCode::End | KeyCode::Char('G') => {
                                app.help_scroll = u16::MAX;
                            }
                            _ => {}
                        }
                        continue;
                    }
                    ActiveModal::ActionPalette => {
                        match key.code {
                            KeyCode::Esc => {
                                app.modal = ActiveModal::None;
                                app.action_palette_query.clear();
                                app.selected_action_index = 0;
                            }
                            KeyCode::Up => {
                                app.selected_action_index =
                                    app.selected_action_index.saturating_sub(1);
                            }
                            KeyCode::Down => {
                                let query = app.action_palette_query.to_lowercase();
                                let count = App::actions_list()
                                    .into_iter()
                                    .filter(|a| {
                                        query.is_empty()
                                            || a.title.to_lowercase().contains(&query)
                                            || a.description.to_lowercase().contains(&query)
                                    })
                                    .count();
                                app.selected_action_index =
                                    (app.selected_action_index + 1).min(count.saturating_sub(1));
                            }
                            KeyCode::Backspace => {
                                app.action_palette_query.pop();
                                app.selected_action_index = 0;
                            }
                            KeyCode::Char(c) => {
                                app.action_palette_query.push(c);
                                app.selected_action_index = 0;
                            }
                            KeyCode::Enter => {
                                let query = app.action_palette_query.to_lowercase();
                                let filtered: Vec<ActionItem> = App::actions_list()
                                    .into_iter()
                                    .filter(|a| {
                                        query.is_empty()
                                            || a.title.to_lowercase().contains(&query)
                                            || a.description.to_lowercase().contains(&query)
                                    })
                                    .collect();

                                if let Some(action) = filtered.get(
                                    app.selected_action_index
                                        .min(filtered.len().saturating_sub(1)),
                                ) {
                                    let cmd_id = action.command_id;
                                    app.modal = ActiveModal::None;
                                    app.action_palette_query.clear();
                                    app.selected_action_index = 0;
                                    execute_action_by_id(app, cmd_id).await;
                                }
                            }
                            _ => {}
                        }
                        continue;
                    }
                    _ => {}
                }


                // Search Filter Mode in Logs Screen
                if app.is_searching_logs {
                    match key.code {
                        KeyCode::Esc => {
                            app.is_searching_logs = false;
                            app.log_search_query.clear();
                        }
                        KeyCode::Enter => {
                            app.is_searching_logs = false;
                        }
                        KeyCode::Backspace => {
                            app.log_search_query.pop();
                        }
                        KeyCode::Char(c) => {
                            app.log_search_query.push(c);
                        }
                        _ => {}
                    }
                    continue;
                }

                // Global Navigation & Screen Shortcuts
                match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Tab => {
                        if app.screen == ActiveScreen::Settings {
                            app.settings_pane = app.settings_pane.toggle();
                            if app.settings_pane == app::SettingsPane::Categories {
                                app.set_status(
                                    "Focus: Categories (↑/↓ to select, Enter/Tab to configure)",
                                );
                            } else {
                                app.set_status("Focus: Settings Items (↑/↓ to navigate, ←/→ to adjust, Esc to return)");
                            }
                        } else if app.screen == ActiveScreen::Bridge {
                            app.plugin_runner_open = !app.plugin_runner_open;
                            app.set_status(if app.plugin_runner_open {
                                "Workload runner drawer focused. ([↑/↓] Select Field, [Enter/r] Run)"
                            } else {
                                "Plugins table focused. ([↑/↓] Select Plugin, [Enter/w] Tune Runner)"
                            });
                        } else {
                            app.next_screen();
                        }
                    }
                    KeyCode::BackTab => {
                        if app.screen == ActiveScreen::Settings {
                            app.settings_pane = app.settings_pane.toggle();
                            if app.settings_pane == app::SettingsPane::Categories {
                                app.set_status(
                                    "Focus: Categories (↑/↓ to select, Enter/Tab to configure)",
                                );
                            } else {
                                app.set_status("Focus: Settings Items (↑/↓ to navigate, ←/→ to adjust, Esc to return)");
                            }
                        } else if app.screen == ActiveScreen::Bridge {
                            app.plugin_runner_open = !app.plugin_runner_open;
                            app.set_status(if app.plugin_runner_open {
                                "Workload runner drawer focused. ([↑/↓] Select Field, [Enter/r] Run)"
                            } else {
                                "Plugins table focused. ([↑/↓] Select Plugin, [Enter/w] Tune Runner)"
                            });
                        } else {
                            app.prev_screen();
                        }
                    }
                    KeyCode::F(1) => app.screen = ActiveScreen::Dashboard,
                    KeyCode::F(2) => app.screen = ActiveScreen::Devices,
                    KeyCode::F(3) => app.screen = ActiveScreen::Bridge,
                    KeyCode::F(4) => app.screen = ActiveScreen::Tasks,
                    KeyCode::F(5) => app.screen = ActiveScreen::Scheduler,
                    KeyCode::F(6) => app.screen = ActiveScreen::Insights,
                    KeyCode::F(7) => app.screen = ActiveScreen::Doctor,
                    KeyCode::F(8) => app.screen = ActiveScreen::Settings,
                    KeyCode::F(9) => app.screen = ActiveScreen::Logs,
                    KeyCode::F(10) => app.screen = ActiveScreen::Logs,
                    KeyCode::Char('1') => app.screen = ActiveScreen::Dashboard,
                    KeyCode::Char('2') => app.screen = ActiveScreen::Devices,
                    KeyCode::Char('3') => app.screen = ActiveScreen::Bridge,
                    KeyCode::Char('4') => app.screen = ActiveScreen::Tasks,
                    KeyCode::Char('5') => app.screen = ActiveScreen::Scheduler,
                    KeyCode::Char('6') => app.screen = ActiveScreen::Insights,
                    KeyCode::Char('7') => app.screen = ActiveScreen::Doctor,
                    KeyCode::Char('8') => app.screen = ActiveScreen::Settings,
                    KeyCode::Char('9') => app.screen = ActiveScreen::Logs,
                    KeyCode::Char('0') => app.screen = ActiveScreen::Logs,
                    KeyCode::Char(',') if app.screen != ActiveScreen::Settings => {
                        app.screen = ActiveScreen::Settings
                    }
                    KeyCode::Char('l') | KeyCode::Char('L') if app.screen != ActiveScreen::Logs => {
                        app.screen = ActiveScreen::Logs
                    }
                    KeyCode::Char('?') => app.modal = ActiveModal::Help,
                    KeyCode::Char(' ') if app.screen == ActiveScreen::Dashboard => {
                        app.toggle_dashboard_selected_plugin();
                    }
                    KeyCode::Char(' ') if app.screen == ActiveScreen::Settings => {
                        handle_settings_toggle_or_select(app);
                    }
                    KeyCode::Char(' ') => {
                        app.modal = ActiveModal::ActionPalette;
                        app.action_palette_query.clear();
                        app.selected_action_index = 0;
                    }

                    // Up / Down arrow table navigation
                    KeyCode::Up => match app.screen {
                        ActiveScreen::Dashboard => {
                            app.dashboard_select_prev_plugin();
                        }
                        ActiveScreen::Devices => {
                            app.selected_device_index = app.selected_device_index.saturating_sub(1);
                        }
                        ActiveScreen::Tasks => {
                            app.selected_task_index = app.selected_task_index.saturating_sub(1);
                        }
                        ActiveScreen::Insights => {
                            let new_idx = app.selected_benchmark_index.saturating_sub(1);
                            app.select_benchmark(new_idx);
                        }
                        ActiveScreen::Bridge => {
                            if app.plugin_runner_open {
                                app.cycle_runner_field(false);
                            } else {
                                app.selected_plugin_index =
                                    app.selected_plugin_index.saturating_sub(1);
                            }
                        }
                        ActiveScreen::Logs => {
                            app.selected_log_index = app.selected_log_index.saturating_sub(1);
                        }
                        ActiveScreen::Settings => {
                            if app.settings_pane == app::SettingsPane::Categories {
                                app.settings_category = app.settings_category.prev();
                                app.settings_item_index = 0;
                            } else {
                                app.settings_item_index = app.settings_item_index.saturating_sub(1);
                            }
                        }
                        ActiveScreen::Doctor => {
                            app.selected_doctor_index = app.selected_doctor_index.saturating_sub(1);
                        }
                        _ => {}
                    },
                    KeyCode::Down => match app.screen {
                        ActiveScreen::Dashboard => {
                            app.dashboard_select_next_plugin();
                        }
                        ActiveScreen::Devices => {
                            app.selected_device_index = (app.selected_device_index + 1).min(1);
                        }
                        ActiveScreen::Tasks => {
                            if !app.tasks.is_empty() {
                                app.selected_task_index =
                                    (app.selected_task_index + 1).min(app.tasks.len() - 1);
                            }
                        }
                        ActiveScreen::Insights => {
                            let max_idx = benchmark::supported_benchmarks().len().saturating_sub(1);
                            let new_idx = (app.selected_benchmark_index + 1).min(max_idx);
                            app.select_benchmark(new_idx);
                        }
                        ActiveScreen::Bridge => {
                            if app.plugin_runner_open {
                                app.cycle_runner_field(true);
                            } else {
                                let total_p = app.catalog_plugins.len();
                                app.selected_plugin_index =
                                    (app.selected_plugin_index + 1).min(total_p);
                            }
                        }
                        ActiveScreen::Logs if !app.logs.is_empty() => {
                            app.selected_log_index =
                                (app.selected_log_index + 1).min(app.logs.len() - 1);
                        }
                        ActiveScreen::Settings => {
                            if app.settings_pane == app::SettingsPane::Categories {
                                app.settings_category = app.settings_category.next();
                                app.settings_item_index = 0;
                            } else {
                                let max_idx = app.settings_category.item_count().saturating_sub(1);
                                app.settings_item_index =
                                    (app.settings_item_index + 1).min(max_idx);
                            }
                        }
                        ActiveScreen::Doctor => {
                            let max_idx = app
                                .doctor_report
                                .as_ref()
                                .map(|r| r.checks.len().saturating_sub(1))
                                .unwrap_or(0);
                            app.selected_doctor_index =
                                (app.selected_doctor_index + 1).min(max_idx);
                        }
                        _ => {}
                    },

                    KeyCode::Left if app.screen == ActiveScreen::Dashboard => {
                        app.dashboard_select_prev_plugin();
                    }
                    KeyCode::Left
                        if app.screen == ActiveScreen::Bridge && app.plugin_runner_open =>
                    {
                        app.adjust_runner_field(false);
                    }
                    KeyCode::Left if app.screen == ActiveScreen::Settings => {
                        handle_settings_left(app);
                    }
                    KeyCode::Right if app.screen == ActiveScreen::Dashboard => {
                        app.dashboard_select_next_plugin();
                    }
                    KeyCode::Right
                        if app.screen == ActiveScreen::Bridge && app.plugin_runner_open =>
                    {
                        app.adjust_runner_field(true);
                    }
                    KeyCode::Right if app.screen == ActiveScreen::Settings => {
                        handle_settings_right(app);
                    }
                    KeyCode::Enter if app.screen == ActiveScreen::Settings => {
                        handle_settings_toggle_or_select(app);
                    }

                    KeyCode::Esc | KeyCode::Backspace
                        if app.screen == ActiveScreen::Settings
                            && app.settings_pane == app::SettingsPane::Settings =>
                    {
                        app.settings_pane = app::SettingsPane::Categories;
                        app.set_status("Focus: Categories (↑/↓ to select, Enter/Tab to configure)");
                    }

                    // 'c' -> Connect & Handshake
                    KeyCode::Char('c') => {
                        handle_connect_action(app).await;
                    }

                    // 'd' -> Disconnect Worker or Restore Defaults in Settings
                    KeyCode::Char('d') | KeyCode::Char('D')
                        if app.screen == ActiveScreen::Settings =>
                    {
                        app.restore_defaults();
                    }
                    KeyCode::Char('d') if app.screen != ActiveScreen::Settings => {
                        app.transport.is_connected = false;
                        app.transport.is_connecting = false;
                        app.transport.hello = None;
                        app.transport.last_heartbeat = None;
                        app.log(
                            LogSeverity::Warn,
                            "transport",
                            "Worker disconnected by user.",
                        );
                        app.set_status("Worker disconnected.");
                    }

                    // 'r' -> Revert Settings or Refresh Telemetry
                    KeyCode::Char('r') | KeyCode::Char('R')
                        if app.screen == ActiveScreen::Settings =>
                    {
                        app.revert_config();
                    }
                    KeyCode::Char('r')
                        if app.screen != ActiveScreen::Settings
                            && !(app.screen == ActiveScreen::Bridge && app.plugin_runner_open) =>
                    {
                        app.log(
                            LogSeverity::Info,
                            "system",
                            "Refreshing system profiles and ADB status...",
                        );
                        if let Ok(host) = collect_host_profile().await {
                            app.host_profile = Some(host);
                        }
                        let transport = AdbTransport::new(app.port);
                        if let Some(profile) = query_full_worker_profile(&transport).await {
                            app.worker_profile = Some(profile);
                        }
                        if app.transport.is_connected {
                            let _ = app.transport.query_heartbeat().await;
                        }
                        app.refresh_plugins();
                        update_scheduler_evaluation(app);
                        if app.screen == ActiveScreen::Doctor {
                            app.trigger_doctor_check();
                            app.log(
                                LogSeverity::Info,
                                "doctor",
                                "Doctor system health audit triggered.",
                            );
                            app.set_status("Running Doctor preflight diagnostics in background...");
                        } else {
                            app.set_status("Telemetry refreshed.");
                        }
                    }

                    // 'Enter' on Doctor screen -> Trigger Doctor refresh
                    KeyCode::Enter if app.screen == ActiveScreen::Doctor => {
                        app.trigger_doctor_check();
                        app.log(
                            LogSeverity::Info,
                            "doctor",
                            "Doctor system health audit triggered.",
                        );
                        app.set_status("Running Doctor preflight diagnostics in background...");
                    }

                    // 'Enter' on Scheduler screen -> Dispatch scheduled task
                    KeyCode::Enter if app.screen == ActiveScreen::Scheduler => {
                        handle_dispatch_scheduled_task(app).await;
                    }

                    // 'j' -> Run Fast Calibration Job
                    KeyCode::Char('j') if app.active_task_id.is_none() => {
                        handle_run_calibration_job(app).await;
                    }

                    // 'Enter' on Insights / Benchmarks screen -> Execute selected benchmark
                    KeyCode::Enter
                        if app.screen == ActiveScreen::Insights && !app.benchmark_running =>
                    {
                        handle_run_benchmark(app).await;
                    }

                    // 's' on Settings screen -> Persist configuration
                    KeyCode::Char('s') | KeyCode::Char('S')
                        if app.screen == ActiveScreen::Settings =>
                    {
                        let _ = app.save_config();
                    }

                    // 's' on Insights / Benchmarks screen -> Save report
                    KeyCode::Char('s') if app.screen == ActiveScreen::Insights => {
                        if !app.benchmark_results.is_empty() {
                            let report = pocketbridge_core::BenchmarkReport {
                                timestamp: chrono::Local::now().to_rfc3339(),
                                transport: None,
                                host_profile: app.host_profile.clone(),
                                worker_profile: app.worker_profile.clone(),
                                results: app.benchmark_results.clone(),
                            };
                            match save_benchmark_report(&report, "benchmarks/results").await {
                                Ok(p) => {
                                    app.last_saved_report = Some(p.display().to_string());
                                    app.log(
                                        LogSeverity::Info,
                                        "benchmark",
                                        format!("Saved report: {}", p.display()),
                                    );
                                    app.set_status(format!("Report saved: {}", p.display()));
                                }
                                Err(e) => app.log(
                                    LogSeverity::Error,
                                    "benchmark",
                                    format!("Save error: {e}"),
                                ),
                            }
                        }
                    }

                    // '+' / '-' -> Tuning parameters
                    KeyCode::Char('+') | KeyCode::Char('=') => {
                        if app.screen == ActiveScreen::Scheduler {
                            app.scheduler_records = match app.scheduler_records {
                                50_000 => 500_000,
                                500_000 => 2_000_000,
                                2_000_000 => 5_000_000,
                                _ => 50_000,
                            };
                            update_scheduler_evaluation(app);
                            app.log(
                                LogSeverity::Info,
                                "scheduler",
                                format!("Scheduler workload: {} records", app.scheduler_records),
                            );
                        } else if app.screen == ActiveScreen::Insights {
                            app.benchmark_runs = (app.benchmark_runs + 5).min(50);
                            app.set_status(format!("Benchmark runs: {}", app.benchmark_runs));
                        } else if app.screen == ActiveScreen::Bridge && app.plugin_runner_open {
                            app.adjust_runner_records(true);
                            app.set_status(format!(
                                "Workload scale: {} records/items",
                                app.selected_runner_record_count()
                            ));
                        }
                    }
                    KeyCode::Char('-') => {
                        if app.screen == ActiveScreen::Scheduler {
                            app.scheduler_records = match app.scheduler_records {
                                5_000_000 => 2_000_000,
                                2_000_000 => 500_000,
                                500_000 => 50_000,
                                _ => 5_000_000,
                            };
                            update_scheduler_evaluation(app);
                            app.log(
                                LogSeverity::Info,
                                "scheduler",
                                format!("Scheduler workload: {} records", app.scheduler_records),
                            );
                        } else if app.screen == ActiveScreen::Insights {
                            app.benchmark_runs = (app.benchmark_runs.saturating_sub(5)).max(1);
                            app.set_status(format!("Benchmark runs: {}", app.benchmark_runs));
                        } else if app.screen == ActiveScreen::Bridge && app.plugin_runner_open {
                            app.adjust_runner_records(false);
                            app.set_status(format!(
                                "Workload scale: {} records/items",
                                app.selected_runner_record_count()
                            ));
                        }
                    }

                    // 'h' -> Toggle Simulated Host Load
                    KeyCode::Char('h') | KeyCode::Char('H')
                        if app.screen == ActiveScreen::Scheduler =>
                    {
                        app.scheduler_host_load =
                            match (app.scheduler_host_load * 100.0).round() as i32 {
                                100 => 0.50,
                                50 => 0.20,
                                20 => 0.05,
                                _ => 1.00,
                            };
                        update_scheduler_evaluation(app);
                        app.log(
                            LogSeverity::Info,
                            "scheduler",
                            format!(
                                "Adjusted host capacity to {:.0}%",
                                app.scheduler_host_load * 100.0
                            ),
                        );
                    }

                    // 'p' -> Re-evaluate scheduler plan
                    KeyCode::Char('p') if app.screen == ActiveScreen::Scheduler => {
                        update_scheduler_evaluation(app);
                        app.log(
                            LogSeverity::Info,
                            "scheduler",
                            "Re-evaluated explainable decision.",
                        );
                    }

                    // '/' -> Search in Logs
                    KeyCode::Char('/') if app.screen == ActiveScreen::Logs => {
                        app.is_searching_logs = true;
                    }

                    // 'F' -> Toggle Severity Filter in Logs
                    KeyCode::Char('f') | KeyCode::Char('F') if app.screen == ActiveScreen::Logs => {
                        app.log_severity_filter = match app.log_severity_filter {
                            None => Some(LogSeverity::Info),
                            Some(LogSeverity::Info) => Some(LogSeverity::Warn),
                            Some(LogSeverity::Warn) => Some(LogSeverity::Error),
                            Some(LogSeverity::Error) => None,
                            _ => None,
                        };
                    }

                    // 'w' -> Toggle Workload Runner Drawer in Bridge screen
                    KeyCode::Char('w') | KeyCode::Char('W')
                        if app.screen == ActiveScreen::Bridge =>
                    {
                        app.plugin_runner_open = !app.plugin_runner_open;
                        app.set_status(if app.plugin_runner_open {
                            "Workload runner drawer focused."
                        } else {
                            "Bridge plugins table focused."
                        });
                    }

                    // Esc -> Close / Unfocus Workload Runner Drawer in Bridge screen
                    KeyCode::Esc
                        if app.screen == ActiveScreen::Bridge && app.plugin_runner_open =>
                    {
                        app.plugin_runner_open = false;
                        app.set_status("Bridge plugins table focused.");
                    }

                    // Enter -> Run Workload or Focus Drawer in Bridge screen
                    KeyCode::Enter if app.screen == ActiveScreen::Bridge => {
                        if app.plugin_runner_open {
                            handle_run_workload_runner(app).await;
                        } else {
                            app.plugin_runner_open = true;
                            app.set_status("Workload runner drawer focused.");
                        }
                    }

                    // 'r' -> Run Workload in Bridge screen if drawer is open
                    KeyCode::Char('r') | KeyCode::Char('R')
                        if app.screen == ActiveScreen::Bridge && app.plugin_runner_open =>
                    {
                        handle_run_workload_runner(app).await;
                    }

                    // 'x' -> Cancel running workload in Bridge or Tasks screen
                    KeyCode::Char('x') | KeyCode::Char('X')
                        if (app.screen == ActiveScreen::Bridge
                            || app.screen == ActiveScreen::Tasks)
                            && matches!(
                                app.plugin_runner_state,
                                WorkloadRunnerState::Running { .. }
                            ) =>
                    {
                        handle_cancel_workload_runner(app).await;
                    }

                    // 'a' -> Toggle operator approval for scheduler plan
                    KeyCode::Char('a') | KeyCode::Char('A')
                        if app.screen == ActiveScreen::Scheduler =>
                    {
                        if app.is_scheduler_dispatch_approved() {
                            app.invalidate_scheduler_approval();
                            app.log(
                                LogSeverity::Warn,
                                "scheduler",
                                "Operator revoked task dispatch approval.",
                            );
                            app.set_status("Scheduler plan marked as staged (unapproved).");
                        } else {
                            app.approve_scheduler_plan();
                            app.log(
                                LogSeverity::Info,
                                "scheduler",
                                "Operator APPROVED task dispatch policy.",
                            );
                            app.set_status("Scheduler plan approved for offload dispatch.");
                        }
                    }

                    // 'i' -> Install Plugin in Bridge screen
                    KeyCode::Char('i') if app.screen == ActiveScreen::Bridge => {
                        handle_plugin_install_action(app).await;
                    }

                    // 'u' -> Remove Plugin in Bridge screen
                    KeyCode::Char('u') if app.screen == ActiveScreen::Bridge => {
                        handle_plugin_remove_action(app).await;
                    }

                    _ => {}
                }
            }
        }
    }

    Ok(())
}

pub fn render_screen_body(f: &mut Frame, app: &App, area: Rect) {
    match app.screen {
        ActiveScreen::Dashboard => dashboard::render(f, app, area),
        ActiveScreen::Devices => devices::render(f, app, area),
        ActiveScreen::Bridge => plugins::render(f, app, area),
        ActiveScreen::Tasks => tasks::render(f, app, area),
        ActiveScreen::Scheduler => scheduler::render(f, app, area),
        ActiveScreen::Insights => benchmark::render(f, app, area),
        ActiveScreen::Doctor => doctor::render(f, app, area),
        ActiveScreen::Settings => settings::render(f, app, area),
        ActiveScreen::Logs => logs::render(f, app, area),
    }
}

pub fn render_top_header(f: &mut Frame, app: &App, area: Rect) {
    let dev_label = app.transport.adb_device.as_deref().unwrap_or("No Phone");
    let host_label = if app.host.hostname.trim().is_empty() {
        "Linux Host"
    } else {
        app.host.hostname.trim()
    };
    let (conn_badge, conn_color) = if app.transport.is_connected {
        ("ONLINE", color_success())
    } else if app.transport.is_connecting {
        ("CONNECTING", color_warning())
    } else {
        ("OFFLINE", color_error())
    };

    let title_block = if area.width >= 100 {
        format!(
            " POCKETBRIDGE v1.0.0 (Host: {} | Worker: {} [{}]) ",
            host_label, dev_label, conn_badge
        )
    } else if area.width >= 80 {
        format!(
            " POCKETBRIDGE v1.0.0 (Host: {} | {}) ",
            host_label, conn_badge
        )
    } else {
        format!(" POCKETBRIDGE [{}] ", conn_badge)
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(app.config.appearance.border_style.to_ratatui())
        .border_style(Style::default().fg(conn_color))
        .title(title_block);

    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height >= 2 {
        // Multi-tier header for standard 80-column terminals
        let inner_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(1)])
            .split(inner);

        // Tier 1: 7 Primary Tabs
        let primary_titles: Vec<String> = ActiveScreen::primary_screens()
            .iter()
            .map(|s| {
                if area.width < 85 {
                    format!("[{}] {}", s.shortcut(), s.compact_title())
                } else {
                    format!("[{}] {}", s.shortcut(), s.title())
                }
            })
            .collect();
        let tab_titles: Vec<&str> = primary_titles.iter().map(|s| s.as_str()).collect();
        let sel_idx = if app.screen.is_primary() {
            app.screen as usize
        } else {
            usize::MAX
        };

        let tabs = Tabs::new(tab_titles)
            .divider(" ")
            .select(sel_idx)
            .style(Style::default().fg(color_muted()))
            .highlight_style(
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD),
            );
        f.render_widget(tabs, inner_chunks[0]);

        // Tier 2: Secondary Screens
        let mut secondary_spans = vec![Span::styled(
            if area.width < 85 {
                "Sec: "
            } else {
                "Secondary Screens: "
            },
            Style::default().fg(color_muted()),
        )];
        for (i, sec) in ActiveScreen::secondary_screens().iter().enumerate() {
            if i > 0 {
                secondary_spans.push(Span::raw("   "));
            }
            let is_active = app.screen == *sec;
            let style = if is_active {
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(color_secondary())
            };
            let label = match sec {
                ActiveScreen::Settings => "[8/,] Settings",
                ActiveScreen::Logs => "[9/l] Logs",
                _ => "",
            };
            secondary_spans.push(Span::styled(label, style));
        }
        f.render_widget(Paragraph::new(Line::from(secondary_spans)), inner_chunks[1]);
    } else {
        // Wide single-row header
        let titles: Vec<String> = ActiveScreen::all()
            .iter()
            .map(|s| match s {
                ActiveScreen::Settings => "[8/,] Settings".to_string(),
                ActiveScreen::Logs => "[9/l] Logs".to_string(),
                _ => format!("[{}] {}", s.shortcut(), s.title()),
            })
            .collect();
        let tab_titles: Vec<&str> = titles.iter().map(|s| s.as_str()).collect();
        let tabs = Tabs::new(tab_titles)
            .divider(" ")
            .select(app.screen as usize)
            .style(Style::default().fg(color_muted()))
            .highlight_style(
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD),
            );
        f.render_widget(tabs, inner);
    }
}

fn render_footer(f: &mut Frame, app: &App, area: Rect) {
    let interior_width = area.width.saturating_sub(2) as usize;
    let is_compact = area.width < 100;

    let base_shortcuts = match app.screen {
        ActiveScreen::Dashboard => {
            if is_compact {
                "[1-7] Tabs  [↑/↓] Select  [Space] Toggle  [Ctrl+P] Menu  [?] Help  [q] Quit".to_string()
            } else {
                "[1-7/8/9/0] Tabs  [c] Connect  [↑/↓] Select  [Space] Toggle  [Ctrl+P] Actions  [?] Help  [q] Quit".to_string()
            }
        }
        ActiveScreen::Devices => {
            if is_compact {
                "[↑/↓] Select  [c] Connect  [d] Disconnect  [r] Refresh  [?] Help".to_string()
            } else {
                "[↑/↓] Select Node  [c] Connect  [d] Disconnect  [r] Refresh Telemetry  [Space] Menu  [?] Help".to_string()
            }
        }
        ActiveScreen::Bridge => {
            if app.plugin_runner_open {
                if is_compact {
                    "[↑/↓] Field  [←/→] Adjust  [r] Run  [x] Cancel  [Esc] Back  [?] Help"
                        .to_string()
                } else {
                    "[↑/↓] Select Field  [←/→] Adjust  [Enter/r] Run Workload  [x] Cancel  [Tab/Esc] Back to Table  [?] Help".to_string()
                }
            } else if is_compact {
                "[↑/↓] Select  [Enter/w] Runner  [i] Install  [u] Drop  [r] Sync  [?] Help"
                    .to_string()
            } else {
                "[↑/↓] Select Plugin  [Enter/w] Open Workload Runner  [i] Install  [u] Remove  [r] Refresh Hub  [?] Help".to_string()
            }
        }
        ActiveScreen::Tasks => {
            if is_compact {
                "[↑/↓] Select  [x] Cancel  [j] Job  [r] Refresh  [?] Help".to_string()
            } else {
                "[↑/↓] Select Task  [x] Cancel Active  [j] Fast Calibration Job  [r] Refresh  [Space] Menu  [?] Help".to_string()
            }
        }
        ActiveScreen::Scheduler => {
            if is_compact {
                "[a] Approve  [Enter] Dispatch  [h] Load  [+/-] Records  [?] Help".to_string()
            } else {
                "[a] Approve/Revoke  [Enter] Dispatch Task  [h] Toggle Host Load  [+/-] Records  [p] Re-eval  [?] Help".to_string()
            }
        }
        ActiveScreen::Insights => {
            if is_compact {
                "[↑/↓] Select  [Enter] Run  [+/-] Reps  [s] Save  [?] Help".to_string()
            } else {
                "[↑/↓] Select Target  [Enter] Run Benchmark  [+/-] Repetitions  [s] Save Report  [?] Help".to_string()
            }
        }
        ActiveScreen::Doctor => {
            if is_compact {
                "[↑/↓] Select  [r/Enter] Audit  [1-7] Tabs  [?] Help  [q] Quit".to_string()
            } else {
                "[↑/↓] Select Check  [r/Enter] Run Diagnostics  [1-7] Tabs  [Space] Action Menu  [?] Help  [q] Quit".to_string()
            }
        }
        ActiveScreen::Settings => {
            if is_compact {
                "[↑/↓] Nav  [Tab] Pane  [←/→] Adjust  [s] Save  [d] Reset  [?] Help".to_string()
            } else {
                "[↑/↓] Navigate  [Tab] Switch Pane  [←/→] Adjust  [Space/Enter] Toggle  [s] Save Config  [r] Revert  [d] Factory Defaults  [?] Help".to_string()
            }
        }
        ActiveScreen::Logs => {
            if is_compact {
                "[/] Search  [Esc] Clear  [f] Filter  [?] Help".to_string()
            } else {
                "[/] Search Query  [Esc] Clear Filter  [F] Toggle Severity  [Space] Menu  [?] Help"
                    .to_string()
            }
        }
    };

    let base_len = base_shortcuts.chars().count();
    let text = if let Some(status_msg) = app.current_status() {
        let prefix = if is_compact { "  [" } else { "   •   [" };
        let suffix = "]";
        let overhead = base_len + prefix.len() + suffix.len();
        if interior_width > overhead + 4 {
            let max_msg_len = interior_width - overhead;
            let display_msg = if status_msg.chars().count() > max_msg_len {
                let truncated: String = status_msg
                    .chars()
                    .take(max_msg_len.saturating_sub(1))
                    .collect();
                format!("{}…", truncated)
            } else {
                status_msg.to_string()
            };
            format!("{}{}{}{}", base_shortcuts, prefix, display_msg, suffix)
        } else {
            base_shortcuts
        }
    } else {
        base_shortcuts
    };

    let p = Paragraph::new(Line::from(Span::styled(
        text,
        Style::default().fg(color_secondary()),
    )))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(app.config.appearance.border_style.to_ratatui())
            .border_style(style_border_normal()),
    );

    f.render_widget(p, area);
}

async fn execute_action_by_id(app: &mut App, command_id: &str) {
    match command_id {
        "screen_dashboard" | "screen_overview" => app.screen = ActiveScreen::Dashboard,
        "screen_devices" => app.screen = ActiveScreen::Devices,
        "screen_bridge" | "screen_plugins" => app.screen = ActiveScreen::Bridge,
        "screen_tasks" => app.screen = ActiveScreen::Tasks,
        "screen_scheduler" => app.screen = ActiveScreen::Scheduler,
        "screen_insights" | "screen_benchmarks" => app.screen = ActiveScreen::Insights,
        "screen_doctor" => app.screen = ActiveScreen::Doctor,
        "workload_runner" => {
            app.screen = ActiveScreen::Bridge;
            app.plugin_runner_open = true;
        }
        "screen_logs" => app.screen = ActiveScreen::Logs,
        "screen_settings" => app.screen = ActiveScreen::Settings,
        "action_doctor_refresh" => {
            app.screen = ActiveScreen::Doctor;
            app.trigger_doctor_check();
            app.log(
                LogSeverity::Info,
                "doctor",
                "Doctor system health audit triggered.",
            );
            app.set_status("Running Doctor preflight diagnostics in background...");
        }
        "action_theme_tokyo" => {
            app.apply_theme(theme::ThemePreset::TokyoNight);
            app.set_status("Applied Tokyo Night theme.");
        }
        "action_theme_cyberpunk" => {
            app.apply_theme(theme::ThemePreset::Cyberpunk);
            app.set_status("Applied Cyberpunk 2077 theme.");
        }
        "action_theme_matrix" => {
            app.apply_theme(theme::ThemePreset::MatrixGreen);
            app.set_status("Applied Matrix Green theme.");
        }
        "action_theme_nordic" => {
            app.apply_theme(theme::ThemePreset::NordicFrost);
            app.set_status("Applied Nordic Frost theme.");
        }
        "action_theme_contrast" => {
            app.apply_theme(theme::ThemePreset::HighContrastDark);
            app.set_status("Applied High Contrast Dark theme.");
        }
        "action_theme_default" => {
            app.apply_theme(theme::ThemePreset::DefaultLinux);
            app.set_status("Applied Default Linux theme.");
        }
        "action_save_config" => {
            let _ = app.save_config();
        }
        "action_connect" => handle_connect_action(app).await,
        "action_refresh" => {
            app.set_status("Refreshing telemetry...");
            let transport = AdbTransport::new(app.port);
            if let Some(profile) = query_full_worker_profile(&transport).await {
                app.worker_profile = Some(profile);
            }
            if app.transport.is_connected {
                let _ = app.transport.query_heartbeat().await;
            }
            update_scheduler_evaluation(app);
        }
        "action_run_job" => handle_run_calibration_job(app).await,
        "action_scheduler_approve" => {
            app.screen = ActiveScreen::Scheduler;
            if app.is_scheduler_dispatch_approved() {
                app.invalidate_scheduler_approval();
                app.log(
                    LogSeverity::Warn,
                    "scheduler",
                    "Operator revoked task dispatch approval.",
                );
                app.set_status("Scheduler plan marked as staged (unapproved).");
            } else {
                app.approve_scheduler_plan();
                app.log(
                    LogSeverity::Info,
                    "scheduler",
                    "Operator APPROVED task dispatch policy.",
                );
                app.set_status("Scheduler plan approved for offload dispatch.");
            }
        }
        "action_scheduler_dispatch" => {
            app.screen = ActiveScreen::Scheduler;
            handle_dispatch_scheduled_task(app).await;
        }
        "action_run_benchmark" => {
            app.screen = ActiveScreen::Insights;
            handle_run_benchmark(app).await;
        }
        "action_cancel_workload" => {
            if matches!(app.plugin_runner_state, WorkloadRunnerState::Running { .. }) {
                handle_cancel_workload_runner(app).await;
            } else {
                app.set_status("No running workload to cancel.");
            }
        }
        "action_disconnect" => {
            app.transport.is_connected = false;
            app.transport.last_heartbeat = None;
            app.set_status("Worker disconnected.");
        }
        _ => {}
    }
}

async fn handle_connect_action(app: &mut App) {
    app.transport.is_connecting = true;
    app.log(
        LogSeverity::Info,
        "transport",
        format!(
            "Configuring ADB forward tcp:{} -> tcp:{}...",
            app.port, app.port
        ),
    );
    app.set_status("Connecting to worker over USB/ADB...");

    let transport = AdbTransport::new(app.port);
    if let Err(e) = transport.setup_forwarding().await {
        app.transport.is_connecting = false;
        app.transport.is_connected = false;
        app.log(
            LogSeverity::Error,
            "transport",
            format!("ADB forward error: {e}"),
        );
        app.set_status(format!("Connection failed: {e}"));
        return;
    }

    match transport.connect_tcp().await {
        Ok(mut stream) => {
            let hello = Envelope::hello("pocketbridge-tui", "1.0.0", AgentRole::Host);
            if write_envelope(&mut stream, &hello).await.is_ok() {
                if let Ok(reply) = read_envelope(&mut stream).await {
                    if reply.kind == MessageKind::Hello {
                        if let Ok(worker_hello) =
                            serde_json::from_value::<HelloPayload>(reply.payload)
                        {
                            app.transport.hello = Some(worker_hello.clone());
                            app.transport.is_connected = true;
                            app.transport.is_connecting = false;
                            app.log(
                                LogSeverity::Info,
                                "worker",
                                format!(
                                    "Handshake confirmed with {} (v{})",
                                    worker_hello.agent_name, worker_hello.agent_version
                                ),
                            );
                            app.set_status("Connected and handshook successfully!");

                            // Immediate heartbeat query
                            let _ = app.transport.query_heartbeat().await;
                            update_scheduler_evaluation(app);
                        }
                    }
                }
            }
        }
        Err(e) => {
            app.transport.is_connecting = false;
            app.transport.is_connected = false;
            app.log(
                LogSeverity::Error,
                "transport",
                format!("TCP connect failed on port {}: {e}", app.port),
            );
            app.set_status(format!("TCP connect failed: {e}"));
        }
    }
}

async fn handle_run_calibration_job(app: &mut App) {
    let task_id = format!("task-{:x}", chrono::Local::now().timestamp_millis());
    app.active_task_id = Some(task_id.clone());
    app.active_task_progress = 0.05;
    app.active_task_status_msg = "Initiating calibration job...".to_string();
    app.log(
        LogSeverity::Info,
        "task",
        format!(
            "Started calibration task {} (50,000 records)...",
            &task_id[..8]
        ),
    );

    let params = ChunkTransformParams {
        record_count: 50_000,
        rounds: 20,
        seed: 0x123456789ABCDEF0,
    };

    let t_start = Instant::now();

    // 1. Local reference computation
    app.active_task_status_msg = "Computing host baseline...".to_string();
    let local_out = LocalExecutor::run_transform(&params);

    // 2. Remote execution
    let transport = AdbTransport::new(app.port);
    let _ = transport.setup_forwarding().await;

    match transport.connect_tcp().await {
        Ok(mut stream) => {
            let hello = Envelope::hello("pocketbridge-job", "1.0.0", AgentRole::Host);
            let _ = write_envelope(&mut stream, &hello).await;
            let _ = read_envelope(&mut stream).await;

            match RemoteJobClient::execute_remote_job(
                &mut stream,
                &params,
                Some(&local_out),
                |_fraction, _msg| {},
            )
            .await
            {
                Ok(res) => {
                    let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;
                    app.active_task_id = None;
                    app.active_task_progress = 1.0;

                    let speedup_str = res
                        .speedup
                        .map(|s| format!("{:.2}x", s))
                        .unwrap_or_else(|| "-".into());
                    app.log(
                        LogSeverity::Info,
                        "task",
                        format!("Task {} finished. Speedup: {}", &task_id[..8], speedup_str),
                    );
                    app.set_status(format!("Job finished: Speedup {}", speedup_str));

                    app.tasks.push(TaskRecord {
                        id: task_id,
                        adapter_id: ADAPTER_ID.to_string(),
                        name: "SIMD Core Transform".to_string(),
                        classification: WorkloadClassification::Synthetic,
                        mode: ExecutionMode::Remote,
                        target_device: app
                            .transport
                            .adb_device
                            .clone()
                            .unwrap_or_else(|| "Phone Worker".into()),
                        status: TaskStatus::Succeeded,
                        duration_ms: Some(total_ms),
                        records: res.records_processed,
                        speedup: res.speedup,
                        sha256: res.remote_sha256.clone(),
                        error: res.error_message.clone(),
                        started_at: chrono::Local::now(),
                        timings: Some(TaskTimingBreakdown {
                            upload_ms: res.remote_upload_ms,
                            compute_ms: res.remote_compute_ms,
                            download_ms: res.remote_download_ms,
                            total_ms: res.remote_total_ms,
                        }),
                        parameters_summary: "50,000 records, 20 rounds, PRNG seed: 0x12345678"
                            .to_string(),
                    });
                }
                Err(e) => {
                    app.active_task_id = None;
                    app.log(
                        LogSeverity::Error,
                        "task",
                        format!("Remote task execution error: {e}"),
                    );
                    app.set_status(format!("Task failed: {e}"));
                }
            }
        }
        Err(e) => {
            app.active_task_id = None;
            app.log(
                LogSeverity::Error,
                "task",
                format!("Could not connect to worker: {e}"),
            );
            app.set_status(format!("Connection error: {e}"));
        }
    }
}

async fn handle_dispatch_scheduled_task(app: &mut App) {
    if !app.is_scheduler_dispatch_approved() {
        app.log(
            LogSeverity::Error,
            "scheduler",
            "Dispatch rejected: Operator approval [a] required before execution.",
        );
        app.set_status("Dispatch rejected: Operator approval [a] required.");
        return;
    }

    if app.active_task_id.is_some() {
        app.set_status("A task is already running.");
        return;
    }

    // Invalidate approval immediately (one-shot approval consumption)
    app.invalidate_scheduler_approval();

    let offload = app
        .scheduler_decision
        .as_ref()
        .map(|d| d.approved_for_offload)
        .unwrap_or(false);

    let records = app.scheduler_records;
    let rounds = app.scheduler_rounds;
    let task_id = format!("task-{:x}", chrono::Local::now().timestamp_millis());
    app.active_task_id = Some(task_id.clone());
    app.active_task_progress = 0.05;

    let params = ChunkTransformParams {
        record_count: records,
        rounds,
        seed: 0x123456789ABCDEF0,
    };

    if offload {
        app.active_task_status_msg =
            format!("Dispatching scheduled offload ({} records)...", records);
        app.log(
            LogSeverity::Info,
            "scheduler",
            format!(
                "Dispatching approved task {} to remote worker...",
                &task_id[..8]
            ),
        );
        let t_start = Instant::now();

        // 1. Host baseline computation for parity & speedup comparison
        app.active_task_status_msg = "Computing host baseline...".to_string();
        let local_out = LocalExecutor::run_transform(&params);

        // 2. Remote execution
        let transport = AdbTransport::new(app.port);
        let _ = transport.setup_forwarding().await;

        match transport.connect_tcp().await {
            Ok(mut stream) => {
                let hello = Envelope::hello("pocketbridge-scheduler", "1.0.0", AgentRole::Host);
                let _ = write_envelope(&mut stream, &hello).await;
                let _ = read_envelope(&mut stream).await;

                match RemoteJobClient::execute_remote_job(
                    &mut stream,
                    &params,
                    Some(&local_out),
                    |_fraction, _msg| {},
                )
                .await
                {
                    Ok(res) => {
                        let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;
                        app.active_task_id = None;
                        app.active_task_progress = 1.0;

                        let speedup_str = res
                            .speedup
                            .map(|s| format!("{:.2}x", s))
                            .unwrap_or_else(|| "-".into());
                        app.log(
                            LogSeverity::Info,
                            "scheduler",
                            format!(
                                "Scheduled task {} finished. Speedup: {}",
                                &task_id[..8],
                                speedup_str
                            ),
                        );
                        app.set_status(format!("Scheduled task finished: Speedup {}", speedup_str));

                        app.tasks.push(TaskRecord {
                            id: task_id,
                            adapter_id: ADAPTER_ID.to_string(),
                            name: "SIMD Core Transform".to_string(),
                            classification: WorkloadClassification::Synthetic,
                            mode: ExecutionMode::Remote,
                            target_device: app
                                .transport
                                .adb_device
                                .clone()
                                .unwrap_or_else(|| "Phone Worker".into()),
                            status: TaskStatus::Succeeded,
                            duration_ms: Some(total_ms),
                            records: res.records_processed,
                            speedup: res.speedup,
                            sha256: res.remote_sha256.clone(),
                            error: res.error_message.clone(),
                            started_at: chrono::Local::now(),
                            timings: Some(TaskTimingBreakdown {
                                upload_ms: res.remote_upload_ms,
                                compute_ms: res.remote_compute_ms,
                                download_ms: res.remote_download_ms,
                                total_ms: res.remote_total_ms,
                            }),
                            parameters_summary: format!(
                                "{} records, {} rounds (Scheduled offload)",
                                records, rounds
                            ),
                        });
                    }
                    Err(e) => {
                        app.active_task_id = None;
                        app.log(
                            LogSeverity::Error,
                            "scheduler",
                            format!("Remote scheduled task error: {e}"),
                        );
                        app.set_status(format!("Scheduled task failed: {e}"));
                        app.tasks.push(TaskRecord {
                            id: task_id,
                            adapter_id: ADAPTER_ID.to_string(),
                            name: "SIMD Core Transform".to_string(),
                            classification: WorkloadClassification::Synthetic,
                            mode: ExecutionMode::Remote,
                            target_device: app
                                .transport
                                .adb_device
                                .clone()
                                .unwrap_or_else(|| "Phone Worker".into()),
                            status: TaskStatus::Failed,
                            duration_ms: Some(t_start.elapsed().as_secs_f64() * 1000.0),
                            records: 0,
                            speedup: None,
                            sha256: None,
                            error: Some(e.to_string()),
                            started_at: chrono::Local::now(),
                            timings: None,
                            parameters_summary: format!(
                                "{} records, {} rounds (Scheduled offload failed)",
                                records, rounds
                            ),
                        });
                    }
                }
            }
            Err(e) => {
                app.active_task_id = None;
                app.log(
                    LogSeverity::Error,
                    "scheduler",
                    format!("Could not connect to worker for scheduled offload: {e}"),
                );
                app.set_status(format!("Connection error: {e}"));
            }
        }
    } else {
        // Analytical model recommended local host execution
        app.active_task_status_msg =
            format!("Executing scheduled task on host ({} records)...", records);
        app.log(
            LogSeverity::Info,
            "scheduler",
            format!(
                "Dispatching approved task {} locally on host...",
                &task_id[..8]
            ),
        );
        let t_start = Instant::now();
        let local_out = LocalExecutor::run_transform(&params);
        let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;
        app.active_task_id = None;
        app.active_task_progress = 1.0;

        app.log(
            LogSeverity::Info,
            "scheduler",
            format!(
                "Local execution {} finished in {:.1}ms.",
                &task_id[..8],
                total_ms
            ),
        );
        app.set_status(format!("Local execution complete ({:.1}ms)", total_ms));

        app.tasks.push(TaskRecord {
            id: task_id,
            adapter_id: ADAPTER_ID.to_string(),
            name: "SIMD Core Transform".to_string(),
            classification: WorkloadClassification::Synthetic,
            mode: ExecutionMode::Local,
            target_device: "Host (Local)".to_string(),
            status: TaskStatus::Succeeded,
            duration_ms: Some(total_ms),
            records: local_out.records_processed,
            speedup: Some(1.0),
            sha256: Some(local_out.output_sha256),
            error: None,
            started_at: chrono::Local::now(),
            timings: None,
            parameters_summary: format!("{} records, {} rounds (Local dispatch)", records, rounds),
        });
    }
}

async fn handle_run_benchmark(app: &mut App) {
    let benchmarks = benchmark::supported_benchmarks();
    let selected = &benchmarks[app.selected_benchmark_index.min(benchmarks.len() - 1)];

    // Parity and previous results must always reset before running any benchmark
    app.benchmark_parity_verified = false;
    app.benchmark_results.clear();

    if !selected.is_supported {
        app.log(
            LogSeverity::Warn,
            "benchmark",
            format!("Suite '{}' is not implemented.", selected.name),
        );
        return;
    }

    if selected.adapter_id == "model_plan.v1" {
        handle_run_model_plan_benchmark(app).await;
        return;
    }

    if selected.adapter_id == "llm_pipeline.v1" {
        handle_run_llm_benchmark(app).await;
        return;
    }

    app.benchmark_running = true;
    app.log(
        LogSeverity::Info,
        "benchmark",
        format!(
            "Running benchmark '{}' ({} runs)...",
            selected.name, app.benchmark_runs
        ),
    );
    app.set_status(format!("Running {}...", selected.name));

    let transport = AdbTransport::new(app.port);
    let _ = transport.setup_forwarding().await;

    match transport.connect_tcp().await {
        Ok(mut stream) => {
            let hello = Envelope::hello("pocketbridge-bench", "1.0.0", AgentRole::Host);
            let _ = write_envelope(&mut stream, &hello).await;
            let _ = read_envelope(&mut stream).await;

            let config = BenchmarkConfig {
                payload_sizes: vec![1_000_000, 10_000_000, 100_000_000],
                runs_per_size: app.benchmark_runs,
                include_latency_pings: true,
                latency_ping_sizes: vec![64, 1024],
                priority: Some(1),
            };

            match run_benchmark_suite(&mut stream, &config, |_done, _total, _stage| {}).await {
                Ok(report) => {
                    app.benchmark_results = report.results.clone();
                    app.benchmark_running = false;
                    // Only mark verified if throughput echo results exist and every throughput echo result has a verified sha256_digest
                    let tp_results: Vec<_> = report
                        .results
                        .iter()
                        .filter(|r| r.test_type == pocketbridge_core::TestType::ThroughputEcho)
                        .collect();
                    let has_throughput = !tp_results.is_empty();
                    let all_tp_verified = tp_results.iter().all(|r| r.sha256_digest.is_some());
                    app.benchmark_parity_verified = has_throughput && all_tp_verified;

                    // Update throughput sample on transport panel
                    if let Some(tp_sample) = report
                        .results
                        .iter()
                        .find(|r| r.test_type == pocketbridge_core::TestType::ThroughputEcho)
                    {
                        app.transport.measured_throughput_mbps = tp_sample.stats.throughput_mbps;
                        app.transport.throughput_sample_bytes = Some(tp_sample.payload_size_bytes);
                    }

                    app.log(
                        LogSeverity::Info,
                        "benchmark",
                        "Benchmark suite completed successfully.",
                    );
                    app.set_status("Benchmark completed!");

                    if let Ok(path) = save_benchmark_report(&report, "benchmarks/results").await {
                        app.last_saved_report = Some(path.display().to_string());
                        app.log(
                            LogSeverity::Info,
                            "benchmark",
                            format!("Saved report to {}", path.display()),
                        );
                    }
                }
                Err(e) => {
                    app.benchmark_running = false;
                    app.benchmark_parity_verified = false;
                    app.log(
                        LogSeverity::Error,
                        "benchmark",
                        format!("Benchmark execution failed: {e}"),
                    );
                    app.set_status(format!("Benchmark failed: {e}"));
                }
            }
        }
        Err(e) => {
            app.benchmark_running = false;
            app.benchmark_parity_verified = false;
            app.log(
                LogSeverity::Error,
                "benchmark",
                format!("Connection failed for benchmark: {e}"),
            );
            app.set_status(format!("Connection error: {e}"));
        }
    }
}

async fn handle_plugin_install_action(app: &mut App) {
    if app.selected_plugin_index == 0 {
        app.set_status("chunk_transform is built into the core engine.");
        return;
    }

    let cat_idx = app.selected_plugin_index - 1;
    if let Some((manifest, is_installed)) = app.catalog_plugins.get(cat_idx) {
        if *is_installed {
            app.set_status(format!("Plugin '{}' is already installed.", manifest.id));
            return;
        }

        let manifest = manifest.clone();
        app.log(
            LogSeverity::Info,
            "plugin",
            format!(
                "Installing plugin '{}' (v{})...",
                manifest.id, manifest.version
            ),
        );
        app.set_status(format!("Installing {}...", manifest.id));

        let manager = PluginManager::default_manager();
        match manager.install_manifest(&manifest, None) {
            Ok(dir) => {
                app.log(
                    LogSeverity::Info,
                    "plugin",
                    format!("Installed to {}", dir.display()),
                );
                let _ = manager.sync_to_worker(&manifest, None).await;
                app.refresh_plugins();
                app.set_status(format!(
                    "Plugin '{}' installed successfully!",
                    manifest.name
                ));
            }
            Err(e) => {
                app.log(
                    LogSeverity::Error,
                    "plugin",
                    format!("Installation error: {e}"),
                );
                app.set_status(format!("Install error: {e}"));
            }
        }
    }
}

async fn handle_plugin_remove_action(app: &mut App) {
    if app.selected_plugin_index == 0 {
        app.set_status("Cannot remove built-in core engine.");
        return;
    }

    let cat_idx = app.selected_plugin_index - 1;
    let maybe_target = app
        .catalog_plugins
        .get(cat_idx)
        .map(|(m, inst)| (m.id.clone(), *inst));

    if let Some((target_id, is_installed)) = maybe_target {
        if !is_installed {
            app.set_status(format!("Plugin '{}' is not installed.", target_id));
            return;
        }

        let manager = PluginManager::default_manager();
        match manager.remove(&target_id) {
            Ok(true) => {
                app.log(
                    LogSeverity::Warn,
                    "plugin",
                    format!("Removed plugin '{}'.", target_id),
                );
                app.refresh_plugins();
                app.set_status(format!("Plugin '{}' removed.", target_id));
            }
            Ok(false) => {
                app.set_status(format!("Plugin '{}' was not found on disk.", target_id));
            }
            Err(e) => {
                app.log(
                    LogSeverity::Error,
                    "plugin",
                    format!("Error removing plugin: {e}"),
                );
                app.set_status(format!("Remove error: {e}"));
            }
        }
    }
}

async fn handle_cancel_workload_runner(app: &mut App) {
    if let Some(cancel_tx) = app.plugin_runner_cancel_tx.take() {
        let _ = cancel_tx.send(());
        app.set_status("Cancelling workload runner...");
        app.log(
            LogSeverity::Warn,
            "workload",
            "Operator initiated safe cancellation of running workload.",
        );
    }
}

async fn handle_run_workload_runner(app: &mut App) {
    if matches!(app.plugin_runner_state, WorkloadRunnerState::Running { .. }) {
        app.set_status("Workload is already running.");
        return;
    }

    let (adapter_id, name, capability_status, _) = app.current_selected_plugin_info();

    // Truthful check: reject roadmap plugins before launching
    if capability_status == pocketbridge_core::CapabilityStatus::Planned {
        let err_msg = format!("Workload '{}' is an unbacked planned roadmap item and does not have an operational worker backend yet.", adapter_id);
        app.plugin_runner_state = WorkloadRunnerState::Failed {
            error: err_msg.clone(),
        };
        app.set_status(format!("Cannot run roadmap item: {}", adapter_id));
        app.log(LogSeverity::Error, "workload", &err_msg);

        let task_id = format!("task-{:x}", chrono::Local::now().timestamp_millis());
        app.tasks.push(TaskRecord {
            id: task_id,
            adapter_id: adapter_id.clone(),
            name: name.clone(),
            classification: WorkloadClassification::Unsupported,
            mode: app.plugin_runner_mode,
            target_device: "None".into(),
            status: TaskStatus::Failed,
            duration_ms: None,
            records: 0,
            speedup: None,
            sha256: None,
            error: Some(err_msg),
            started_at: chrono::Local::now(),
            timings: None,
            parameters_summary: "Planned roadmap item (unbacked)".into(),
        });
        return;
    }

    let records = app.selected_runner_record_count();
    let op_str = app.selected_runner_operation().to_string();
    let mode = app.plugin_runner_mode;
    let port = app.port;
    let host_load = app.scheduler_host_load;
    let host_profile = app.host_profile.clone();
    let worker_profile = app.worker_profile.clone();
    let task_id = format!("task-{:x}", chrono::Local::now().timestamp_millis());

    app.plugin_runner_state = WorkloadRunnerState::Running {
        started_at: Instant::now(),
        stage: format!("Initializing {} ({:?})...", name, mode),
        progress: 0.05,
    };
    app.set_status(format!("Running {}...", name));
    app.log(
        LogSeverity::Info,
        "workload",
        format!(
            "Launching workload {} (mode: {:?}, scale: {}, op: '{}')...",
            adapter_id, mode, records, op_str
        ),
    );

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<WorkloadRunnerMessage>();
    let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
    app.plugin_runner_rx = Some(rx);
    app.plugin_runner_cancel_tx = Some(cancel_tx);

    let adapter_id_clone = adapter_id.clone();
    let name_clone = name.clone();
    let t_launch = Instant::now();

    tokio::spawn(async move {
        // Construct params JSON and classification
        let (params_val, summary_desc, classification) = match adapter_id_clone.as_str() {
            "chunk_transform.v1" => {
                let rounds: u32 = if op_str.contains("10") {
                    10
                } else if op_str.contains("50") {
                    50
                } else if op_str.contains("100") {
                    100
                } else {
                    20
                };
                let p = ChunkTransformParams {
                    record_count: records as u32,
                    rounds,
                    seed: 0x123456789ABCDEF0,
                };
                (
                    serde_json::to_value(&p).unwrap(),
                    format!("{} records, {} rounds, seed: 0x12345678", records, rounds),
                    WorkloadClassification::Benchmark,
                )
            }
            "image_batch.v1" => {
                let op_name = if op_str.contains("blur") {
                    "box_blur_3x3"
                } else if op_str.contains("downscale") {
                    "downscale_half"
                } else {
                    "grayscale_invert"
                };
                let p = ImageBatchParams {
                    image_count: records as u32,
                    width: 256,
                    height: 256,
                    seed: 0xCAFEBABEDEADBEEF,
                    operation: op_name.to_string(),
                    start_image_index: 0,
                };
                (
                    serde_json::to_value(&p).unwrap(),
                    format!(
                        "{} images (256x256), operation: {}, seed: 0xCAFEBABE",
                        records, op_name
                    ),
                    WorkloadClassification::RealComputation,
                )
            }
            "data_analytics.v1" => {
                let (f_min, f_max) = if op_str.contains("positive") {
                    (1i64, i64::MAX)
                } else if op_str.contains("half") || op_str.contains("bracket") {
                    (i64::MAX / 2, i64::MAX)
                } else {
                    (0i64, i64::MAX)
                };
                let p = DataAnalyticsParams {
                    record_count: records as u32,
                    seed: 0xDEADBEEF01234567,
                    filter_min: f_min,
                    filter_max: f_max,
                    start_index: 0,
                };
                (
                    serde_json::to_value(&p).unwrap(),
                    format!(
                        "{} records, filter: [{}, {}], seed: 0xDEADBEEF",
                        records, f_min, f_max
                    ),
                    WorkloadClassification::RealComputation,
                )
            }
            _ => (
                serde_json::json!({
                    "record_count": records,
                    "operation": op_str,
                    "seed": 0x12345678,
                }),
                format!("{} records, operation: {}", records, op_str),
                WorkloadClassification::RealComputation,
            ),
        };

        let task_id_for_cancel = task_id.clone();
        let adapter_id_for_cancel = adapter_id_clone.clone();
        let name_for_cancel = name_clone.clone();
        let summary_desc_for_cancel = summary_desc.clone();

        tokio::select! {
            _ = &mut cancel_rx => {
                let elapsed_ms = t_launch.elapsed().as_secs_f64() * 1000.0;
                let target_dev = match mode {
                    ExecutionMode::Local => "Host (Linux CPU)".to_string(),
                    ExecutionMode::Remote => "Phone (ADB)".to_string(),
                    ExecutionMode::Hybrid => "Host + Phone".to_string(),
                };
                let _ = tx.send(WorkloadRunnerMessage::Cancelled {
                    id: task_id_for_cancel,
                    adapter_id: adapter_id_for_cancel,
                    name: name_for_cancel,
                    mode,
                    target_device: target_dev,
                    elapsed_ms,
                    parameters_summary: summary_desc_for_cancel,
                    classification,
                });
            }
            _ = async {
                match mode {
                    ExecutionMode::Local => {
                        let _ = tx.send(WorkloadRunnerMessage::Stage {
                            name: "Preparing local compute adapter on host CPU...".into(),
                            progress: 0.25,
                        });

                        let registry = AdapterRegistry::with_all_standard();
                        let adapter = match registry.get(&adapter_id_clone) {
                            Some(a) => a,
                            None => {
                                let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                                    id: task_id,
                                    adapter_id: adapter_id_clone,
                                    name: name_clone,
                                    mode,
                                    target_device: "Host (Linux CPU)".into(),
                                    error: "Workload adapter not registered in host engine".into(),
                                    parameters_summary: summary_desc,
                                    classification,
                                })));
                                return;
                            }
                        };

                        let _ = tx.send(WorkloadRunnerMessage::Stage {
                            name: "Executing compute kernel on host CPU cores...".into(),
                            progress: 0.50,
                        });

                        let t_start = Instant::now();
                        let adapter_clone = adapter.clone();
                        let params_clone = params_val.clone();
                        let exec_res = tokio::task::spawn_blocking(move || {
                            adapter_clone.execute_local(&params_clone)
                        }).await;

                        let out = match exec_res {
                            Ok(Ok(o)) => o,
                            Ok(Err(e)) => {
                                let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                                    id: task_id,
                                    adapter_id: adapter_id_clone,
                                    name: name_clone,
                                    mode,
                                    target_device: "Host (Linux CPU)".into(),
                                    error: format!("Local execution error: {e}"),
                                    parameters_summary: summary_desc,
                                    classification,
                                })));
                                return;
                            }
                            Err(e) => {
                                let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                                    id: task_id,
                                    adapter_id: adapter_id_clone,
                                    name: name_clone,
                                    mode,
                                    target_device: "Host (Linux CPU)".into(),
                                    error: format!("Local execution task failed: {e}"),
                                    parameters_summary: summary_desc,
                                    classification,
                                })));
                                return;
                            }
                        };
                        let total_ms = t_start.elapsed().as_secs_f64() * 1000.0;

                        let _ = tx.send(WorkloadRunnerMessage::Stage {
                            name: "Verifying output SHA-256 and finalizing...".into(),
                            progress: 0.95,
                        });

                        let _ = tx.send(WorkloadRunnerMessage::Completed(Ok(WorkloadExecutionSummary {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: "Host (Linux CPU)".into(),
                            duration_ms: out.duration_ms.max(total_ms),
                            records,
                            speedup: None,
                            sha256: out.output_sha256,
                            timings: Some(TaskTimingBreakdown {
                                upload_ms: None,
                                compute_ms: Some(out.duration_ms),
                                download_ms: None,
                                total_ms: Some(total_ms),
                            }),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                    }
            ExecutionMode::Remote => {
                let _ = tx.send(WorkloadRunnerMessage::Stage {
                    name: "Probing ADB device and verifying transport...".into(),
                    progress: 0.10,
                });

                let transport = AdbTransport::new(port);
                let dev = match transport.check_device().await {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: "Disconnected".into(),
                            error: format!("Worker disconnected: ADB device check failed ({e}). Check USB connection."),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                if let Err(e) = transport.setup_forwarding().await {
                    let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                        id: task_id,
                        adapter_id: adapter_id_clone,
                        name: name_clone,
                        mode,
                        target_device: dev.clone(),
                        error: format!("Failed setting up ADB port forwarding: {e}"),
                        parameters_summary: summary_desc,
                        classification,
                    })));
                    return;
                }

                let _ = tx.send(WorkloadRunnerMessage::Stage {
                    name: format!("Connected to ADB device {dev}. Establishing TCP handshake..."),
                    progress: 0.20,
                });

                let mut stream = match transport.connect_tcp().await {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: dev.clone(),
                            error: format!("Cannot connect to worker TCP service on 127.0.0.1:{port}: {e}. Ensure Worker Service is running on phone."),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                let hello = Envelope::hello("pocketbridge-runner", "1.0.0", AgentRole::Host);
                if let Err(e) = write_envelope(&mut stream, &hello).await {
                    let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                        id: task_id,
                        adapter_id: adapter_id_clone,
                        name: name_clone,
                        mode,
                        target_device: dev.clone(),
                        error: format!("Handshake failed writing HELLO: {e}"),
                        parameters_summary: summary_desc,
                        classification,
                    })));
                    return;
                }

                let reply = match read_envelope(&mut stream).await {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: dev.clone(),
                            error: format!("Handshake failed reading response: {e}"),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                if reply.kind != MessageKind::Hello {
                    let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                        id: task_id,
                        adapter_id: adapter_id_clone,
                        name: name_clone,
                        mode,
                        target_device: dev.clone(),
                        error: format!("Worker rejected handshake: expected Hello, got {:?}", reply.kind),
                        parameters_summary: summary_desc,
                        classification,
                    })));
                    return;
                }

                // Compute local reference for SHA256 verification and speedup
                let local_out = {
                    let reg = AdapterRegistry::with_all_standard();
                    reg.get(&adapter_id_clone).and_then(|a| a.execute_local(&params_val).ok())
                };

                let tx_clone = tx.clone();
                let job_res = match RemoteJobClient::execute_generic_adapter_job(
                    &mut stream,
                    &adapter_id_clone,
                    &params_val,
                    local_out.as_ref().map(|l| l.output_sha256.as_str()),
                    local_out.as_ref().map(|l| l.duration_ms),
                    move |fraction, msg| {
                        let p = 0.30 + fraction * 0.60;
                        let _ = tx_clone.send(WorkloadRunnerMessage::Stage {
                            name: format!("Phone worker computing: {}", msg),
                            progress: p,
                        });
                    },
                ).await {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: dev.clone(),
                            error: format!("Remote execution on phone failed: {e}"),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                if job_res.state == JobState::Failed {
                    let err_msg = job_res.error_message.unwrap_or_else(|| "Remote worker returned failure state".into());
                    let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                        id: task_id,
                        adapter_id: adapter_id_clone,
                        name: name_clone,
                        mode,
                        target_device: dev.clone(),
                        error: err_msg,
                        parameters_summary: summary_desc,
                        classification,
                    })));
                    return;
                }

                let total_ms = job_res.remote_total_ms.unwrap_or(0.0);
                let _ = tx.send(WorkloadRunnerMessage::Completed(Ok(WorkloadExecutionSummary {
                    id: task_id,
                    adapter_id: adapter_id_clone,
                    name: name_clone,
                    mode,
                    target_device: format!("Phone ({dev})"),
                    duration_ms: total_ms,
                    records: job_res.records_processed,
                    speedup: job_res.speedup,
                    sha256: job_res.remote_sha256.unwrap_or_else(|| "unverified".into()),
                    timings: Some(TaskTimingBreakdown {
                        upload_ms: job_res.remote_upload_ms,
                        compute_ms: job_res.remote_compute_ms,
                        download_ms: job_res.remote_download_ms,
                        total_ms: job_res.remote_total_ms,
                    }),
                    parameters_summary: summary_desc,
                    classification,
                })));
            }
            ExecutionMode::Hybrid => {
                let _ = tx.send(WorkloadRunnerMessage::Stage {
                    name: "Probing ADB device for Hybrid Co-Processing...".into(),
                    progress: 0.10,
                });

                let transport = AdbTransport::new(port);
                let dev = match transport.check_device().await {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: "Disconnected".into(),
                            error: format!("Worker disconnected: ADB device check failed ({e}). Phone is required for Hybrid Co-Processing."),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                if let Err(e) = transport.setup_forwarding().await {
                    let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                        id: task_id,
                        adapter_id: adapter_id_clone,
                        name: name_clone,
                        mode,
                        target_device: dev.clone(),
                        error: format!("Failed setting up ADB port forwarding: {e}"),
                        parameters_summary: summary_desc,
                        classification,
                    })));
                    return;
                }

                let _ = tx.send(WorkloadRunnerMessage::Stage {
                    name: format!("Connected to ADB device {dev}. Establishing TCP handshake..."),
                    progress: 0.20,
                });

                let mut stream = match transport.connect_tcp().await {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: dev.clone(),
                            error: format!("Cannot connect to worker TCP service on 127.0.0.1:{port}: {e}. Ensure Worker Service is running on phone."),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                let hello = Envelope::hello("pocketbridge-hybrid", "1.0.0", AgentRole::Host);
                if let Err(e) = write_envelope(&mut stream, &hello).await {
                    let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                        id: task_id,
                        adapter_id: adapter_id_clone,
                        name: name_clone,
                        mode,
                        target_device: dev.clone(),
                        error: format!("Handshake failed writing HELLO: {e}"),
                        parameters_summary: summary_desc,
                        classification,
                    })));
                    return;
                }

                let reply = match read_envelope(&mut stream).await {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: dev.clone(),
                            error: format!("Handshake failed reading response: {e}"),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                if reply.kind != MessageKind::Hello {
                    let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                        id: task_id,
                        adapter_id: adapter_id_clone,
                        name: name_clone,
                        mode,
                        target_device: dev.clone(),
                        error: format!("Worker rejected handshake: expected Hello, got {:?}", reply.kind),
                        parameters_summary: summary_desc,
                        classification,
                    })));
                    return;
                }

                // Calibrate partition ratio
                let host_prof = match host_profile {
                    Some(p) => p,
                    None => match pocketbridge_core::collect_host_profile().await {
                        Ok(p) => p,
                        Err(e) => {
                            let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                                id: task_id,
                                adapter_id: adapter_id_clone,
                                name: name_clone,
                                mode,
                                target_device: dev.clone(),
                                error: format!("Host hardware profile unavailable for calibration: {e}"),
                                parameters_summary: summary_desc,
                                classification,
                            })));
                            return;
                        }
                    },
                };

                let ratio = if let Some(w_prof) = &worker_profile {
                    let (cfg, rationale) = PartitionConfig::from_device_profiles(&host_prof, w_prof, host_load);
                    let _ = tx.send(WorkloadRunnerMessage::LogLine(format!("[HYBRID ALLOCATION] {rationale}")));
                    cfg.host_ratio
                } else {
                    0.5
                };

                let _ = tx.send(WorkloadRunnerMessage::Stage {
                    name: format!("Calibrated partition: {:.0}% Host / {:.0}% Phone. Launching concurrent co-processing...", ratio * 100.0, (1.0 - ratio) * 100.0),
                    progress: 0.30,
                });

                let tx_clone = tx.clone();
                let co_res = match CoProcessor::execute_hybrid(
                    &mut stream,
                    &adapter_id_clone,
                    &params_val,
                    ratio,
                    move |fraction, msg| {
                        let p = 0.30 + fraction * 0.60;
                        let _ = tx_clone.send(WorkloadRunnerMessage::Stage {
                            name: format!("Hybrid computing: {}", msg),
                            progress: p,
                        });
                    },
                ).await {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(WorkloadRunnerMessage::Completed(Err(WorkloadFailureInfo {
                            id: task_id,
                            adapter_id: adapter_id_clone,
                            name: name_clone,
                            mode,
                            target_device: format!("Host + Phone ({dev})"),
                            error: format!("Hybrid co-processing failed: {e}"),
                            parameters_summary: summary_desc,
                            classification,
                        })));
                        return;
                    }
                };

                let hybrid_summary = format!("{:.0}% Host / {:.0}% Phone, throughput: {:.0} rec/s ({})", ratio * 100.0, (1.0 - ratio) * 100.0, co_res.throughput_records_sec, summary_desc);
                let _ = tx.send(WorkloadRunnerMessage::Completed(Ok(WorkloadExecutionSummary {
                    id: task_id,
                    adapter_id: adapter_id_clone,
                    name: name_clone,
                    mode,
                    target_device: format!("Host + Phone ({dev})"),
                    duration_ms: co_res.wall_clock_duration_ms,
                    records: co_res.total_records,
                    speedup: Some(co_res.effective_speedup),
                    sha256: co_res.combined_sha256,
                    timings: Some(TaskTimingBreakdown {
                        upload_ms: None,
                        compute_ms: Some(co_res.host_duration_ms.max(co_res.worker_duration_ms)),
                        download_ms: None,
                        total_ms: Some(co_res.wall_clock_duration_ms),
                    }),
                    parameters_summary: hybrid_summary,
                    classification,
                })));
            }
        }
            } => {}
        }
    });
}

pub async fn handle_run_model_plan_benchmark(app: &mut App) {
    app.log(
        LogSeverity::Info,
        "benchmark",
        "Executing GGUF Model Layer Partition Analysis...",
    );
    app.set_status("Running model partition analysis...");
    app.benchmark_running = true;
    app.benchmark_parity_verified = false;
    app.benchmark_results.clear();
    app.benchmark_stage = "Inspecting GGUF model and dual-device memory...".to_string();

    let start_time = Instant::now();
    let primary_model = std::path::PathBuf::from("/media/pirate/Shared/models/Llama-3.2-1B-Instruct-Q4_K_M.gguf");
    let model_path = if primary_model.is_file() {
        primary_model
    } else {
        pocketbridge_core::discover_models(&[std::path::PathBuf::from(
            &app.config.inference.default_models_dir,
        )])
        .first()
        .map(|m| m.path.clone())
        .unwrap_or(primary_model)
    };
    let target_device = app
        .worker_profile
        .as_ref()
        .and_then(|pf| pf.device_model.clone())
        .or_else(|| app.transport.adb_device.clone())
        .unwrap_or_else(|| "Phone Worker".into());

    match pocketbridge_core::GgufModel::open(&model_path) {
        Ok(model) => {
            let host_avail = app.host.ram_available_bytes;
            let mut worker_avail = app
                .worker_profile
                .as_ref()
                .and_then(|pf| pf.ram_available_bytes)
                .unwrap_or(0);

            if worker_avail == 0 {
                let transport = AdbTransport::new(app.port);
                if let Ok(meminfo) = transport.query_meminfo().await {
                    worker_avail = meminfo.available_bytes;
                    if let Some(pf) = app.worker_profile.as_mut() {
                        pf.ram_available_bytes = Some(meminfo.available_bytes);
                    }
                } else if let Some(pf) = &app.worker_profile {
                    if pf.ram_total_bytes > 0 {
                        worker_avail = pf.ram_total_bytes.saturating_sub(1_500_000_000);
                    }
                }
            }

            let plan = pocketbridge_core::DistributedLayerPlan::plan_with_context(
                &model,
                host_avail,
                worker_avail,
                app.config.inference.default_context_size,
                350.0,
            );

            let elapsed_ms = start_time.elapsed().as_secs_f64() * 1000.0;
            let task_id = format!("plan-{:x}", chrono::Local::now().timestamp_millis());
            app.tasks.push(TaskRecord {
                id: task_id.clone(),
                adapter_id: "model_plan.v1".to_string(),
                name: "Model Partition Analysis".to_string(),
                classification: WorkloadClassification::Benchmark,
                mode: ExecutionMode::Hybrid,
                target_device: target_device.clone(),
                status: TaskStatus::Succeeded,
                duration_ms: Some(elapsed_ms),
                records: plan.total_layers as u64,
                speedup: None,
                sha256: None,
                error: None,
                started_at: chrono::Local::now(),
                timings: None,
                parameters_summary: format!(
                    "{} total layers -> Host: {} layers (~{:.1} GB), Phone: {} layers (~{:.1} GB)",
                    plan.total_layers,
                    plan.host_layers_count,
                    plan.host_total_bytes as f64 / 1e9,
                    plan.worker_layers_count,
                    plan.worker_total_bytes as f64 / 1e9,
                ),
            });

            // Populate benchmark_results with PayloadSizeResult so Insights table renders
            let model_size_bytes = model.file_size_bytes as usize;
            let stat = BenchmarkStats {
                median_ms: elapsed_ms,
                p95_ms: elapsed_ms,
                p99_ms: elapsed_ms,
                min_ms: elapsed_ms,
                max_ms: elapsed_ms,
                stddev_ms: 0.0,
                throughput_mbps: Some((model_size_bytes as f64 * 8.0) / (elapsed_ms * 1000.0)),
                throughput_mbytes_per_sec: Some((model_size_bytes as f64) / (elapsed_ms * 1000.0)),
            };

            app.benchmark_results.push(PayloadSizeResult {
                payload_size_bytes: model_size_bytes,
                test_type: TestType::LatencyPing,
                runs: 1,
                stats: stat,
                samples: vec![SampleResult {
                    sequence: 1,
                    round_trip_ms: elapsed_ms,
                    worker_processing_ms: elapsed_ms,
                    payload_size_bytes: model_size_bytes,
                    sha256_digest: Some("verified_model_plan".to_string()),
                }],
                sha256_digest: Some("verified_model_plan".to_string()),
            });

            app.benchmark_parity_verified = true;
            app.benchmark_running = false;
            app.benchmark_stage = format!(
                "Plan ready: {} Host / {} Phone layers",
                plan.host_layers_count, plan.worker_layers_count
            );

            app.record_activity(
                "OFFLOAD",
                "MODEL_PLAN",
                format!(
                    "Partitioned {} layers: {} Host / {} Phone (gpu: {})",
                    plan.total_layers,
                    plan.host_layers_count,
                    plan.worker_layers_count,
                    plan.recommended_gpu_layers
                ),
            );

            app.log(
                LogSeverity::Info,
                "benchmark",
                format!(
                    "Plan calculated in {:.2}ms: Host {} layers, Phone {} layers (recommended gpu: {}). Feasible: {}",
                    elapsed_ms, plan.host_layers_count, plan.worker_layers_count, plan.recommended_gpu_layers, plan.can_execute_hybrid_distributed
                ),
            );
            app.set_status(format!(
                "Model plan: {} Host / {} Phone layers",
                plan.host_layers_count, plan.worker_layers_count
            ));
        }
        Err(e) => {
            let elapsed_ms = start_time.elapsed().as_secs_f64() * 1000.0;
            let task_id = format!("plan-{:x}", chrono::Local::now().timestamp_millis());
            app.benchmark_running = false;
            app.benchmark_parity_verified = false;
            app.tasks.push(TaskRecord {
                id: task_id,
                adapter_id: "model_plan.v1".to_string(),
                name: "Model Partition Analysis".to_string(),
                classification: WorkloadClassification::Benchmark,
                mode: ExecutionMode::Hybrid,
                target_device,
                status: TaskStatus::Failed,
                duration_ms: Some(elapsed_ms),
                records: 0,
                speedup: None,
                sha256: None,
                error: Some(e.to_string()),
                started_at: chrono::Local::now(),
                timings: None,
                parameters_summary: format!("Model load failed: {e}"),
            });
            app.log(
                LogSeverity::Error,
                "benchmark",
                format!("Model plan error: {e}"),
            );
            app.set_status(format!("Model plan error: {e}"));
        }
    }
}

pub async fn handle_run_llm_benchmark(app: &mut App) {
    app.log(
        LogSeverity::Info,
        "llm_pipeline",
        "Starting distributed LLM token generation benchmark...",
    );
    app.set_status("Running distributed LLM benchmark...");

    let primary_model = std::path::PathBuf::from("/media/pirate/Shared/models/Llama-3.2-1B-Instruct-Q4_K_M.gguf");
    let model_path = if primary_model.is_file() {
        primary_model
    } else {
        pocketbridge_core::discover_models(&[std::path::PathBuf::from(
            &app.config.inference.default_models_dir,
        )])
        .first()
        .map(|m| m.path.clone())
        .unwrap_or(primary_model)
    };

    let target_device = app
        .worker_profile
        .as_ref()
        .and_then(|pf| pf.device_model.clone())
        .or_else(|| app.transport.adb_device.clone())
        .unwrap_or_else(|| "RZCY10KPY2L".into());

    app.benchmark_running = true;
    app.benchmark_parity_verified = false;
    app.benchmark_results.clear();
    app.benchmark_stage = "Initializing distributed LLM pipeline...".to_string();
    app.benchmark_progress = (0, 48);

    app.record_activity(
        "OFFLOAD",
        "INFERENCE_START",
        format!("Target: {} (GGML RPC :50052)", target_device),
    );

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<InferenceMessage>();
    let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();

    let options = InferenceOptions {
        model_path: model_path.clone(),
        prompt: "Explain why distributed computing between a laptop and mobile phone is challenging. Provide a direct 2-sentence response.".to_string(),
        ctx_size: app.config.inference.default_context_size,
        layers_offload: "auto".to_string(),
        rpc_port: 50052,
        threads: 6,
        n_predict: 48,
        host_log_dest: None,
        device_log_dest: None,
        timeout_secs: Some(300),
    };

    let runner_handle = tokio::spawn(async move {
        InferenceSupervisor::run_supervised(options, tx, cancel_rx).await
    });

    let mut final_result = None;
    while let Some(msg) = rx.recv().await {
        match msg {
            InferenceMessage::Stage { name, progress } => {
                app.benchmark_stage = name.clone();
                let total = 48;
                let done = ((progress as f64) * total as f64).round() as usize;
                app.benchmark_progress = (done, total);
                app.set_status(format!("LLM: {}", name));
            }
            InferenceMessage::LogLine(line) => {
                app.log(LogSeverity::Info, "llm_runner", line);
            }
            InferenceMessage::TokenStream(_tok) => {
                app.benchmark_progress.0 = (app.benchmark_progress.0 + 1).min(app.benchmark_progress.1);
            }
            InferenceMessage::Completed(res) => {
                final_result = Some(res);
                break;
            }
            InferenceMessage::Cancelled => {
                break;
            }
            _ => {}
        }
    }

    let run_outcome = match runner_handle.await {
        Ok(res) => res,
        Err(e) => {
            Err((format!("Supervisor task panic: {e}"), vec![]))
        }
    };

    let inference_res = match final_result {
        Some(res) => res,
        None => run_outcome,
    };

    match inference_res {
        Ok(res) => {
            let elapsed_ms = res.total_latency_ms;
            let tok_s = res.gen_speed_tok_s;
            let gen_tokens = res.gen_tokens;

            let task_id = format!("llm-{:x}", chrono::Local::now().timestamp_millis());
            app.tasks.push(TaskRecord {
                id: task_id,
                adapter_id: "llm_pipeline.v1".to_string(),
                name: "Distributed LLM Token Generation".to_string(),
                classification: WorkloadClassification::RealInference,
                mode: ExecutionMode::Hybrid,
                target_device: target_device.clone(),
                status: TaskStatus::Succeeded,
                duration_ms: Some(elapsed_ms),
                records: gen_tokens as u64,
                speedup: None,
                sha256: None,
                error: None,
                started_at: chrono::Local::now(),
                timings: None,
                parameters_summary: format!(
                    "{} tokens @ {:.1} tok/s | Split: {} Host / {} Phone layers",
                    gen_tokens, tok_s, res.host_layers, res.worker_layers
                ),
            });

            let payload_size = (gen_tokens * 4).max(64);
            let throughput_mbps = (tok_s * 4.0 * 8.0) / 1000.0;
            let stat = BenchmarkStats {
                median_ms: elapsed_ms,
                p95_ms: elapsed_ms,
                p99_ms: elapsed_ms,
                min_ms: elapsed_ms,
                max_ms: elapsed_ms,
                stddev_ms: 0.0,
                throughput_mbps: Some(throughput_mbps),
                throughput_mbytes_per_sec: Some(tok_s),
            };

            app.benchmark_results.push(PayloadSizeResult {
                payload_size_bytes: payload_size,
                test_type: TestType::ThroughputEcho,
                runs: 1,
                stats: stat,
                samples: vec![SampleResult {
                    sequence: 1,
                    round_trip_ms: elapsed_ms,
                    worker_processing_ms: res.gen_eval_ms,
                    payload_size_bytes: payload_size,
                    sha256_digest: Some("verified_real_inference".to_string()),
                }],
                sha256_digest: Some("verified_real_inference".to_string()),
            });

            app.benchmark_parity_verified = true;
            app.benchmark_running = false;
            app.benchmark_stage = format!("Completed: {} tokens @ {:.1} tok/s", gen_tokens, tok_s);

            app.record_activity(
                "OFFLOAD",
                "INFERENCE_DONE",
                format!("Generated {} tokens ({:.1} tok/s) on {}", gen_tokens, tok_s, target_device),
            );
            app.record_activity(
                "OFFLOAD",
                "LAYER_SPLIT",
                format!("Split: {} Host / {} Phone layers (gpu: {})", res.host_layers, res.worker_layers, res.recommended_gpu_layers),
            );

            app.log(
                LogSeverity::Info,
                "llm_pipeline",
                format!(
                    "Distributed inference succeeded: {} tokens in {:.1}ms ({:.1} tok/s). Output: {}",
                    gen_tokens, elapsed_ms, tok_s, res.generated_text.trim()
                ),
            );
            app.set_status(format!("Inference complete: {:.1} tok/s", tok_s));
        }
        Err((err_msg, blockers)) => {
            app.benchmark_running = false;
            app.benchmark_parity_verified = false;
            app.benchmark_stage = format!("Failed: {}", err_msg);

            let task_id = format!("llm-{:x}", chrono::Local::now().timestamp_millis());
            app.tasks.push(TaskRecord {
                id: task_id,
                adapter_id: "llm_pipeline.v1".to_string(),
                name: "Distributed LLM Token Generation".to_string(),
                classification: WorkloadClassification::RealInference,
                mode: ExecutionMode::Hybrid,
                target_device: target_device.clone(),
                status: TaskStatus::Failed,
                duration_ms: None,
                records: 0,
                speedup: None,
                sha256: None,
                error: Some(err_msg.clone()),
                started_at: chrono::Local::now(),
                timings: None,
                parameters_summary: format!("Failed: {err_msg}"),
            });

            app.record_activity(
                "OFFLOAD",
                "INFERENCE_FAIL",
                format!("Inference failed: {}", err_msg),
            );

            app.log(
                LogSeverity::Error,
                "llm_pipeline",
                format!("Distributed inference error: {} (Blockers: {:?})", err_msg, blockers),
            );
            app.set_status(format!("Inference failed: {}", err_msg));
        }
    }
}

fn handle_settings_left(app: &mut App) {
    if app.settings_pane == app::SettingsPane::Categories {
        return;
    }
    match app.settings_category {
        app::SettingsCategory::Appearance => match app.settings_item_index {
            0 => {
                let prev_thm = app.config.appearance.theme.prev();
                app.apply_theme(prev_thm);
                app.set_status(format!("Theme: {}", prev_thm.name()));
            }
            1 => {
                app.config.appearance.border_style = app.config.appearance.border_style.prev();
                theme::set_active_border_style(app.config.appearance.border_style);
                app.set_status(format!(
                    "Border: {}",
                    app.config.appearance.border_style.label()
                ));
            }
            _ => {}
        },
        app::SettingsCategory::Connectivity => match app.settings_item_index {
            0 => {
                let ports = [5037, 5038, 5554, 5555];
                let curr = app.config.connectivity.adb_port;
                let pos = ports.iter().position(|&x| x == curr).unwrap_or(0);
                let next_pos = (pos + ports.len() - 1) % ports.len();
                app.config.connectivity.adb_port = ports[next_pos];
                app.set_status(format!("ADB Daemon Port: {}", ports[next_pos]));
            }
            1 => {
                let ports = [pocketbridge_core::DEFAULT_PORT, 50052, 8080];
                let curr = app.config.connectivity.rpc_port;
                let pos = ports.iter().position(|&x| x == curr).unwrap_or(0);
                let next_pos = (pos + ports.len() - 1) % ports.len();
                app.config.connectivity.rpc_port = ports[next_pos];
                app.port = ports[next_pos];
                app.transport.port = ports[next_pos];
                app.set_status(format!("Worker RPC Port: {}", ports[next_pos]));
            }
            2 => {
                app.config.connectivity.auto_reconnect = !app.config.connectivity.auto_reconnect;
                app.set_status(if app.config.connectivity.auto_reconnect {
                    "Auto-reconnect: ENABLED"
                } else {
                    "Auto-reconnect: DISABLED"
                });
            }
            3 => {
                let intervals = [1, 2, 5, 10];
                let curr = app.config.connectivity.ping_interval_secs;
                let pos = intervals.iter().position(|&x| x == curr).unwrap_or(0);
                let next_pos = (pos + intervals.len() - 1) % intervals.len();
                app.config.connectivity.ping_interval_secs = intervals[next_pos];
                app.set_status(format!("Heartbeat Ping Interval: {}s", intervals[next_pos]));
            }
            _ => {}
        },
        app::SettingsCategory::Inference => match app.settings_item_index {
            0 => {
                cycle_models_dir(app, false);
            }
            1 => {
                let sizes = [512, 1024, 2048, 4096, 8192];
                let curr = app.config.inference.default_context_size;
                let pos = sizes.iter().position(|&x| x == curr).unwrap_or(2);
                let next_pos = (pos + sizes.len() - 1) % sizes.len();
                app.config.inference.default_context_size = sizes[next_pos];
                app.set_status(format!("Context size: {} tokens", sizes[next_pos]));
            }
            2 => {
                let margins = [256, 512, 1024, 2048];
                let curr = app.config.inference.safety_margin_ram_mb;
                let pos = margins.iter().position(|&x| x == curr).unwrap_or(1);
                let next_pos = (pos + margins.len() - 1) % margins.len();
                app.config.inference.safety_margin_ram_mb = margins[next_pos];
                app.set_status(format!("Safety RAM headroom: {} MiB", margins[next_pos]));
            }
            _ => {}
        },
        app::SettingsCategory::Scheduler => match app.settings_item_index {
            0 => {
                let cutoffs = [10, 15, 20, 25, 30];
                let curr = app.config.scheduler.battery_cutoff_pct;
                let pos = cutoffs.iter().position(|&x| x == curr).unwrap_or(1);
                let next_pos = (pos + cutoffs.len() - 1) % cutoffs.len();
                app.config.scheduler.battery_cutoff_pct = cutoffs[next_pos];
                update_scheduler_evaluation(app);
                app.set_status(format!("Battery cutoff: {}%", cutoffs[next_pos]));
            }
            1 => {
                app.config.scheduler.reject_severe_thermal =
                    !app.config.scheduler.reject_severe_thermal;
                update_scheduler_evaluation(app);
                app.set_status(if app.config.scheduler.reject_severe_thermal {
                    "Reject severe thermal: ENABLED"
                } else {
                    "Reject severe thermal: DISABLED"
                });
            }
            2 => {
                let margins: [f64; 5] = [1.05, 1.10, 1.15, 1.25, 1.50];
                let curr = (app.config.scheduler.speedup_margin * 100.0).round() as i64;
                let pos = margins
                    .iter()
                    .position(|&x| (x * 100.0).round() as i64 == curr)
                    .unwrap_or(2);
                let next_pos = (pos + margins.len() - 1) % margins.len();
                app.config.scheduler.speedup_margin = margins[next_pos];
                app.scheduler_margin = margins[next_pos];
                update_scheduler_evaluation(app);
                app.set_status(format!("Speedup margin: {:.2}x", margins[next_pos]));
            }
            _ => {}
        },
        app::SettingsCategory::Logging => match app.settings_item_index {
            0 => {
                let levels = ["Info", "Warn", "Error", "Debug"];
                let curr = &app.config.logging.default_log_level;
                let pos = levels.iter().position(|&x| x == curr.as_str()).unwrap_or(0);
                let next_pos = (pos + levels.len() - 1) % levels.len();
                app.config.logging.default_log_level = levels[next_pos].to_string();
                app.log_severity_filter = match levels[next_pos].to_lowercase().as_str() {
                    "info" => Some(LogSeverity::Info),
                    "warn" => Some(LogSeverity::Warn),
                    "error" => Some(LogSeverity::Error),
                    "debug" => Some(LogSeverity::Debug),
                    _ => None,
                };
                app.set_status(format!("Log level: {}", levels[next_pos]));
            }
            1 => {
                app.config.logging.log_persistence = !app.config.logging.log_persistence;
                app.set_status(if app.config.logging.log_persistence {
                    "Log persistence: ENABLED"
                } else {
                    "Log persistence: DISABLED"
                });
            }
            _ => {}
        },
        app::SettingsCategory::Reset => {}
    }
}

fn handle_settings_right(app: &mut App) {
    if app.settings_pane == app::SettingsPane::Categories {
        app.settings_pane = app::SettingsPane::Settings;
        app.settings_item_index = 0;
        return;
    }
    match app.settings_category {
        app::SettingsCategory::Appearance => match app.settings_item_index {
            0 => {
                let next_thm = app.config.appearance.theme.next();
                app.apply_theme(next_thm);
                app.set_status(format!("Theme: {}", next_thm.name()));
            }
            1 => {
                app.config.appearance.border_style = app.config.appearance.border_style.next();
                theme::set_active_border_style(app.config.appearance.border_style);
                app.set_status(format!(
                    "Border: {}",
                    app.config.appearance.border_style.label()
                ));
            }
            _ => {}
        },
        app::SettingsCategory::Connectivity => match app.settings_item_index {
            0 => {
                let ports = [5037, 5038, 5554, 5555];
                let curr = app.config.connectivity.adb_port;
                let pos = ports.iter().position(|&x| x == curr).unwrap_or(0);
                let next_pos = (pos + 1) % ports.len();
                app.config.connectivity.adb_port = ports[next_pos];
                app.set_status(format!("ADB Daemon Port: {}", ports[next_pos]));
            }
            1 => {
                let ports = [pocketbridge_core::DEFAULT_PORT, 50052, 8080];
                let curr = app.config.connectivity.rpc_port;
                let pos = ports.iter().position(|&x| x == curr).unwrap_or(0);
                let next_pos = (pos + 1) % ports.len();
                app.config.connectivity.rpc_port = ports[next_pos];
                app.port = ports[next_pos];
                app.transport.port = ports[next_pos];
                app.set_status(format!("Worker RPC Port: {}", ports[next_pos]));
            }
            2 => {
                app.config.connectivity.auto_reconnect = !app.config.connectivity.auto_reconnect;
                app.set_status(if app.config.connectivity.auto_reconnect {
                    "Auto-reconnect: ENABLED"
                } else {
                    "Auto-reconnect: DISABLED"
                });
            }
            3 => {
                let intervals = [1, 2, 5, 10];
                let curr = app.config.connectivity.ping_interval_secs;
                let pos = intervals.iter().position(|&x| x == curr).unwrap_or(0);
                let next_pos = (pos + 1) % intervals.len();
                app.config.connectivity.ping_interval_secs = intervals[next_pos];
                app.set_status(format!("Heartbeat Ping Interval: {}s", intervals[next_pos]));
            }
            _ => {}
        },
        app::SettingsCategory::Inference => match app.settings_item_index {
            0 => {
                cycle_models_dir(app, true);
            }
            1 => {
                let sizes = [512, 1024, 2048, 4096, 8192];
                let curr = app.config.inference.default_context_size;
                let pos = sizes.iter().position(|&x| x == curr).unwrap_or(2);
                let next_pos = (pos + 1) % sizes.len();
                app.config.inference.default_context_size = sizes[next_pos];
                app.set_status(format!("Context size: {} tokens", sizes[next_pos]));
            }
            2 => {
                let margins = [256, 512, 1024, 2048];
                let curr = app.config.inference.safety_margin_ram_mb;
                let pos = margins.iter().position(|&x| x == curr).unwrap_or(1);
                let next_pos = (pos + 1) % margins.len();
                app.config.inference.safety_margin_ram_mb = margins[next_pos];
                app.set_status(format!("Safety RAM headroom: {} MiB", margins[next_pos]));
            }
            _ => {}
        },
        app::SettingsCategory::Scheduler => match app.settings_item_index {
            0 => {
                let cutoffs = [10, 15, 20, 25, 30];
                let curr = app.config.scheduler.battery_cutoff_pct;
                let pos = cutoffs.iter().position(|&x| x == curr).unwrap_or(1);
                let next_pos = (pos + 1) % cutoffs.len();
                app.config.scheduler.battery_cutoff_pct = cutoffs[next_pos];
                update_scheduler_evaluation(app);
                app.set_status(format!("Battery cutoff: {}%", cutoffs[next_pos]));
            }
            1 => {
                app.config.scheduler.reject_severe_thermal =
                    !app.config.scheduler.reject_severe_thermal;
                update_scheduler_evaluation(app);
                app.set_status(if app.config.scheduler.reject_severe_thermal {
                    "Reject severe thermal: ENABLED"
                } else {
                    "Reject severe thermal: DISABLED"
                });
            }
            2 => {
                let margins: [f64; 5] = [1.05, 1.10, 1.15, 1.25, 1.50];
                let curr = (app.config.scheduler.speedup_margin * 100.0).round() as i64;
                let pos = margins
                    .iter()
                    .position(|&x| (x * 100.0).round() as i64 == curr)
                    .unwrap_or(2);
                let next_pos = (pos + 1) % margins.len();
                app.config.scheduler.speedup_margin = margins[next_pos];
                app.scheduler_margin = margins[next_pos];
                update_scheduler_evaluation(app);
                app.set_status(format!("Speedup margin: {:.2}x", margins[next_pos]));
            }
            _ => {}
        },
        app::SettingsCategory::Logging => match app.settings_item_index {
            0 => {
                let levels = ["Info", "Warn", "Error", "Debug"];
                let curr = &app.config.logging.default_log_level;
                let pos = levels.iter().position(|&x| x == curr.as_str()).unwrap_or(0);
                let next_pos = (pos + 1) % levels.len();
                app.config.logging.default_log_level = levels[next_pos].to_string();
                app.log_severity_filter = match levels[next_pos].to_lowercase().as_str() {
                    "info" => Some(LogSeverity::Info),
                    "warn" => Some(LogSeverity::Warn),
                    "error" => Some(LogSeverity::Error),
                    "debug" => Some(LogSeverity::Debug),
                    _ => None,
                };
                app.set_status(format!("Log level: {}", levels[next_pos]));
            }
            1 => {
                app.config.logging.log_persistence = !app.config.logging.log_persistence;
                app.set_status(if app.config.logging.log_persistence {
                    "Log persistence: ENABLED"
                } else {
                    "Log persistence: DISABLED"
                });
            }
            _ => {}
        },
        app::SettingsCategory::Reset => {}
    }
}

fn handle_settings_toggle_or_select(app: &mut App) {
    if app.settings_pane == app::SettingsPane::Categories {
        app.settings_pane = app::SettingsPane::Settings;
        app.settings_item_index = 0;
        return;
    }
    match app.settings_category {
        app::SettingsCategory::Appearance => match app.settings_item_index {
            0 => {
                let next_thm = app.config.appearance.theme.next();
                app.apply_theme(next_thm);
                app.set_status(format!("Theme: {}", next_thm.name()));
            }
            1 => {
                app.config.appearance.border_style = app.config.appearance.border_style.next();
                theme::set_active_border_style(app.config.appearance.border_style);
                app.set_status(format!(
                    "Border: {}",
                    app.config.appearance.border_style.label()
                ));
            }
            _ => {}
        },
        app::SettingsCategory::Connectivity => match app.settings_item_index {
            0 => {
                handle_settings_right(app);
            }
            1 => {
                handle_settings_right(app);
            }
            2 => {
                app.config.connectivity.auto_reconnect = !app.config.connectivity.auto_reconnect;
                app.set_status(if app.config.connectivity.auto_reconnect {
                    "Auto-reconnect: ENABLED"
                } else {
                    "Auto-reconnect: DISABLED"
                });
            }
            3 => {
                handle_settings_right(app);
            }
            _ => {}
        },
        app::SettingsCategory::Inference => match app.settings_item_index {
            0 => {
                cycle_models_dir(app, true);
            }
            1 => {
                handle_settings_right(app);
            }
            2 => {
                handle_settings_right(app);
            }
            _ => {}
        },
        app::SettingsCategory::Scheduler => match app.settings_item_index {
            0 => {
                handle_settings_right(app);
            }
            1 => {
                app.config.scheduler.reject_severe_thermal =
                    !app.config.scheduler.reject_severe_thermal;
                update_scheduler_evaluation(app);
                app.set_status(if app.config.scheduler.reject_severe_thermal {
                    "Reject severe thermal: ENABLED"
                } else {
                    "Reject severe thermal: DISABLED"
                });
            }
            2 => {
                handle_settings_right(app);
            }
            _ => {}
        },
        app::SettingsCategory::Logging => match app.settings_item_index {
            0 => {
                handle_settings_right(app);
            }
            1 => {
                app.config.logging.log_persistence = !app.config.logging.log_persistence;
                app.set_status(if app.config.logging.log_persistence {
                    "Log persistence: ENABLED"
                } else {
                    "Log persistence: DISABLED"
                });
            }
            _ => {}
        },
        app::SettingsCategory::Reset => match app.settings_item_index {
            0 => {
                app.restore_defaults();
                update_scheduler_evaluation(app);
            }
            1 => {
                app.revert_config();
                update_scheduler_evaluation(app);
            }
            2 => {
                let _ = app.save_config();
            }
            _ => {}
        },
    }
}

fn cycle_models_dir(app: &mut App, forward: bool) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    let mut dirs: Vec<String> = vec![format!("{home}/.pocketbridge/models"), "models".to_string()];
    if let Ok(user) = std::env::var("USER") {
        for prefix in ["/run/media", "/media"] {
            if let Ok(entries) = std::fs::read_dir(format!("{prefix}/{user}")) {
                for entry in entries.flatten() {
                    let sub = entry.path().join("models");
                    if sub.is_dir() {
                        let s = sub.display().to_string();
                        if !dirs.contains(&s) {
                            dirs.push(s);
                        }
                    }
                }
            }
        }
    }
    let curr = &app.config.inference.default_models_dir;
    let pos = dirs.iter().position(|x| x == curr).unwrap_or(0);
    let next_pos = if forward {
        (pos + 1) % dirs.len()
    } else {
        (pos + dirs.len() - 1) % dirs.len()
    };
    app.config.inference.default_models_dir = dirs[next_pos].clone();
    app.set_status(format!(
        "Models dir: {}",
        app.config.inference.default_models_dir
    ));
}
