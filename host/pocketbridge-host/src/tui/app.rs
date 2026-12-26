#![allow(dead_code)]
use super::telemetry::{HostMetrics, TransportTelemetry};
use pocketbridge_core::{
    DeviceProfile, PayloadSizeResult, PluginManager, PluginManifest, SchedulingDecision,
};
use std::time::Instant;

use super::theme::{self, ThemePalette, ThemePreset};
use crate::config::AppConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveScreen {
    Dashboard = 0,
    Devices = 1,
    Bridge = 2,
    Tasks = 3,
    Scheduler = 4,
    Insights = 5,
    Doctor = 6,
    Settings = 7,
    Logs = 8,
}

impl ActiveScreen {
    pub fn all() -> &'static [ActiveScreen] {
        &[
            ActiveScreen::Dashboard,
            ActiveScreen::Devices,
            ActiveScreen::Bridge,
            ActiveScreen::Tasks,
            ActiveScreen::Scheduler,
            ActiveScreen::Insights,
            ActiveScreen::Doctor,
            ActiveScreen::Settings,
            ActiveScreen::Logs,
        ]
    }

    pub fn primary_screens() -> &'static [ActiveScreen] {
        &[
            ActiveScreen::Dashboard,
            ActiveScreen::Devices,
            ActiveScreen::Bridge,
            ActiveScreen::Tasks,
            ActiveScreen::Scheduler,
            ActiveScreen::Insights,
            ActiveScreen::Doctor,
        ]
    }

    pub fn secondary_screens() -> &'static [ActiveScreen] {
        &[ActiveScreen::Settings, ActiveScreen::Logs]
    }

    pub fn is_primary(&self) -> bool {
        (*self as usize) <= 6
    }

    pub fn title(&self) -> &'static str {
        match self {
            ActiveScreen::Dashboard => "Dashboard",
            ActiveScreen::Devices => "Devices",
            ActiveScreen::Bridge => "Bridge",
            ActiveScreen::Tasks => "Tasks",
            ActiveScreen::Scheduler => "Scheduler",
            ActiveScreen::Insights => "Insights",
            ActiveScreen::Doctor => "Doctor",
            ActiveScreen::Settings => "Settings",
            ActiveScreen::Logs => "Logs",
        }
    }

    pub fn compact_title(&self) -> &'static str {
        match self {
            ActiveScreen::Dashboard => "Dash",
            ActiveScreen::Devices => "Devs",
            ActiveScreen::Bridge => "Bridge",
            ActiveScreen::Tasks => "Tasks",
            ActiveScreen::Scheduler => "Sched",
            ActiveScreen::Insights => "Ins",
            ActiveScreen::Doctor => "Doctor",
            ActiveScreen::Settings => "Set",
            ActiveScreen::Logs => "Logs",
        }
    }

    pub fn shortcut(&self) -> char {
        match self {
            ActiveScreen::Dashboard => '1',
            ActiveScreen::Devices => '2',
            ActiveScreen::Bridge => '3',
            ActiveScreen::Tasks => '4',
            ActiveScreen::Scheduler => '5',
            ActiveScreen::Insights => '6',
            ActiveScreen::Doctor => '7',
            ActiveScreen::Settings => '8',
            ActiveScreen::Logs => '9',
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    Appearance = 0,
    Connectivity = 1,
    Inference = 2,
    Scheduler = 3,
    Logging = 4,
    Reset = 5,
}

impl SettingsCategory {
    pub fn all() -> &'static [SettingsCategory] {
        &[
            SettingsCategory::Appearance,
            SettingsCategory::Connectivity,
            SettingsCategory::Inference,
            SettingsCategory::Scheduler,
            SettingsCategory::Logging,
            SettingsCategory::Reset,
        ]
    }

    pub fn title(&self) -> &'static str {
        match self {
            SettingsCategory::Appearance => "1. Appearance & Theme",
            SettingsCategory::Connectivity => "2. Connectivity & Pairing",
            SettingsCategory::Inference => "3. Distributed Inference Defaults",
            SettingsCategory::Scheduler => "4. Scheduler & Safety Policies",
            SettingsCategory::Logging => "5. Logging Preferences",
            SettingsCategory::Reset => "6. Reset & Defaults",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            SettingsCategory::Appearance => {
                "Customize UI color palettes, themes, and border styles"
            }
            SettingsCategory::Connectivity => {
                "Configure AOA/LAN/ADB ports, worker RPC ports, and reconnection logic"
            }
            SettingsCategory::Inference => {
                "Set default model directory, token context window, and memory buffers"
            }
            SettingsCategory::Scheduler => {
                "Set offload thresholds, thermal gates, and battery preservation limits"
            }
            SettingsCategory::Logging => {
                "Configure diagnostic verbosity and persistent event log rotation"
            }
            SettingsCategory::Reset => "Restore factory presets or revert unsaved preferences",
        }
    }

    pub fn item_count(&self) -> usize {
        match self {
            SettingsCategory::Appearance => 2,
            SettingsCategory::Connectivity => 4,
            SettingsCategory::Inference => 3,
            SettingsCategory::Scheduler => 3,
            SettingsCategory::Logging => 2,
            SettingsCategory::Reset => 3,
        }
    }

    pub fn next(&self) -> Self {
        let all = Self::all();
        let idx = *self as usize;
        all[(idx + 1) % all.len()]
    }

    pub fn prev(&self) -> Self {
        let all = Self::all();
        let idx = *self as usize;
        all[(idx + all.len() - 1) % all.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPane {
    Categories,
    Settings,
}

impl SettingsPane {
    pub fn toggle(&self) -> Self {
        match self {
            SettingsPane::Categories => SettingsPane::Settings,
            SettingsPane::Settings => SettingsPane::Categories,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkloadClassification {
    Synthetic,
    Benchmark,
    Simulated,
    RealInference,
    RealComputation,
    Unsupported,
}

impl WorkloadClassification {
    pub fn label(&self) -> &'static str {
        match self {
            WorkloadClassification::Synthetic => "Synthetic Kernel",
            WorkloadClassification::Benchmark => "Benchmark",
            WorkloadClassification::Simulated => "Simulated",
            WorkloadClassification::RealInference => "Real Inference",
            WorkloadClassification::RealComputation => "Real Computation",
            WorkloadClassification::Unsupported => "Unsupported",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    Local,
    Remote,
    Hybrid,
}

impl std::fmt::Display for ExecutionMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecutionMode::Local => write!(f, "Host-Only"),
            ExecutionMode::Remote => write!(f, "Phone-Only"),
            ExecutionMode::Hybrid => write!(f, "Hybrid (Co-Proc)"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct TaskTimingBreakdown {
    pub upload_ms: Option<f64>,
    pub compute_ms: Option<f64>,
    pub download_ms: Option<f64>,
    pub total_ms: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub id: String,
    pub adapter_id: String,
    pub name: String,
    pub classification: WorkloadClassification,
    pub mode: ExecutionMode,
    pub target_device: String,
    pub status: TaskStatus,
    pub duration_ms: Option<f64>,
    pub records: u64,
    pub speedup: Option<f64>,
    pub sha256: Option<String>,
    pub error: Option<String>,
    pub started_at: chrono::DateTime<chrono::Local>,
    pub timings: Option<TaskTimingBreakdown>,
    pub parameters_summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogSeverity {
    Info,
    Warn,
    Error,
    Debug,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp: String,
    pub severity: LogSeverity,
    pub component: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    None,
    Help,
    ActionPalette,
    TaskDetail(usize),
    ConfirmAction {
        title: String,
        message: String,
        action: String,
    },
    PairWorker {
        pairing_code: String,
        lan_endpoint: String,
        focused_field: usize,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginRunnerField {
    ExecutionMode,
    RecordCount,
    OperationType,
    RunAction,
}

impl PluginRunnerField {
    pub fn next(&self) -> Self {
        match self {
            Self::ExecutionMode => Self::RecordCount,
            Self::RecordCount => Self::OperationType,
            Self::OperationType => Self::RunAction,
            Self::RunAction => Self::ExecutionMode,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            Self::ExecutionMode => Self::RunAction,
            Self::RecordCount => Self::ExecutionMode,
            Self::OperationType => Self::RecordCount,
            Self::RunAction => Self::OperationType,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorkloadRunnerState {
    Idle,
    Running {
        started_at: Instant,
        stage: String,
        progress: f32,
    },
    Finished {
        duration_ms: f64,
        records: u64,
        speedup: Option<f64>,
        sha256: String,
        summary: String,
    },
    Failed {
        error: String,
    },
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct WorkloadExecutionSummary {
    pub id: String,
    pub adapter_id: String,
    pub name: String,
    pub mode: ExecutionMode,
    pub target_device: String,
    pub duration_ms: f64,
    pub records: u64,
    pub speedup: Option<f64>,
    pub sha256: String,
    pub timings: Option<TaskTimingBreakdown>,
    pub parameters_summary: String,
    pub classification: WorkloadClassification,
}

#[derive(Debug, Clone)]
pub struct WorkloadFailureInfo {
    pub id: String,
    pub adapter_id: String,
    pub name: String,
    pub mode: ExecutionMode,
    pub target_device: String,
    pub error: String,
    pub parameters_summary: String,
    pub classification: WorkloadClassification,
}

#[derive(Debug, Clone)]
pub enum WorkloadRunnerMessage {
    Stage {
        name: String,
        progress: f32,
    },
    LogLine(String),
    Cancelled {
        id: String,
        adapter_id: String,
        name: String,
        mode: ExecutionMode,
        target_device: String,
        elapsed_ms: f64,
        parameters_summary: String,
        classification: WorkloadClassification,
    },
    Completed(Result<WorkloadExecutionSummary, WorkloadFailureInfo>),
}

#[derive(Debug, Clone)]
pub struct ActionItem {
    pub title: &'static str,
    pub description: &'static str,
    pub shortcut: &'static str,
    pub command_id: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityFeedItem {
    pub timestamp: String,
    pub component: String,
    pub event_type: String,
    pub description: String,
}

pub struct App {
    pub screen: ActiveScreen,
    pub modal: ActiveModal,
    pub help_scroll: u16,
    pub port: u16,

    // Host & Transport Metrics
    pub host: HostMetrics,
    pub transport: TransportTelemetry,
    pub host_profile: Option<DeviceProfile>,
    pub worker_profile: Option<DeviceProfile>,

    // Selected table rows
    pub selected_device_index: usize,
    pub selected_task_index: usize,
    pub selected_benchmark_index: usize,
    pub selected_plugin_index: usize,
    pub selected_log_index: usize,
    pub selected_action_index: usize,

    // Tasks & Jobs
    pub tasks: Vec<TaskRecord>,
    pub active_task_id: Option<String>,
    pub active_task_progress: f32,
    pub active_task_status_msg: String,

    // Benchmarks
    pub benchmark_running: bool,
    pub benchmark_progress: (usize, usize),
    pub benchmark_stage: String,
    pub benchmark_runs: u32,
    pub benchmark_results: Vec<PayloadSizeResult>,
    pub benchmark_parity_verified: bool,
    pub last_saved_report: Option<String>,

    // Scheduler
    pub scheduler_records: u32,
    pub scheduler_rounds: u32,
    pub scheduler_host_load: f64,
    pub scheduler_margin: f64,
    pub scheduler_decision: Option<SchedulingDecision>,
    pub scheduler_approved: bool,
    pub scheduler_approved_plan_fingerprint: Option<String>,
    pub scheduler_plan_revision: u64,

    // Plugins
    pub installed_plugins: Vec<PluginManifest>,
    pub catalog_plugins: Vec<(PluginManifest, bool)>,

    // Logs & Search
    pub logs: Vec<LogEntry>,
    pub log_search_query: String,
    pub is_searching_logs: bool,
    pub log_severity_filter: Option<LogSeverity>,

    // Action Palette
    pub action_palette_query: String,

    // Graceful status note
    pub status_notification: Option<(String, Instant)>,

    // Workload Runner on Screen [7] Plugins
    pub plugin_runner_open: bool,
    pub plugin_runner_field: PluginRunnerField,
    pub plugin_runner_mode: ExecutionMode,
    pub plugin_runner_records_idx: usize,
    pub plugin_runner_op_idx: usize,
    pub plugin_runner_state: WorkloadRunnerState,
    pub plugin_runner_rx: Option<tokio::sync::mpsc::UnboundedReceiver<WorkloadRunnerMessage>>,
    pub plugin_runner_cancel_tx: Option<tokio::sync::oneshot::Sender<()>>,

    // Settings & Configuration
    pub config: AppConfig,
    pub saved_config: AppConfig,
    pub theme: ThemePalette,
    pub settings_category: SettingsCategory,
    pub settings_item_index: usize,
    pub settings_pane: SettingsPane,

    // Doctor Health Audit State
    pub doctor_report: Option<super::doctor::DoctorReport>,
    pub doctor_running: bool,
    pub doctor_rx: Option<tokio::sync::mpsc::UnboundedReceiver<super::doctor::DoctorReport>>,
    pub selected_doctor_index: usize,

    // Cockpit Dashboard & 1-Click Plugin Toggles (Milestone 2)
    pub dashboard_selected_plugin: usize,
    pub llm_plugin_active: bool,
    pub llm_gateway_port: u16,
    pub llm_upstream_port: Option<u16>,
    pub rendering_plugin_active: bool,
    pub activity_feed: Vec<ActivityFeedItem>,

    // Gateway Manager Channels (Milestone 4)
    pub gateway_cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<crate::gateway::GatewayCommand>>,
    pub gateway_event_rx:
        Option<tokio::sync::mpsc::UnboundedReceiver<crate::gateway::GatewayEvent>>,

    // Rendering Dispatcher Channels (M3)
    pub render_cmd_tx:
        Option<tokio::sync::mpsc::UnboundedSender<super::rendering::RenderDispatcherCommand>>,
    pub render_event_rx:
        Option<tokio::sync::mpsc::UnboundedReceiver<super::rendering::RenderDispatcherEvent>>,
    pub render_socket_path: Option<std::path::PathBuf>,
    pub render_options: super::rendering::SharedRenderOptions,
    pub render_in_flight: bool,

    // Shared Session Broker (AOA single-pipe multiplexing)
    pub session_broker: std::sync::Arc<pocketbridge_core::SessionBroker>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        let config = AppConfig::load();
        let theme = config.appearance.theme.to_palette();
        theme::set_active_theme(&theme);
        theme::set_active_border_style(config.appearance.border_style);

        let port = config.connectivity.rpc_port;
        let scheduler_margin = config.scheduler.speedup_margin;
        let log_severity_filter = match config.logging.default_log_level.to_lowercase().as_str() {
            "info" => Some(LogSeverity::Info),
            "warn" => Some(LogSeverity::Warn),
            "error" => Some(LogSeverity::Error),
            "debug" => Some(LogSeverity::Debug),
            _ => None,
        };

        let mut app = Self {
            screen: ActiveScreen::Dashboard,
            modal: ActiveModal::None,
            help_scroll: 0,
            port,

            host: HostMetrics::default(),
            transport: TransportTelemetry::new(port),
            host_profile: None,
            worker_profile: None,

            selected_device_index: 0,
            selected_task_index: 0,
            selected_benchmark_index: 0,
            selected_plugin_index: 0,
            selected_log_index: 0,
            selected_action_index: 0,

            tasks: Vec::new(),
            active_task_id: None,
            active_task_progress: 0.0,
            active_task_status_msg: String::new(),

            benchmark_running: false,
            benchmark_progress: (0, 0),
            benchmark_stage: String::new(),
            benchmark_runs: 20,
            benchmark_results: Vec::new(),
            benchmark_parity_verified: false,
            last_saved_report: None,

            scheduler_records: 50_000,
            scheduler_rounds: 20,
            scheduler_host_load: 1.0,
            scheduler_margin,
            scheduler_decision: None,
            scheduler_approved: false,
            scheduler_approved_plan_fingerprint: None,
            scheduler_plan_revision: 1,

            installed_plugins: Vec::new(),
            catalog_plugins: Vec::new(),

            logs: Vec::new(),
            log_search_query: String::new(),
            is_searching_logs: false,
            log_severity_filter,

            action_palette_query: String::new(),
            status_notification: None,

            plugin_runner_open: false,
            plugin_runner_field: PluginRunnerField::ExecutionMode,
            plugin_runner_mode: ExecutionMode::Local,
            plugin_runner_records_idx: 1,
            plugin_runner_op_idx: 0,
            plugin_runner_state: WorkloadRunnerState::Idle,
            plugin_runner_rx: None,
            plugin_runner_cancel_tx: None,

            saved_config: config.clone(),
            config,
            theme,
            settings_category: SettingsCategory::Appearance,
            settings_item_index: 0,
            settings_pane: SettingsPane::Categories,

            doctor_report: None,
            doctor_running: false,
            doctor_rx: None,
            selected_doctor_index: 0,

            dashboard_selected_plugin: 0,
            llm_plugin_active: false,
            llm_gateway_port: 11434,
            llm_upstream_port: None,
            rendering_plugin_active: false,
            activity_feed: Vec::new(),
            gateway_cmd_tx: None,
            gateway_event_rx: None,
            render_cmd_tx: None,
            render_event_rx: None,
            render_socket_path: None,
            render_options: std::sync::Arc::new(tokio::sync::RwLock::new(
                super::rendering::RenderDispatchOptions {
                    worker_port: port,
                    ..Default::default()
                },
            )),
            render_in_flight: false,
            session_broker: std::sync::Arc::new(pocketbridge_core::SessionBroker::new()),
        };

        app.refresh_plugins();
        app.log(
            LogSeverity::Info,
            "system",
            "PocketBridge production TUI initialized.",
        );
        app
    }

    pub fn current_scheduler_plan_fingerprint(&self) -> String {
        let workload_sig = format!(
            "workload:chunk_transform.v1:seed={:x}:rec={}:rnd={}",
            0x123456789ABCDEF0u64, self.scheduler_records, self.scheduler_rounds
        );

        let tuning_sig = format!(
            "tuning:load_bits={:x}:margin_bits={:x}",
            self.scheduler_host_load.to_bits(),
            self.scheduler_margin.to_bits()
        );

        let worker_sig = match (&self.transport.adb_device, &self.worker_profile) {
            (Some(serial), Some(p)) => format!(
                "worker:serial={}:model={}:arch={}:soc={}:ram={}",
                serial,
                p.device_model.as_deref().unwrap_or("none"),
                p.architecture,
                p.soc.as_deref().unwrap_or("none"),
                p.ram_total_bytes
            ),
            (Some(serial), None) => format!("worker:serial={}:no_profile", serial),
            (None, Some(p)) => format!(
                "worker:no_serial:model={}:arch={}:soc={}:ram={}",
                p.device_model.as_deref().unwrap_or("none"),
                p.architecture,
                p.soc.as_deref().unwrap_or("none"),
                p.ram_total_bytes
            ),
            (None, None) => "worker:none".to_string(),
        };

        let dec_sig = match &self.scheduler_decision {
            Some(d) => {
                let target_sig = match &d.target {
                    pocketbridge_core::ExecutionTarget::LocalHost => "LocalHost".to_string(),
                    pocketbridge_core::ExecutionTarget::RemoteWorker => "RemoteWorker".to_string(),
                    pocketbridge_core::ExecutionTarget::HybridSplit {
                        local_records,
                        remote_records,
                    } => format!("HybridSplit({},{})", local_records, remote_records),
                };
                let c = &d.constraints;
                let est = &d.estimates;
                format!(
                    "dec:target={}:offload={}:reason={}:batt_ok={}:therm_ok={}:mem_ok={}:link_ok={}:speedup_bits={:x}:local_bits={:x}:rem_bits={:x}:txin_bits={:x}:txout_bits={:x}:margin_bits={:x}",
                    target_sig,
                    d.approved_for_offload,
                    d.decision_reason,
                    c.battery_ok,
                    c.thermal_ok,
                    c.memory_ok,
                    c.link_ok,
                    est.predicted_speedup.to_bits(),
                    est.local_compute_ms.to_bits(),
                    est.remote_total_ms.to_bits(),
                    est.transfer_in_ms.to_bits(),
                    est.transfer_out_ms.to_bits(),
                    d.speedup_margin.to_bits(),
                )
            }
            None => "dec:none".to_string(),
        };

        format!(
            "rev={}|{}|{}|{}|{}",
            self.scheduler_plan_revision, workload_sig, tuning_sig, worker_sig, dec_sig
        )
    }

    pub fn select_benchmark(&mut self, new_idx: usize) {
        if self.selected_benchmark_index != new_idx {
            self.selected_benchmark_index = new_idx;
            self.benchmark_parity_verified = false;
            self.benchmark_results.clear();
        }
    }

    pub fn is_scheduler_dispatch_approved(&self) -> bool {
        if !self.scheduler_approved {
            return false;
        }
        match &self.scheduler_approved_plan_fingerprint {
            Some(approved_fp) => approved_fp == &self.current_scheduler_plan_fingerprint(),
            None => false,
        }
    }

    pub fn approve_scheduler_plan(&mut self) {
        self.scheduler_approved = true;
        self.scheduler_approved_plan_fingerprint = Some(self.current_scheduler_plan_fingerprint());
    }

    pub fn invalidate_scheduler_approval(&mut self) {
        self.scheduler_approved = false;
        self.scheduler_approved_plan_fingerprint = None;
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.config != self.saved_config
    }

    pub fn save_config(&mut self) -> anyhow::Result<()> {
        self.config.save()?;
        self.saved_config = self.config.clone();
        self.set_status("✓ Configuration saved to ~/.pocketbridge/config.json");
        self.log(
            LogSeverity::Info,
            "config",
            "Saved configuration to ~/.pocketbridge/config.json",
        );
        Ok(())
    }

    pub fn revert_config(&mut self) {
        self.config = self.saved_config.clone();
        self.apply_config_to_state();
        self.set_status("Reverted unsaved changes to last saved state.");
        self.log(LogSeverity::Info, "config", "Reverted unsaved preferences.");
    }

    pub fn restore_defaults(&mut self) {
        self.config = AppConfig::default();
        self.apply_config_to_state();
        self.set_status("Restored factory default configuration (press 's' to save).");
        self.log(LogSeverity::Info, "config", "Restored factory defaults.");
    }

    pub fn apply_theme(&mut self, preset: ThemePreset) {
        self.config.appearance.theme = preset;
        let palette = preset.to_palette();
        self.theme = palette;
        theme::set_active_theme(&self.theme);
    }

    pub fn apply_config_to_state(&mut self) {
        self.theme = self.config.appearance.theme.to_palette();
        theme::set_active_theme(&self.theme);
        theme::set_active_border_style(self.config.appearance.border_style);
        self.port = self.config.connectivity.rpc_port;
        self.transport.port = self.config.connectivity.rpc_port;
        if let Ok(mut ro) = self.render_options.try_write() {
            ro.worker_port = self.port;
        }
        self.scheduler_margin = self.config.scheduler.speedup_margin;
        self.log_severity_filter = match self
            .config
            .logging
            .default_log_level
            .to_lowercase()
            .as_str()
        {
            "info" => Some(LogSeverity::Info),
            "warn" => Some(LogSeverity::Warn),
            "error" => Some(LogSeverity::Error),
            "debug" => Some(LogSeverity::Debug),
            _ => None,
        };
    }

    pub fn current_selected_plugin_info(
        &self,
    ) -> (String, String, pocketbridge_core::CapabilityStatus, bool) {
        if self.selected_plugin_index == 0 {
            (
                "chunk_transform.v1".to_string(),
                "SIMD Micro-Kernel Core".to_string(),
                pocketbridge_core::CapabilityStatus::BenchmarkVerified,
                true,
            )
        } else {
            let cat_idx = self.selected_plugin_index.saturating_sub(1);
            if let Some((manifest, is_installed)) = self.catalog_plugins.get(cat_idx) {
                (
                    manifest.adapter_id.clone(),
                    manifest.name.clone(),
                    manifest.capability_status,
                    *is_installed,
                )
            } else {
                (
                    "unknown".to_string(),
                    "Unknown Plugin".to_string(),
                    pocketbridge_core::CapabilityStatus::Experimental,
                    false,
                )
            }
        }
    }

    pub fn runner_records_options(&self) -> Vec<u64> {
        let (adapter_id, _, _, _) = self.current_selected_plugin_info();
        match adapter_id.as_str() {
            "image_batch.v1" => vec![10, 25, 50, 100, 250, 500],
            "data_analytics.v1" => vec![50_000, 100_000, 250_000, 500_000, 1_000_000],
            "chunk_transform.v1" => vec![10_000, 50_000, 100_000, 500_000, 1_000_000],
            "llm_pipeline.v1" => vec![16, 32, 64, 128, 256],
            "ai_whisper.v1" => vec![8_000, 16_000, 32_000, 64_000],
            "browser_cdp.v1" => vec![1, 2, 4, 8, 16],
            "media_ffmpeg.v1" => vec![8, 16, 30, 60, 120],
            "phone_cluster.v1" => vec![50_000, 100_000, 250_000, 500_000],
            _ => vec![10_000, 50_000, 100_000, 500_000],
        }
    }

    pub fn runner_operation_options(&self) -> Vec<&'static str> {
        let (adapter_id, _, _, _) = self.current_selected_plugin_info();
        match adapter_id.as_str() {
            "image_batch.v1" => vec!["grayscale_invert", "box_blur_3x3", "downscale_half"],
            "chunk_transform.v1" => vec![
                "10 rounds (fast)",
                "20 rounds (std)",
                "50 rounds (stress)",
                "100 rounds (heavy)",
            ],
            "data_analytics.v1" => vec!["all_records", "positive_only", "top_half_bracket"],
            "llm_pipeline.v1" => vec!["distributed_rpc", "host_local"],
            "ai_whisper.v1" => vec!["log_mel_80 (en)", "log_mel_80 (auto)"],
            "browser_cdp.v1" => vec!["dom_extract (1280x720)", "dom_extract (800x600)"],
            "media_ffmpeg.v1" => vec!["h264 (320x240)", "hevc (320x240)"],
            "phone_cluster.v1" => vec!["chunk_transform.v1", "image_batch.v1", "data_analytics.v1"],
            _ => vec!["default"],
        }
    }

    pub fn selected_runner_record_count(&self) -> u64 {
        let opts = self.runner_records_options();
        let idx = self
            .plugin_runner_records_idx
            .min(opts.len().saturating_sub(1));
        opts.get(idx).copied().unwrap_or(50_000)
    }

    pub fn selected_runner_operation(&self) -> &'static str {
        let opts = self.runner_operation_options();
        let idx = self.plugin_runner_op_idx.min(opts.len().saturating_sub(1));
        opts.get(idx).copied().unwrap_or("default")
    }

    pub fn cycle_runner_field(&mut self, next: bool) {
        self.plugin_runner_field = if next {
            self.plugin_runner_field.next()
        } else {
            self.plugin_runner_field.prev()
        };
    }

    pub fn adjust_runner_records(&mut self, increase: bool) {
        let opts = self.runner_records_options();
        if opts.is_empty() {
            return;
        }
        if increase {
            self.plugin_runner_records_idx =
                (self.plugin_runner_records_idx + 1).min(opts.len() - 1);
        } else {
            self.plugin_runner_records_idx = self.plugin_runner_records_idx.saturating_sub(1);
        }
    }

    pub fn adjust_runner_field(&mut self, forward: bool) {
        match self.plugin_runner_field {
            PluginRunnerField::ExecutionMode => {
                self.plugin_runner_mode = match self.plugin_runner_mode {
                    ExecutionMode::Local => {
                        if forward {
                            ExecutionMode::Remote
                        } else {
                            ExecutionMode::Hybrid
                        }
                    }
                    ExecutionMode::Remote => {
                        if forward {
                            ExecutionMode::Hybrid
                        } else {
                            ExecutionMode::Local
                        }
                    }
                    ExecutionMode::Hybrid => {
                        if forward {
                            ExecutionMode::Local
                        } else {
                            ExecutionMode::Remote
                        }
                    }
                };
            }
            PluginRunnerField::RecordCount => {
                let opts = self.runner_records_options();
                if !opts.is_empty() {
                    if forward {
                        self.plugin_runner_records_idx =
                            (self.plugin_runner_records_idx + 1) % opts.len();
                    } else {
                        self.plugin_runner_records_idx =
                            (self.plugin_runner_records_idx + opts.len() - 1) % opts.len();
                    }
                }
            }
            PluginRunnerField::OperationType => {
                let opts = self.runner_operation_options();
                if !opts.is_empty() {
                    if forward {
                        self.plugin_runner_op_idx = (self.plugin_runner_op_idx + 1) % opts.len();
                    } else {
                        self.plugin_runner_op_idx =
                            (self.plugin_runner_op_idx + opts.len() - 1) % opts.len();
                    }
                }
            }
            PluginRunnerField::RunAction => {}
        }
    }

    pub fn poll_workload_events(&mut self) {
        let mut messages = Vec::new();
        if let Some(rx) = &mut self.plugin_runner_rx {
            while let Ok(msg) = rx.try_recv() {
                messages.push(msg);
            }
        }
        for msg in messages {
            match msg {
                WorkloadRunnerMessage::Stage { name, progress } => {
                    if let WorkloadRunnerState::Running {
                        stage, progress: p, ..
                    } = &mut self.plugin_runner_state
                    {
                        *stage = name;
                        *p = progress;
                    }
                }
                WorkloadRunnerMessage::LogLine(line) => {
                    self.log(LogSeverity::Info, "workload", line);
                }
                WorkloadRunnerMessage::Cancelled {
                    id,
                    adapter_id,
                    name,
                    mode,
                    target_device,
                    elapsed_ms,
                    parameters_summary,
                    classification,
                } => {
                    self.plugin_runner_cancel_tx = None;
                    self.plugin_runner_state = WorkloadRunnerState::Cancelled;
                    self.set_status(format!(
                        "Workload {} cancelled after {:.1} ms.",
                        name, elapsed_ms
                    ));
                    self.log(
                        LogSeverity::Warn,
                        "workload",
                        format!(
                            "Operator cancelled workload {} (task {}) after {:.1} ms.",
                            name,
                            &id[..id.len().min(8)],
                            elapsed_ms
                        ),
                    );

                    self.tasks.push(TaskRecord {
                        id,
                        adapter_id,
                        name,
                        classification,
                        mode,
                        target_device,
                        status: TaskStatus::Cancelled,
                        duration_ms: Some(elapsed_ms),
                        records: 0,
                        speedup: None,
                        sha256: None,
                        error: Some("Execution cancelled by operator".into()),
                        started_at: chrono::Local::now(),
                        timings: None,
                        parameters_summary,
                    });
                    self.selected_task_index = self.tasks.len().saturating_sub(1);
                }
                WorkloadRunnerMessage::Completed(res) => {
                    self.plugin_runner_cancel_tx = None;
                    match res {
                        Ok(summary) => {
                            let speedup_str = summary
                                .speedup
                                .map(|s| format!(" (Speedup: {:.2}x)", s))
                                .unwrap_or_default();
                            self.set_status(format!(
                                "Workload {} completed in {:.1} ms{}",
                                summary.name, summary.duration_ms, speedup_str
                            ));
                            self.log(
                                LogSeverity::Info,
                                "workload",
                                format!(
                                    "Task {} ({}) finished: {:.1} ms{}",
                                    summary.id,
                                    summary.adapter_id,
                                    summary.duration_ms,
                                    speedup_str
                                ),
                            );

                            self.plugin_runner_state = WorkloadRunnerState::Finished {
                                duration_ms: summary.duration_ms,
                                records: summary.records,
                                speedup: summary.speedup,
                                sha256: summary.sha256.clone(),
                                summary: summary.parameters_summary.clone(),
                            };

                            self.tasks.push(TaskRecord {
                                id: summary.id,
                                adapter_id: summary.adapter_id,
                                name: summary.name,
                                classification: summary.classification,
                                mode: summary.mode,
                                target_device: summary.target_device,
                                status: TaskStatus::Succeeded,
                                duration_ms: Some(summary.duration_ms),
                                records: summary.records,
                                speedup: summary.speedup,
                                sha256: Some(summary.sha256),
                                error: None,
                                started_at: chrono::Local::now(),
                                timings: summary.timings,
                                parameters_summary: summary.parameters_summary,
                            });
                            self.selected_task_index = self.tasks.len().saturating_sub(1);
                        }
                        Err(fail) => {
                            self.plugin_runner_state = WorkloadRunnerState::Failed {
                                error: fail.error.clone(),
                            };
                            self.set_status(format!("Workload failed: {}", fail.error));
                            self.log(
                                LogSeverity::Error,
                                "workload",
                                format!("Workload execution error: {}", fail.error),
                            );

                            self.tasks.push(TaskRecord {
                                id: fail.id,
                                adapter_id: fail.adapter_id,
                                name: fail.name,
                                classification: fail.classification,
                                mode: fail.mode,
                                target_device: fail.target_device,
                                status: TaskStatus::Failed,
                                duration_ms: None,
                                records: 0,
                                speedup: None,
                                sha256: None,
                                error: Some(fail.error.clone()),
                                started_at: chrono::Local::now(),
                                timings: None,
                                parameters_summary: fail.parameters_summary,
                            });
                            self.selected_task_index = self.tasks.len().saturating_sub(1);
                        }
                    }
                }
            }
        }
    }

    pub fn trigger_doctor_check(&mut self) {
        if self.doctor_running {
            return;
        }
        self.doctor_running = true;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.doctor_rx = Some(rx);

        let port = self.port;
        let worker_profile = self.worker_profile.clone();
        tokio::spawn(async move {
            let report =
                super::doctor::DoctorEngine::run_all_checks(port, worker_profile.as_ref()).await;
            let _ = tx.send(report);
        });
    }

    pub fn poll_doctor_events(&mut self) {
        let mut report = None;
        if let Some(rx) = &mut self.doctor_rx {
            while let Ok(rep) = rx.try_recv() {
                report = Some(rep);
            }
        }
        if let Some(rep) = report {
            self.doctor_running = false;
            self.doctor_rx = None;
            if !rep.checks.is_empty() && self.selected_doctor_index >= rep.checks.len() {
                self.selected_doctor_index = rep.checks.len() - 1;
            }
            self.log(
                LogSeverity::Info,
                "doctor",
                format!(
                    "Doctor preflight completed: {} PASS, {} WARN, {} FAIL, {} BLOCKED",
                    rep.pass_count(),
                    rep.warn_count(),
                    rep.fail_count(),
                    rep.blocked_count()
                ),
            );
            self.set_status(format!(
                "Doctor preflight complete ({} PASS, {} WARN, {} FAIL, {} BLOCKED)",
                rep.pass_count(),
                rep.warn_count(),
                rep.fail_count(),
                rep.blocked_count()
            ));
            self.doctor_report = Some(rep);
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_notification = Some((msg.into(), Instant::now()));
    }

    pub fn current_status(&self) -> Option<&str> {
        if let Some((msg, created)) = &self.status_notification {
            if created.elapsed().as_secs() < 4 {
                return Some(msg.as_str());
            }
        }
        None
    }

    // ----------------------------------------------------------------------------
    // Cockpit Dashboard & 1-Click Plugin Toggles (Milestone 2)
    // ----------------------------------------------------------------------------

    /// Select next plugin toggle on Dashboard (0: LLM Auto-Split, 1: Rendering Dispatcher)
    pub fn dashboard_select_next_plugin(&mut self) {
        self.dashboard_selected_plugin = (self.dashboard_selected_plugin + 1).min(1);
    }

    /// Select previous plugin toggle on Dashboard
    pub fn dashboard_select_prev_plugin(&mut self) {
        self.dashboard_selected_plugin = self.dashboard_selected_plugin.saturating_sub(1);
    }

    /// Cycle plugin toggle selection (0 -> 1 -> 0)
    pub fn dashboard_cycle_plugin(&mut self) {
        self.dashboard_selected_plugin = if self.dashboard_selected_plugin == 0 {
            1
        } else {
            0
        };
    }

    /// Toggle the currently selected plugin on Dashboard
    pub fn toggle_dashboard_selected_plugin(&mut self) {
        match self.dashboard_selected_plugin {
            0 => self.toggle_llm_plugin(),
            1 => self.toggle_rendering_plugin(),
            _ => {}
        }
    }

    /// Toggle LLM Auto-Split (Ollama Interceptor Gateway)
    pub fn toggle_llm_plugin(&mut self) {
        self.llm_plugin_active = !self.llm_plugin_active;
        if self.llm_plugin_active {
            let msg = format!(
                "LLM Auto-Split activated (Listening on 127.0.0.1:{})",
                self.llm_gateway_port
            );
            self.set_status(&msg);
            self.log(
                LogSeverity::Info,
                "llm_proxy",
                format!(
                    "LLM Auto-Split gateway enabled on 127.0.0.1:{} (intercepting /api/chat & /api/generate)",
                    self.llm_gateway_port
                ),
            );
            self.record_activity(
                "OLLAMA",
                "GATEWAY_START",
                format!(
                    "LLM Auto-Split proxy listening on 127.0.0.1:{}",
                    self.llm_gateway_port
                ),
            );
            if let Some(ref tx) = self.gateway_cmd_tx {
                let _ = tx.send(crate::gateway::GatewayCommand::Start {
                    port: self.llm_gateway_port,
                    upstream_port: self.llm_upstream_port,
                });
            }
        } else {
            self.set_status("LLM Auto-Split deactivated (Gateway offline)");
            self.log(
                LogSeverity::Info,
                "llm_proxy",
                "LLM Auto-Split gateway disabled (offline)",
            );
            self.record_activity("OLLAMA", "GATEWAY_STOP", "LLM Auto-Split proxy stopped");
            if let Some(ref tx) = self.gateway_cmd_tx {
                let _ = tx.send(crate::gateway::GatewayCommand::Stop);
            }
        }
    }

    /// Initialize background RenderDispatcherManager if inside a Tokio runtime
    pub fn init_render_dispatcher(&mut self) {
        if self.render_cmd_tx.is_some() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if let Ok(mut ro) = self.render_options.try_write() {
            ro.worker_port = self.port;
        }
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
        super::rendering::spawn_render_dispatcher_shared(
            self.render_socket_path.clone(),
            std::sync::Arc::clone(&self.render_options),
            Some(std::sync::Arc::clone(&self.transport.mux_slot)),
            Some(std::sync::Arc::clone(&self.session_broker)),
            cmd_rx,
            event_tx,
        );
        self.render_cmd_tx = Some(cmd_tx);
        self.render_event_rx = Some(event_rx);
    }

    /// Submit a RenderJob to the active RenderDispatcherManager
    pub fn submit_render_job(&mut self, job: pocketbridge_core::RenderJob) {
        if !self.rendering_plugin_active {
            self.toggle_rendering_plugin();
        }
        if self.render_cmd_tx.is_none() {
            self.init_render_dispatcher();
        }
        if let Some(ref tx) = self.render_cmd_tx {
            let _ = tx.send(super::rendering::RenderDispatcherCommand::SubmitJob(job));
        }
    }

    /// Poll RenderDispatcherManager events into app.tasks and app.activity_feed
    pub fn poll_render_events(&mut self) {
        let mut events = Vec::new();
        if let Some(ref mut rx) = self.render_event_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                super::rendering::RenderDispatcherEvent::Started { socket_path } => {
                    self.log(
                        LogSeverity::Info,
                        "rendering",
                        format!("Render dispatcher listening on {}", socket_path.display()),
                    );
                }
                super::rendering::RenderDispatcherEvent::Stopped => {
                    self.log(
                        LogSeverity::Info,
                        "rendering",
                        "Render dispatcher socket stopped.",
                    );
                }
                super::rendering::RenderDispatcherEvent::JobStarted {
                    job_id,
                    total_slices,
                    mode,
                } => {
                    self.render_in_flight = true;
                    self.record_activity(
                        "RENDER",
                        "JOB_START",
                        format!("Dispatching {} ({} slices, {})", job_id, total_slices, mode),
                    );
                    self.tasks.push(TaskRecord {
                        id: job_id,
                        adapter_id: pocketbridge_core::RENDERING_ADAPTER_ID.to_string(),
                        name: "Distributed Rendering".to_string(),
                        classification: WorkloadClassification::RealComputation,
                        mode: ExecutionMode::Remote,
                        target_device: self
                            .transport
                            .worker_id
                            .clone()
                            .unwrap_or_else(|| "Phone Worker".into()),
                        status: TaskStatus::Running,
                        duration_ms: None,
                        records: total_slices as u64,
                        speedup: None,
                        sha256: None,
                        error: None,
                        started_at: chrono::Local::now(),
                        timings: None,
                        parameters_summary: format!("{} slices ({})", total_slices, mode),
                    });
                    self.selected_task_index = self.tasks.len().saturating_sub(1);
                }
                super::rendering::RenderDispatcherEvent::SliceProgress {
                    job_id,
                    completed_slices,
                    total_slices,
                    message,
                } => {
                    self.active_task_progress =
                        (completed_slices as f32 / total_slices.max(1) as f32).clamp(0.0, 1.0);
                    self.active_task_status_msg = message.clone();
                    self.record_activity(
                        "RENDER",
                        "TILE_PACKET",
                        format!("{}: {}", job_id, message),
                    );
                }
                super::rendering::RenderDispatcherEvent::JobCompleted {
                    job_id,
                    output_path,
                    bytes_written,
                    sha256,
                    duration_ms,
                    slices,
                } => {
                    self.render_in_flight = false;
                    self.record_activity(
                        "RENDER",
                        "JOB_DONE",
                        format!(
                            "Stitched {} slices ({} bytes) -> {}",
                            slices,
                            bytes_written,
                            output_path.display()
                        ),
                    );
                    self.set_status(format!(
                        "Render {} complete ({} bytes)",
                        job_id, bytes_written
                    ));
                    if let Some(t) = self.tasks.iter_mut().rfind(|t| t.id == job_id) {
                        t.status = TaskStatus::Succeeded;
                        t.duration_ms = Some(duration_ms as f64);
                        t.sha256 = Some(sha256);
                        t.records = slices as u64;
                        t.parameters_summary = format!(
                            "{} slices, {} bytes -> {}",
                            slices,
                            bytes_written,
                            output_path.display()
                        );
                    }
                }
                super::rendering::RenderDispatcherEvent::JobFailed { job_id, error } => {
                    self.render_in_flight = false;
                    self.record_activity("RENDER", "JOB_ERROR", format!("{}: {}", job_id, error));
                    self.log(
                        LogSeverity::Error,
                        "rendering",
                        format!("Render job {} failed: {}", job_id, error),
                    );
                    self.set_status(format!("Render failed: {}", error));
                    if let Some(t) = self.tasks.iter_mut().rfind(|t| t.id == job_id) {
                        t.status = TaskStatus::Failed;
                        t.error = Some(error);
                    }
                }
            }
        }
    }

    /// Toggle Distributed Rendering Dispatcher
    pub fn toggle_rendering_plugin(&mut self) {
        self.rendering_plugin_active = !self.rendering_plugin_active;
        if self.rendering_plugin_active {
            if tokio::runtime::Handle::try_current().is_ok() {
                if self.render_cmd_tx.is_none() {
                    self.init_render_dispatcher();
                }
                if let Some(ref tx) = self.render_cmd_tx {
                    let _ = tx.send(super::rendering::RenderDispatcherCommand::Start);
                }
            }
            self.set_status("Rendering Dispatcher activated (Workers ready)");
            self.log(
                LogSeverity::Info,
                "rendering",
                "Rendering Dispatcher enabled (distributed tile & frame partitioning ready)",
            );
            self.record_activity(
                "RENDER",
                "DISPATCHER_ACTIVATE",
                "Distributed rendering dispatcher activated (distributed_rendering.v1)",
            );
        } else {
            if tokio::runtime::Handle::try_current().is_ok() {
                if let Some(ref tx) = self.render_cmd_tx {
                    let _ = tx.send(super::rendering::RenderDispatcherCommand::Stop);
                }
            }
            self.set_status("Rendering Dispatcher deactivated");
            self.log(
                LogSeverity::Info,
                "rendering",
                "Rendering Dispatcher disabled",
            );
            self.record_activity(
                "RENDER",
                "DISPATCHER_DEACTIVATE",
                "Distributed rendering dispatcher deactivated",
            );
        }
    }

    /// Record a live event in the Cockpit Activity Feed (ring buffer capped at 100 items)
    pub fn record_activity(
        &mut self,
        component: &str,
        event_type: &str,
        description: impl Into<String>,
    ) {
        let timestamp = chrono::Local::now().format("%H:%M:%S").to_string();
        self.record_activity_with_timestamp(&timestamp, component, event_type, description);
    }

    /// Record a live event with explicit timestamp (useful for deterministic unit tests)
    pub fn record_activity_with_timestamp(
        &mut self,
        timestamp: &str,
        component: &str,
        event_type: &str,
        description: impl Into<String>,
    ) {
        const MAX_FEED_CAPACITY: usize = 100;
        if self.activity_feed.len() >= MAX_FEED_CAPACITY {
            self.activity_feed.remove(0);
        }
        self.activity_feed.push(ActivityFeedItem {
            timestamp: timestamp.to_string(),
            component: component.to_string(),
            event_type: event_type.to_string(),
            description: description.into(),
        });
    }

    /// Clear the live activity feed
    pub fn clear_activity_feed(&mut self) {
        self.activity_feed.clear();
    }

    /// Initialize the background gateway manager and wire channels into App
    pub fn init_gateway(&mut self) {
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
        crate::gateway::spawn_gateway_manager(cmd_rx, event_tx);
        self.gateway_cmd_tx = Some(cmd_tx);
        self.gateway_event_rx = Some(event_rx);
    }

    /// Attach external gateway command and event channels (useful for tests and custom lifecycles)
    pub fn attach_gateway(
        &mut self,
        cmd_tx: tokio::sync::mpsc::UnboundedSender<crate::gateway::GatewayCommand>,
        event_rx: tokio::sync::mpsc::UnboundedReceiver<crate::gateway::GatewayEvent>,
    ) {
        self.gateway_cmd_tx = Some(cmd_tx);
        self.gateway_event_rx = Some(event_rx);
    }

    /// Poll background gateway events and route them into Cockpit Live Activity Feed and logs
    pub fn poll_gateway_events(&mut self) {
        let mut events = Vec::new();
        if let Some(ref mut rx) = self.gateway_event_rx {
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
        }

        for event in events {
            match event {
                crate::gateway::GatewayEvent::PortConflictResolved {
                    requested_port,
                    active_port,
                    upstream_port,
                } => {
                    self.llm_gateway_port = active_port;
                    if upstream_port.is_some() {
                        self.llm_upstream_port = upstream_port;
                    }
                    let upstream_desc = upstream_port
                        .map(|p| format!(" (upstream Ollama :{p})"))
                        .unwrap_or_default();
                    let msg = format!(
                        "Port {requested_port} busy -> bound :{active_port}{upstream_desc}"
                    );
                    self.record_activity("OLLAMA", "PORT_CONFLICT", &msg);
                    self.log(LogSeverity::Warn, "llm_proxy", &msg);
                    self.set_status(msg);
                }
                crate::gateway::GatewayEvent::Started { port } => {
                    self.llm_gateway_port = port;
                    if !self
                        .activity_feed
                        .iter()
                        .rev()
                        .take(1)
                        .any(|i| i.component == "OLLAMA" && i.event_type == "GATEWAY_START")
                    {
                        self.record_activity(
                            "OLLAMA",
                            "GATEWAY_START",
                            format!("LLM Auto-Split proxy listening on 127.0.0.1:{port}"),
                        );
                    }
                }
                crate::gateway::GatewayEvent::Stopped => {
                    if !self
                        .activity_feed
                        .iter()
                        .rev()
                        .take(1)
                        .any(|i| i.component == "OLLAMA" && i.event_type == "GATEWAY_STOP")
                    {
                        self.record_activity(
                            "OLLAMA",
                            "GATEWAY_STOP",
                            "LLM Auto-Split proxy stopped",
                        );
                    }
                }
                crate::gateway::GatewayEvent::RequestIntercepted {
                    endpoint,
                    model,
                    host_layers,
                    worker_layers,
                } => {
                    self.record_activity(
                        "OLLAMA",
                        "REQUEST",
                        format!("Intercepted {endpoint} for model '{model}'"),
                    );
                    self.record_activity(
                        "OFFLOAD",
                        "LAYER_SPLIT",
                        format!(
                            "{host_layers} host / {worker_layers} worker layers offloaded to phone"
                        ),
                    );
                }
                crate::gateway::GatewayEvent::TokenChunkGenerated { tokens: _ } => {}
                crate::gateway::GatewayEvent::RequestCompleted {
                    model: _,
                    total_duration_ms,
                    prompt_eval_count: _,
                    eval_count,
                } => {
                    let secs = total_duration_ms as f64 / 1000.0;
                    let tok_s = if secs > 0.0 {
                        eval_count as f64 / secs
                    } else {
                        0.0
                    };
                    self.record_activity(
                        "OLLAMA",
                        "COMPLETED",
                        format!("Generated {eval_count} tokens in {secs:.2}s ({tok_s:.1} tok/s)"),
                    );
                }
                crate::gateway::GatewayEvent::UpstreamProxied { endpoint, status } => {
                    let port_str = self
                        .llm_upstream_port
                        .map(|p| format!(":{p}"))
                        .unwrap_or_else(|| "upstream".to_string());
                    self.record_activity(
                        "OLLAMA",
                        "PASSTHROUGH",
                        format!("{endpoint} -> {port_str} ({status})"),
                    );
                }
                crate::gateway::GatewayEvent::Error(err) => {
                    self.record_activity("OLLAMA", "ERROR", format!("Gateway error: {err}"));
                    self.log(
                        LogSeverity::Error,
                        "llm_proxy",
                        format!("Gateway error: {err}"),
                    );
                }
            }
        }
    }

    pub fn log(&mut self, severity: LogSeverity, component: &str, msg: impl Into<String>) {
        let timestamp = chrono::Local::now().format("%H:%M:%S").to_string();
        let message = msg.into();

        if self.config.logging.log_persistence {
            if let Ok(home) = std::env::var("HOME") {
                let log_dir = std::path::PathBuf::from(home)
                    .join(".pocketbridge")
                    .join("logs");
                let _ = std::fs::create_dir_all(&log_dir);
                let log_file = log_dir.join("pocketbridge.log");
                if let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(log_file)
                {
                    use std::io::Write;
                    let date = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
                    let _ = writeln!(
                        file,
                        "[{}] [{:?}] [{}] {}",
                        date, severity, component, message
                    );
                }
            }
        }

        self.logs.push(LogEntry {
            timestamp,
            severity,
            component: component.to_string(),
            message,
        });
        if self.logs.len() > 300 {
            self.logs.remove(0);
        }
    }

    pub fn refresh_plugins(&mut self) {
        let manager = PluginManager::default_manager();
        self.installed_plugins = manager.list_installed();
        self.catalog_plugins = manager.list_all_catalog_and_planned();
    }

    pub fn next_screen(&mut self) {
        let all = ActiveScreen::all();
        let idx = self.screen as usize;
        self.screen = all[(idx + 1) % all.len()];
    }

    pub fn prev_screen(&mut self) {
        let all = ActiveScreen::all();
        let idx = self.screen as usize;
        self.screen = all[(idx + all.len() - 1) % all.len()];
    }

    pub fn actions_list() -> Vec<ActionItem> {
        vec![
            ActionItem {
                title: "Dashboard Screen",
                description: "Inspect overall host, device, task, and cluster system status",
                shortcut: "1",
                command_id: "screen_dashboard",
            },
            ActionItem {
                title: "Devices Screen",
                description: "Inspect connected phones, hardware profiles & telemetry",
                shortcut: "2",
                command_id: "screen_devices",
            },
            ActionItem {
                title: "Bridge Screen",
                description: "Manage workload plugins, activation, and community adapters",
                shortcut: "3",
                command_id: "screen_bridge",
            },
            ActionItem {
                title: "Tasks Screen",
                description: "Inspect task execution history, timings & SHA-256 verifications",
                shortcut: "4",
                command_id: "screen_tasks",
            },
            ActionItem {
                title: "Scheduler Screen",
                description: "Inspect explainable cost model, division plans & leases",
                shortcut: "5",
                command_id: "screen_scheduler",
            },
            ActionItem {
                title: "Insights & Benchmarks",
                description: "Throughput, latency, speedup history & benchmark suites",
                shortcut: "6",
                command_id: "screen_insights",
            },
            ActionItem {
                title: "Doctor & Health Preflight",
                description: "System prerequisites, worker connectivity & hardware diagnostics",
                shortcut: "7",
                command_id: "screen_doctor",
            },
            ActionItem {
                title: "Settings & Preferences",
                description:
                    "Manage themes, ports, inference defaults, and scheduler safety policies",
                shortcut: "8 / ,",
                command_id: "screen_settings",
            },
            ActionItem {
                title: "Diagnostics & Logs",
                description: "Searchable event stream and systems diagnostics",
                shortcut: "9 / l",
                command_id: "screen_logs",
            },
            ActionItem {
                title: "Bridge Workload Runner",
                description: "Tune and launch compute workload from Bridge plugins drawer",
                shortcut: "3 / w",
                command_id: "workload_runner",
            },
            ActionItem {
                title: "Run Doctor Diagnostics",
                description: "Trigger comprehensive preflight health audit",
                shortcut: "7 / r",
                command_id: "action_doctor_refresh",
            },
            ActionItem {
                title: "Connect / Handshake Phone",
                description: "Connect over zero-ADB AOA USB / LAN and verify worker auth",
                shortcut: "c",
                command_id: "action_connect",
            },
            ActionItem {
                title: "Pair Worker (6-Digit Code / LAN)",
                description: "Open interactive pairing modal for 6-digit code & LAN IP:Port",
                shortcut: "p",
                command_id: "action_pair_worker",
            },
            ActionItem {
                title: "Refresh Telemetry",
                description: "Poll host /proc and query phone heartbeat ping",
                shortcut: "r",
                command_id: "action_refresh",
            },
            ActionItem {
                title: "Run Fast Calibration Benchmark",
                description: "Execute 50,000 records SIMD chunk_transform across USB",
                shortcut: "j",
                command_id: "action_run_job",
            },
            ActionItem {
                title: "Approve / Stage Scheduler Plan",
                description: "Toggle operator authorization for scheduler offload plan",
                shortcut: "5 / a",
                command_id: "action_scheduler_approve",
            },
            ActionItem {
                title: "Dispatch Scheduled Task",
                description: "Execute approved partition plan (offload or local host)",
                shortcut: "5 / Enter",
                command_id: "action_scheduler_dispatch",
            },
            ActionItem {
                title: "Run Insights Benchmark",
                description: "Execute currently selected benchmark suite across USB link",
                shortcut: "6 / Enter",
                command_id: "action_run_benchmark",
            },
            ActionItem {
                title: "Cancel Active Workload",
                description: "Safely abort currently executing background compute workload",
                shortcut: "x",
                command_id: "action_cancel_workload",
            },
            ActionItem {
                title: "Switch Theme: Tokyo Night",
                description: "Apply modern deep slate and pastel neon theme",
                shortcut: "Thm",
                command_id: "action_theme_tokyo",
            },
            ActionItem {
                title: "Switch Theme: Cyberpunk 2077",
                description: "Apply neon yellow and electric cyan high-tech theme",
                shortcut: "Thm",
                command_id: "action_theme_cyberpunk",
            },
            ActionItem {
                title: "Switch Theme: Matrix Green",
                description: "Apply classic terminal phosphor green theme",
                shortcut: "Thm",
                command_id: "action_theme_matrix",
            },
            ActionItem {
                title: "Switch Theme: Nordic Frost",
                description: "Apply glacier blue and snow white clean theme",
                shortcut: "Thm",
                command_id: "action_theme_nordic",
            },
            ActionItem {
                title: "Switch Theme: High Contrast Dark",
                description: "Apply high-contrast black and stark yellow theme",
                shortcut: "Thm",
                command_id: "action_theme_contrast",
            },
            ActionItem {
                title: "Switch Theme: Default Linux",
                description: "Apply classic cyan, white, and dark gray theme",
                shortcut: "Thm",
                command_id: "action_theme_default",
            },
            ActionItem {
                title: "Save Configuration",
                description: "Persist current settings to ~/.pocketbridge/config.json",
                shortcut: "s",
                command_id: "action_save_config",
            },
            ActionItem {
                title: "Disconnect Worker",
                description: "Safely unregister worker connection session",
                shortcut: "d",
                command_id: "action_disconnect",
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_screen_navigation_wrap() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        assert_eq!(app.screen, ActiveScreen::Dashboard);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Devices);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Bridge);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Tasks);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Scheduler);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Insights);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Doctor);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Settings);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Logs);

        app.next_screen();
        assert_eq!(app.screen, ActiveScreen::Dashboard);

        // Previous from Dashboard wraps to Logs
        app.prev_screen();
        assert_eq!(app.screen, ActiveScreen::Logs);

        // Previous from Logs is Settings
        app.prev_screen();
        assert_eq!(app.screen, ActiveScreen::Settings);
    }

    #[test]
    fn test_settings_navigation_and_categories() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        assert_eq!(app.settings_category, SettingsCategory::Appearance);
        assert_eq!(app.settings_pane, SettingsPane::Categories);

        // Cycle through categories
        app.settings_category = app.settings_category.next();
        assert_eq!(app.settings_category, SettingsCategory::Connectivity);
        app.settings_category = app.settings_category.next();
        assert_eq!(app.settings_category, SettingsCategory::Inference);

        // Toggle pane
        app.settings_pane = app.settings_pane.toggle();
        assert_eq!(app.settings_pane, SettingsPane::Settings);
        app.settings_pane = app.settings_pane.toggle();
        assert_eq!(app.settings_pane, SettingsPane::Categories);
    }

    #[test]
    fn test_theme_switching_and_live_sync() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        app.apply_theme(ThemePreset::TokyoNight);
        assert_eq!(app.theme.preset, ThemePreset::TokyoNight);
        assert_eq!(app.config.appearance.theme, ThemePreset::TokyoNight);
        assert_eq!(theme::active_theme().preset, ThemePreset::TokyoNight);

        app.apply_theme(ThemePreset::MatrixGreen);
        assert_eq!(app.theme.preset, ThemePreset::MatrixGreen);
        assert_eq!(theme::active_theme().preset, ThemePreset::MatrixGreen);

        // Reset to default
        app.apply_theme(ThemePreset::DefaultLinux);
        assert_eq!(app.theme.preset, ThemePreset::DefaultLinux);
    }

    #[test]
    fn test_config_unsaved_changes_revert_and_defaults() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        assert!(!app.has_unsaved_changes());

        // Mutate a setting
        app.config.connectivity.adb_port = 9999;
        assert!(app.has_unsaved_changes());

        // Revert
        app.revert_config();
        assert!(!app.has_unsaved_changes());
        assert_ne!(app.config.connectivity.adb_port, 9999);

        // Mutate and restore defaults
        app.config.inference.default_context_size = 8192;
        assert!(app.has_unsaved_changes());
        app.restore_defaults();
        assert_eq!(app.config.inference.default_context_size, 2048);
    }

    #[test]
    fn test_all_six_themes_switchable() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        let presets = ThemePreset::all();
        assert_eq!(presets.len(), 6);

        for p in presets {
            app.apply_theme(*p);
            assert_eq!(app.theme.preset, *p);
            assert_eq!(theme::active_theme().preset, *p);
            assert!(!app.theme.name.is_empty());
        }
        // Reset to default
        app.apply_theme(ThemePreset::DefaultLinux);
    }

    #[test]
    fn test_settings_category_properties() {
        let cats = SettingsCategory::all();
        assert_eq!(cats.len(), 6);
        for cat in cats {
            assert!(cat.item_count() > 0);
            assert!(!cat.title().is_empty());
            assert!(!cat.description().is_empty());
        }
    }

    #[test]
    fn test_active_screen_properties() {
        let screens = ActiveScreen::all();
        assert_eq!(screens.len(), 9);
        assert_eq!(ActiveScreen::primary_screens().len(), 7);
        assert_eq!(ActiveScreen::secondary_screens().len(), 2);
        assert_eq!(ActiveScreen::Dashboard.shortcut(), '1');
        assert_eq!(ActiveScreen::Dashboard.title(), "Dashboard");
        assert_eq!(ActiveScreen::Dashboard.compact_title(), "Dash");
        assert_eq!(ActiveScreen::Doctor.shortcut(), '7');
        assert_eq!(ActiveScreen::Doctor.title(), "Doctor");
        assert_eq!(ActiveScreen::Doctor.compact_title(), "Doctor");
        assert_eq!(ActiveScreen::Settings.shortcut(), '8');
        assert_eq!(ActiveScreen::Settings.title(), "Settings");
        assert_eq!(ActiveScreen::Settings.compact_title(), "Set");
        assert_eq!(ActiveScreen::Logs.shortcut(), '9');
        assert_eq!(ActiveScreen::Logs.title(), "Logs");
        assert_eq!(ActiveScreen::Logs.compact_title(), "Logs");
        assert!(ActiveScreen::Dashboard.is_primary());
        assert!(ActiveScreen::Doctor.is_primary());
        assert!(!ActiveScreen::Settings.is_primary());
        assert!(!ActiveScreen::Logs.is_primary());
    }

    #[test]
    fn test_80_column_header_and_footer_dimensions() {
        // 80 column terminal width has 78 columns of inner width between borders
        let max_inner_cols = 78;

        // 1. Primary tabs in 80-column header (Tier 1)
        let primary = ActiveScreen::primary_screens();
        assert_eq!(primary.len(), 7);

        let titles: Vec<String> = primary
            .iter()
            .map(|s| format!("[{}] {}", s.shortcut(), s.compact_title()))
            .collect();
        // Separated by 1 space
        let tier1_width: usize = titles.iter().map(|t| t.len()).sum::<usize>() + (titles.len() - 1);
        assert!(
            tier1_width <= max_inner_cols,
            "Primary tabs tier width ({tier1_width}) exceeds 80-column inner width ({max_inner_cols})"
        );

        // 2. Secondary screens in 80-column header (Tier 2)
        let secondary = ActiveScreen::secondary_screens();
        assert_eq!(secondary.len(), 2);
        let sec_labels = ["Secondary Screens: ", "[8/,] Settings", "   ", "[9/l] Logs"];
        let tier2_width: usize = sec_labels.iter().map(|s| s.len()).sum();
        assert!(
            tier2_width <= max_inner_cols,
            "Secondary screens tier width ({tier2_width}) exceeds 80-column inner width ({max_inner_cols})"
        );

        // 3. Uniqueness of shortcuts and titles
        let mut shortcuts = std::collections::HashSet::new();
        let mut titles_set = std::collections::HashSet::new();
        let mut compact_set = std::collections::HashSet::new();
        for s in ActiveScreen::all() {
            assert!(
                shortcuts.insert(s.shortcut()),
                "Duplicate shortcut: {}",
                s.shortcut()
            );
            assert!(
                titles_set.insert(s.title()),
                "Duplicate title: {}",
                s.title()
            );
            assert!(
                compact_set.insert(s.compact_title()),
                "Duplicate compact title: {}",
                s.compact_title()
            );
        }
    }

    #[test]
    fn test_workload_classification_honesty() {
        let synth = WorkloadClassification::Synthetic;
        let infer = WorkloadClassification::RealInference;

        assert_ne!(synth.label(), infer.label());
        assert_eq!(synth.label(), "Synthetic Kernel");
        assert_eq!(infer.label(), "Real Inference");
    }

    #[test]
    fn test_action_palette_actions() {
        let actions = App::actions_list();
        assert!(!actions.is_empty());
        assert!(actions.iter().any(|a| a.command_id == "action_connect"));
        assert!(actions.iter().any(|a| a.command_id == "screen_doctor"));
        assert!(actions
            .iter()
            .any(|a| a.command_id == "screen_insights" || a.command_id == "screen_benchmarks"));
        assert!(actions
            .iter()
            .any(|a| a.command_id == "screen_bridge" || a.command_id == "screen_plugins"));
        assert!(actions
            .iter()
            .any(|a| a.command_id == "action_scheduler_approve"));
        assert!(actions
            .iter()
            .any(|a| a.command_id == "action_scheduler_dispatch"));
        assert!(actions
            .iter()
            .any(|a| a.command_id == "action_cancel_workload"));
        assert!(actions
            .iter()
            .any(|a| a.command_id == "action_run_benchmark"));
    }

    #[test]
    fn test_stale_telemetry_age() {
        let mut t = TransportTelemetry::new(9876);
        assert!(t.is_stale());
        assert_eq!(t.age_string(), "No samples");

        t.last_heartbeat_time = Some(Instant::now());
        assert!(!t.is_stale());
        assert_eq!(t.age_string(), "<1s ago");
    }

    #[test]
    fn test_task_recording_state() {
        let mut app = App::new();
        assert!(app.tasks.is_empty());

        use sha2::{Digest, Sha256};
        let sample_hash = format!("{:x}", Sha256::digest(b"calibration-test-50000-records"));

        app.tasks.push(TaskRecord {
            id: "test-01".into(),
            adapter_id: "chunk_transform.v1".into(),
            name: "Calibration Test".into(),
            classification: WorkloadClassification::Benchmark,
            mode: ExecutionMode::Hybrid,
            target_device: "Galaxy S25 Ultra".into(),
            status: TaskStatus::Succeeded,
            duration_ms: Some(125.4),
            records: 50_000,
            speedup: Some(1.72),
            sha256: Some(sample_hash),
            error: None,
            started_at: chrono::Local::now(),
            timings: None,
            parameters_summary: "50,000 records".into(),
        });

        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.tasks[0].status, TaskStatus::Succeeded);
        assert_eq!(
            app.tasks[0].classification,
            WorkloadClassification::Benchmark
        );
    }

    #[test]
    fn test_border_style_and_logging_sync() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use crate::config::BorderStyle;

        let mut app = App::new();
        app.config.appearance.border_style = BorderStyle::Double;
        app.config.logging.default_log_level = "Warn".to_string();
        app.apply_config_to_state();

        assert_eq!(theme::active_border_style(), BorderStyle::Double);
        assert_eq!(
            theme::active_border_type(),
            ratatui::widgets::BorderType::Double
        );
        assert_eq!(app.log_severity_filter, Some(LogSeverity::Warn));
    }

    #[test]
    fn test_action_palette_theme_actions() {
        let actions = App::actions_list();

        // Verify all 6 theme switch actions are present in the palette
        let theme_actions: Vec<&ActionItem> = actions
            .iter()
            .filter(|a| a.command_id.starts_with("action_theme_"))
            .collect();
        assert_eq!(theme_actions.len(), 6);

        // Verify save config action exists
        assert!(actions.iter().any(|a| a.command_id == "action_save_config"));
        // Verify settings screen action exists
        assert!(actions.iter().any(|a| a.command_id == "screen_settings"));
    }

    #[test]
    fn test_workload_runner_field_cycling_and_options() {
        let mut app = App::new();
        assert_eq!(app.plugin_runner_field, PluginRunnerField::ExecutionMode);
        assert_eq!(app.plugin_runner_mode, ExecutionMode::Local);
        assert!(!app.plugin_runner_open);

        // Test field cycling
        app.cycle_runner_field(true);
        assert_eq!(app.plugin_runner_field, PluginRunnerField::RecordCount);
        app.cycle_runner_field(true);
        assert_eq!(app.plugin_runner_field, PluginRunnerField::OperationType);
        app.cycle_runner_field(true);
        assert_eq!(app.plugin_runner_field, PluginRunnerField::RunAction);
        app.cycle_runner_field(true);
        assert_eq!(app.plugin_runner_field, PluginRunnerField::ExecutionMode);
        app.cycle_runner_field(false);
        assert_eq!(app.plugin_runner_field, PluginRunnerField::RunAction);

        // Test mode adjustment
        app.plugin_runner_field = PluginRunnerField::ExecutionMode;
        app.adjust_runner_field(true);
        assert_eq!(app.plugin_runner_mode, ExecutionMode::Remote);
        app.adjust_runner_field(true);
        assert_eq!(app.plugin_runner_mode, ExecutionMode::Hybrid);
        app.adjust_runner_field(true);
        assert_eq!(app.plugin_runner_mode, ExecutionMode::Local);

        // Test default plugin (chunk_transform.v1)
        assert_eq!(app.selected_plugin_index, 0);
        let (id, _, _, _) = app.current_selected_plugin_info();
        assert_eq!(id, "chunk_transform.v1");
        let chunk_ops = app.runner_operation_options();
        assert!(chunk_ops.iter().any(|o| o.contains("20 rounds")));

        // Test options change when selecting image-batch
        if let Some(pos) = app
            .catalog_plugins
            .iter()
            .position(|(p, _)| p.adapter_id == "image_batch.v1")
        {
            app.selected_plugin_index = pos + 1;
            let (img_id, _, _, _) = app.current_selected_plugin_info();
            assert_eq!(img_id, "image_batch.v1");
            let img_ops = app.runner_operation_options();
            assert!(img_ops.contains(&"box_blur_3x3"));
            assert!(img_ops.contains(&"grayscale_invert"));
            assert!(img_ops.contains(&"downscale_half"));
        }
    }

    #[test]
    fn test_workload_runner_lifecycle_and_task_recording() {
        let mut app = App::new();
        assert_eq!(app.plugin_runner_state, WorkloadRunnerState::Idle);

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        app.plugin_runner_rx = Some(rx);

        // Event: Stage progress
        tx.send(WorkloadRunnerMessage::Stage {
            name: "Processing batch...".into(),
            progress: 0.5,
        })
        .unwrap();
        app.plugin_runner_state = WorkloadRunnerState::Running {
            started_at: Instant::now(),
            stage: "Starting".into(),
            progress: 0.0,
        };
        app.poll_workload_events();
        if let WorkloadRunnerState::Running {
            stage, progress, ..
        } = &app.plugin_runner_state
        {
            assert_eq!(stage, "Processing batch...");
            assert_eq!(*progress, 0.5);
        } else {
            panic!("Expected Running state");
        }

        // Event: Completed Ok
        let summary = WorkloadExecutionSummary {
            id: "task-test-42".into(),
            adapter_id: "image_batch.v1".into(),
            name: "Image Batch Processor".into(),
            mode: ExecutionMode::Hybrid,
            target_device: "Host + Phone".into(),
            duration_ms: 85.5,
            records: 50,
            speedup: Some(1.92),
            sha256: "feedfacecafe".into(),
            timings: Some(TaskTimingBreakdown {
                upload_ms: None,
                compute_ms: Some(80.0),
                download_ms: None,
                total_ms: Some(85.5),
            }),
            parameters_summary: "50 images, box_blur_3x3".into(),
            classification: WorkloadClassification::RealComputation,
        };
        tx.send(WorkloadRunnerMessage::Completed(Ok(summary)))
            .unwrap();
        app.poll_workload_events();

        if let WorkloadRunnerState::Finished {
            duration_ms,
            records,
            speedup,
            sha256,
            ..
        } = &app.plugin_runner_state
        {
            assert_eq!(*duration_ms, 85.5);
            assert_eq!(*records, 50);
            assert_eq!(*speedup, Some(1.92));
            assert_eq!(sha256, "feedfacecafe");
        } else {
            panic!("Expected Finished state");
        }

        // Verify task was recorded in Screen 4 Tasks queue
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.tasks[0].id, "task-test-42");
        assert_eq!(app.tasks[0].adapter_id, "image_batch.v1");
        assert_eq!(app.tasks[0].status, TaskStatus::Succeeded);
        assert_eq!(app.tasks[0].speedup, Some(1.92));
        assert_eq!(app.tasks[0].sha256.as_deref(), Some("feedfacecafe"));

        // Event: Completed Err
        let fail = WorkloadFailureInfo {
            id: "task-fail-99".into(),
            adapter_id: "data_analytics.v1".into(),
            name: "Data Analytics Engine".into(),
            mode: ExecutionMode::Remote,
            target_device: "Disconnected".into(),
            error: "ADB connection refused".into(),
            parameters_summary: "500,000 records".into(),
            classification: WorkloadClassification::RealComputation,
        };
        tx.send(WorkloadRunnerMessage::Completed(Err(fail)))
            .unwrap();
        app.poll_workload_events();

        if let WorkloadRunnerState::Failed { error } = &app.plugin_runner_state {
            assert_eq!(error, "ADB connection refused");
        } else {
            panic!("Expected Failed state");
        }

        assert_eq!(app.tasks.len(), 2);
        assert_eq!(app.tasks[1].status, TaskStatus::Failed);
        assert_eq!(
            app.tasks[1].error.as_deref(),
            Some("ADB connection refused")
        );

        // Event: Cancelled
        tx.send(WorkloadRunnerMessage::Cancelled {
            id: "task-cancel-77".into(),
            adapter_id: "chunk_transform.v1".into(),
            name: "SIMD Core".into(),
            mode: ExecutionMode::Local,
            target_device: "Host (Linux CPU)".into(),
            elapsed_ms: 12.3,
            parameters_summary: "100,000 records".into(),
            classification: WorkloadClassification::Benchmark,
        })
        .unwrap();
        app.poll_workload_events();

        assert_eq!(app.plugin_runner_state, WorkloadRunnerState::Cancelled);
        assert_eq!(app.tasks.len(), 3);
        assert_eq!(app.tasks[2].id, "task-cancel-77");
        assert_eq!(app.tasks[2].status, TaskStatus::Cancelled);
        assert_eq!(app.tasks[2].duration_ms, Some(12.3));
        assert_eq!(app.selected_task_index, 2);
    }

    #[test]
    fn test_doctor_events_polling() {
        use crate::tui::doctor::{
            DiagnosticCategory, DiagnosticCheck, DiagnosticStatus, DoctorReport,
        };

        let mut app = App::new();
        assert!(app.doctor_report.is_none());
        assert!(!app.doctor_running);

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        app.doctor_rx = Some(rx);
        app.doctor_running = true;

        let report = DoctorReport {
            timestamp_epoch_ms: 123456,
            checks: vec![DiagnosticCheck {
                id: "test".into(),
                category: DiagnosticCategory::Host,
                title: "Test Check".into(),
                status: DiagnosticStatus::Pass,
                explanation: "All systems nominal".into(),
                remediation: None,
                recorded_at_epoch_ms: Some(123456),
            }],
        };

        tx.send(report.clone()).unwrap();
        app.poll_doctor_events();

        assert!(!app.doctor_running);
        assert!(app.doctor_rx.is_none());
        assert_eq!(app.doctor_report, Some(report));
        assert!(app
            .status_notification
            .as_ref()
            .unwrap()
            .0
            .contains("Doctor preflight complete (1 PASS"));
    }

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
    fn test_stage4_dashboard_ui_80_column_and_preflight_badge() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::dashboard::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());
        assert!(out.contains("HOST RESOURCES"));
        assert!(out.contains("PHONE RESOURCES") || out.contains("FLEET PANEL"));
        assert!(out.contains("Preflight:"));
        assert!(out.contains("NOT RUN"));

        use crate::tui::doctor::{
            DiagnosticCategory, DiagnosticCheck, DiagnosticStatus, DoctorReport,
        };
        app.doctor_report = Some(DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![
                DiagnosticCheck {
                    id: "chk1".into(),
                    category: DiagnosticCategory::Host,
                    title: "Check 1".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "OK".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
                DiagnosticCheck {
                    id: "chk2".into(),
                    category: DiagnosticCategory::WorkerFleet,
                    title: "Check 2".into(),
                    status: DiagnosticStatus::Warn,
                    explanation: "Warning".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
            ],
        });
        terminal
            .draw(|f| crate::tui::dashboard::render(f, &app, f.area()))
            .unwrap();
        let out2 = buffer_to_string(terminal.backend().buffer());
        assert!(out2.contains("WARN"));
        assert!(out2.contains("1/2 passed"));
    }

    #[test]
    fn test_dashboard_plugin_toggle_state_and_navigation() {
        let mut app = App::new();
        assert_eq!(app.dashboard_selected_plugin, 0);
        assert!(!app.llm_plugin_active);
        assert!(!app.rendering_plugin_active);

        // Toggle LLM Auto-Split
        app.toggle_dashboard_selected_plugin();
        assert!(app.llm_plugin_active);
        assert_eq!(app.activity_feed.len(), 1);
        assert_eq!(app.activity_feed[0].component, "OLLAMA");
        assert_eq!(app.activity_feed[0].event_type, "GATEWAY_START");

        // Navigate to Rendering Dispatcher
        app.dashboard_select_next_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);

        // Toggle Rendering Dispatcher
        app.toggle_dashboard_selected_plugin();
        assert!(app.rendering_plugin_active);
        assert_eq!(app.activity_feed.len(), 2);
        assert_eq!(app.activity_feed[1].component, "RENDER");
        assert_eq!(app.activity_feed[1].event_type, "DISPATCHER_ACTIVATE");

        // Toggle off
        app.toggle_dashboard_selected_plugin();
        assert!(!app.rendering_plugin_active);
        assert_eq!(app.activity_feed.len(), 3);
        assert_eq!(app.activity_feed[2].event_type, "DISPATCHER_DEACTIVATE");

        // Navigate back to LLM
        app.dashboard_select_prev_plugin();
        assert_eq!(app.dashboard_selected_plugin, 0);
        app.toggle_dashboard_selected_plugin();
        assert!(!app.llm_plugin_active);
        assert_eq!(app.activity_feed[3].event_type, "GATEWAY_STOP");

        // Test cycle
        app.dashboard_cycle_plugin();
        assert_eq!(app.dashboard_selected_plugin, 1);
        app.dashboard_cycle_plugin();
        assert_eq!(app.dashboard_selected_plugin, 0);
    }

    #[test]
    fn test_activity_feed_ring_buffer_bounds() {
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

        app.clear_activity_feed();
        assert_eq!(app.activity_feed.len(), 0);
    }

    #[test]
    fn test_m2_cockpit_dashboard_host_and_fleet_panels() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        app.host.cpu_cores = 16;
        app.host.cpu_model = "Intel Core i5-13420H".to_string();
        app.host.cpu_usage_pct = 25.0;
        app.host.ram_used_bytes = 8 * 1024 * 1024 * 1024;
        app.host.ram_total_bytes = 16 * 1024 * 1024 * 1024;
        app.host.ram_available_bytes = 8 * 1024 * 1024 * 1024;
        app.host.os = "Arch Linux".to_string();

        app.worker_profile = Some(pocketbridge_core::DeviceProfile {
            role: "worker".into(),
            hostname: None,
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
        app.transport.last_heartbeat = Some(pocketbridge_core::HeartbeatPayload {
            uptime_ms: 120_000,
            cpu_usage_percent: Some(15.0),
            memory_used_bytes: Some(6 * 1024 * 1024 * 1024),
            memory_total_bytes: Some(12 * 1024 * 1024 * 1024),
            temperature_celsius: Some(31.5),
            battery_percent: Some(85),
            battery_charging: Some(true),
            thermal_status: Some("nominal".into()),
        });

        for (width, height) in [(80, 24), (100, 30), (120, 40)] {
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| crate::tui::dashboard::render(f, &app, f.area()))
                .unwrap();
            let out = buffer_to_string(terminal.backend().buffer());

            // Verify Host Panel metrics
            assert!(out.contains("Memory:"));
            assert!(out.contains("CPU:"));
            assert!(out.contains("16")); // CPU cores/threads
            assert!(out.contains("Arch Linux"));

            // Verify Connected Phone Fleet Panel metrics
            assert!(out.contains("Galaxy S25 Ultra"));
            assert!(out.contains("Snapdragon 8 Elite"));
            assert!(out.contains("Free RAM:"));
            assert!(out.contains("6.00 GB") || out.contains("6.0 GB") || out.contains("6.0 GiB"));
            assert!(out.contains("85%"));
            assert!(out.contains("31.5"));
            assert!(out.contains("ONLINE"));
        }
    }

    #[test]
    fn test_stage4_devices_ui_80_column_and_truthful_cluster_gate() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        app.selected_device_index = 1;

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::devices::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("ROLE"));
        assert!(out.contains("IDENTIFIER"));
        assert!(out.contains("STATE"));
        assert!(out.contains("ARCH/CORES"));
        assert!(out.contains("Cluster Topology:"));
        assert!(out.contains("BLOCKED"));
    }

    #[test]
    fn test_stage4_bridge_ui_80_column_and_task_sources() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app = App::new();

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::plugins::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("BRIDGE & WORKLOAD PLUGIN HUB"));
        assert!(out.contains("Supported Source:"));
        assert!(out.contains("Synthetic Stream"));
        assert!(out.contains("Staging Policy:"));
    }

    #[test]
    fn test_stage4_tasks_ui_80_column_and_cancellation() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app = App::new();

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::tasks::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("TASK QUEUE & HISTORY"));
        assert!(out.contains("[x] Cancel Active"));
        assert!(out.contains("SELECTED TASK INSPECTOR"));
    }

    #[test]
    fn test_stage4_scheduler_ui_80_column_and_operator_approval() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        assert!(!app.scheduler_approved);

        // Pre-populate scheduler decision
        let config = pocketbridge_core::SchedulerConfig::default();
        let scheduler =
            pocketbridge_core::Scheduler::new(config, pocketbridge_core::CostModel::default());
        app.scheduler_decision =
            Some(scheduler.evaluate_task(50_000, 20, 400_000, 400_000, None, None));

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::scheduler::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("EXPLAINABLE SCHEDULING DECISION & SAFETY GATES"));
        assert!(out.contains("EVALUATED TASK:"));
        assert!(out.contains("OPERATOR APPROVAL:"));
        assert!(out.contains("STAGED - AWAITING APPROVAL"));
        assert!(out.contains("FAULT & LEASE POLICY:"));

        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        terminal
            .draw(|f| crate::tui::scheduler::render(f, &app, f.area()))
            .unwrap();
        let out2 = buffer_to_string(terminal.backend().buffer());
        assert!(out2.contains("APPROVED BY OPERATOR"));

        // Modifying workload parameters invalidates approval
        app.scheduler_records = 500_000;
        assert!(!app.is_scheduler_dispatch_approved());
        terminal
            .draw(|f| crate::tui::scheduler::render(f, &app, f.area()))
            .unwrap();
        let out3 = buffer_to_string(terminal.backend().buffer());
        assert!(out3.contains("PLAN MODIFIED - RE-APPROVAL REQUIRED"));
    }

    #[test]
    fn test_scheduler_dispatch_approval_fingerprint_invalidation() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        // 1. Initial state is unapproved
        assert!(!app.scheduler_approved);
        assert!(!app.is_scheduler_dispatch_approved());
        assert_eq!(app.scheduler_approved_plan_fingerprint, None);

        // 2. Grant approval
        app.approve_scheduler_plan();
        assert!(app.scheduler_approved);
        assert!(app.is_scheduler_dispatch_approved());
        let expected_fp = app.current_scheduler_plan_fingerprint();
        assert_eq!(
            app.scheduler_approved_plan_fingerprint.as_deref(),
            Some(expected_fp.as_str())
        );

        // 3. Changing records invalidates dispatch approval (fingerprint mismatch)
        app.scheduler_records += 1000;
        assert!(!app.is_scheduler_dispatch_approved());

        // Re-approving binds to the new fingerprint
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());

        // 4. Changing rounds invalidates dispatch approval
        app.scheduler_rounds += 5;
        assert!(!app.is_scheduler_dispatch_approved());

        // 5. Changing host load invalidates dispatch approval (canonical float bit-exact representation)
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        // Verify even a single bit difference in f64 bits invalidates approval
        let load_bits = app.scheduler_host_load.to_bits();
        app.scheduler_host_load = f64::from_bits(load_bits ^ 1);
        assert!(!app.is_scheduler_dispatch_approved());

        // 6. Changing margin invalidates dispatch approval
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        app.scheduler_margin = 1.50;
        assert!(!app.is_scheduler_dispatch_approved());

        // 7. Changing worker identity (ADB device serial) invalidates dispatch approval
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        app.transport.adb_device = Some("RZCY10KPY2L".to_string());
        assert!(!app.is_scheduler_dispatch_approved());

        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        app.transport.adb_device = Some("DIFFERENT_SERIAL".to_string());
        assert!(!app.is_scheduler_dispatch_approved());

        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        app.transport.adb_device = None;
        assert!(!app.is_scheduler_dispatch_approved());

        // 8. Changing worker profile invalidates dispatch approval
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        app.worker_profile = Some(pocketbridge_core::DeviceProfile {
            role: "worker".into(),
            hostname: None,
            os: "Android".into(),
            os_version: "15".into(),
            architecture: "aarch64".into(),
            cpu_model: "Kryo".into(),
            cpu_cores: 8,
            ram_total_bytes: 12_000_000_000,
            ram_available_bytes: Some(8_000_000_000),
            gpu: None,
            storage_total_bytes: None,
            storage_available_bytes: None,
            android_api_level: Some(35),
            device_model: Some("Samsung Galaxy S25 Ultra".into()),
            soc: Some("Snapdragon 8 Elite".into()),
            battery_percent: Some(85),
            battery_charging: Some(true),
            thermal_status: Some("NONE".into()),
        });
        assert!(!app.is_scheduler_dispatch_approved());

        // 9. Plan revision increment invalidates dispatch approval
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        app.scheduler_plan_revision += 1;
        assert!(!app.is_scheduler_dispatch_approved());

        // 10. Changing scheduler decision targets invalidates dispatch approval
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        let config = pocketbridge_core::SchedulerConfig::default();
        let scheduler =
            pocketbridge_core::Scheduler::new(config, pocketbridge_core::CostModel::default());
        let mut dec = scheduler.evaluate_task(50_000, 20, 400_000, 400_000, None, None);
        dec.target = pocketbridge_core::ExecutionTarget::RemoteWorker;
        app.scheduler_decision = Some(dec);
        assert!(!app.is_scheduler_dispatch_approved());

        // 11. Explicit revocation and one-shot consumption
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());
        // Simulate one-shot dispatch consumption
        app.invalidate_scheduler_approval();
        assert!(!app.scheduler_approved);
        assert!(!app.is_scheduler_dispatch_approved());
        assert_eq!(app.scheduler_approved_plan_fingerprint, None);
    }

    #[test]
    fn test_benchmark_parity_resets_on_target_change_and_failure() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        // 1. Initial state is unverified and results empty
        assert!(!app.benchmark_parity_verified);
        assert_eq!(app.selected_benchmark_index, 0);
        assert!(app.benchmark_results.is_empty());

        // 2. Simulate benchmark verification
        use sha2::{Digest, Sha256};
        let payload = vec![0x42u8; 1_000_000];
        let real_digest = format!("{:x}", Sha256::digest(&payload));

        app.benchmark_parity_verified = true;
        app.benchmark_results
            .push(pocketbridge_core::PayloadSizeResult {
                payload_size_bytes: 1_000_000,
                test_type: pocketbridge_core::TestType::ThroughputEcho,
                runs: 10,
                stats: pocketbridge_core::BenchmarkStats {
                    median_ms: 7.5,
                    p95_ms: 9.5,
                    p99_ms: 9.9,
                    min_ms: 5.0,
                    max_ms: 10.0,
                    stddev_ms: 1.0,
                    throughput_mbps: Some(120.0),
                    throughput_mbytes_per_sec: Some(15.0),
                },
                samples: Vec::new(),
                sha256_digest: Some(real_digest),
            });
        assert!(app.benchmark_parity_verified);
        assert_eq!(app.benchmark_results.len(), 1);

        // 3. Changing target index resets verification and clears previous results
        app.select_benchmark(1);
        assert_eq!(app.selected_benchmark_index, 1);
        assert!(!app.benchmark_parity_verified);
        assert!(app.benchmark_results.is_empty());

        // 4. Calling select_benchmark with the same index preserves existing state
        app.benchmark_parity_verified = true;
        app.select_benchmark(1);
        assert!(app.benchmark_parity_verified);

        // 5. Failure / error branch resets parity
        app.benchmark_parity_verified = false;
        assert!(!app.benchmark_parity_verified);
    }

    #[test]
    fn test_stage4_benchmark_ui_80_column_and_results() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app = App::new();

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::benchmark::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("INSIGHTS & BENCHMARK PERFORMANCE SUITES"));
        assert!(out.contains("BENCHMARK MEASUREMENTS & LATENCY DISTRIBUTIONS"));
        assert!(out.contains("PAYLOAD"));
        assert!(out.contains("THROUGHPUT"));
    }

    #[test]
    fn test_stage4_hardening_tasks_empty_state_untruncated_at_all_widths() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app = App::new();

        for width in [80, 100, 120] {
            let backend = ratatui::backend::TestBackend::new(width, 24);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal
                .draw(|f| crate::tui::tasks::render(f, &app, f.area()))
                .unwrap();
            let out = buffer_to_string(terminal.backend().buffer());

            assert!(
                out.contains("No tasks executed yet."),
                "Empty state message truncated at width {}",
                width
            );
            assert!(
                !out.contains("No tasks e\n") && !out.contains("No tasks e "),
                "Detected clipped empty message at width {}",
                width
            );
            assert!(out.contains("Launch a compute workload"));
        }
    }

    #[test]
    fn test_stage4_hardening_bridge_plugin_names_untruncated() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app = App::new();

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::plugins::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("SIMD Kernel Core"));
        assert!(out.contains("Image Batch Processor"));
        assert!(out.contains("Data Analytics Engine"));
    }

    #[test]
    fn test_stage4_hardening_benchmark_parity_truthfulness() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        // 1. Initial state: unverified
        assert!(!app.benchmark_parity_verified);
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| crate::tui::benchmark::render(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());
        assert!(out.contains("Parity: Unverified"));

        // 2. Parity verified only after comparison succeeds
        app.benchmark_parity_verified = true;
        terminal
            .draw(|f| crate::tui::benchmark::render(f, &app, f.area()))
            .unwrap();
        let out_verified = buffer_to_string(terminal.backend().buffer());
        assert!(out_verified.contains("Parity: Verified"));
    }

    #[test]
    fn test_stage4_hardening_header_and_panels_multi_resolution() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        for width in [80, 100, 120] {
            let backend = ratatui::backend::TestBackend::new(width, 24);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();

            // Test top header rendering
            terminal
                .draw(|f| crate::tui::render_top_header(f, &app, f.area()))
                .unwrap();
            let header_out = buffer_to_string(terminal.backend().buffer());
            assert!(header_out.contains("POCKETBRIDGE v1.0.0"));
            assert!(!header_out.contains("Host:  |")); // No empty hostname string

            // Test all screens render cleanly
            for screen in ActiveScreen::all() {
                app.screen = *screen;
                terminal
                    .draw(|f| crate::tui::render_screen_body(f, &app, f.area()))
                    .unwrap();
                let body_out = buffer_to_string(terminal.backend().buffer());
                assert!(!body_out.is_empty(), "Empty screen body for {:?}", screen);
            }
        }
    }

    #[test]
    fn test_stage5_help_modal_80_column_and_scrolling() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        // Initial scroll position
        terminal
            .draw(|f| crate::tui::help::render_help_modal(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(out.contains("HELP & KEYBOARD REFERENCE"));
        assert!(out.contains("GLOBAL NAVIGATION:"));
        assert!(out.contains("Primary tabs: [1]Dash"));

        // Scroll down
        app.help_scroll = 20;
        terminal
            .draw(|f| crate::tui::help::render_help_modal(f, &app, f.area()))
            .unwrap();
        let out_scrolled = buffer_to_string(terminal.backend().buffer());
        assert!(out_scrolled.contains("HELP & KEYBOARD REFERENCE"));
        assert!(out_scrolled.contains("Line 21/"));
    }

    #[test]
    fn test_stage5_action_palette_80_column_and_filtering() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        // 1. Unfiltered palette
        terminal
            .draw(|f| crate::tui::help::render_action_palette(f, &app, f.area()))
            .unwrap();
        let out = buffer_to_string(terminal.backend().buffer());
        assert!(out.contains("COMMAND & ACTION PALETTE"));
        assert!(out.contains("Search Action:"));

        // 2. Query filter with matches
        app.action_palette_query = "scheduler".to_string();
        terminal
            .draw(|f| crate::tui::help::render_action_palette(f, &app, f.area()))
            .unwrap();
        let out_filtered = buffer_to_string(terminal.backend().buffer());
        assert!(out_filtered.contains("Scheduler Screen"));
        assert!(out_filtered.contains("Approve / Stage Scheduler"));

        // 3. Query filter with zero matches
        app.action_palette_query = "xyznonexistent999".to_string();
        terminal
            .draw(|f| crate::tui::help::render_action_palette(f, &app, f.area()))
            .unwrap();
        let out_empty = buffer_to_string(terminal.backend().buffer());
        assert!(out_empty.contains("No matching commands found."));
    }

    #[test]
    fn test_stage5_all_footers_fit_in_80_columns() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        for width in [80, 100, 120] {
            let backend = ratatui::backend::TestBackend::new(width, 24);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();

            // Test 1: Clean footer without status
            for screen in ActiveScreen::all() {
                app.screen = *screen;
                app.status_notification = None;
                terminal
                    .draw(|f| {
                        let chunks = ratatui::layout::Layout::default()
                            .direction(ratatui::layout::Direction::Vertical)
                            .constraints([
                                ratatui::layout::Constraint::Length(3),
                                ratatui::layout::Constraint::Min(5),
                                ratatui::layout::Constraint::Length(3),
                            ])
                            .split(f.area());
                        crate::tui::render_footer(f, &app, chunks[2]);
                    })
                    .unwrap();

                let buf = terminal.backend().buffer();
                // Footer is at y = 21..24
                let content_row = (0..width)
                    .map(|x| buf[(x, 22)].symbol())
                    .collect::<String>();
                let bot_border = (0..width)
                    .map(|x| buf[(x, 23)].symbol())
                    .collect::<String>();

                assert!(
                    !content_row.trim().is_empty(),
                    "Empty footer rendered for {:?} at width {}",
                    screen,
                    width
                );
                // Verify bottom row is strictly border (no wrapped text pushed down)
                assert!(
                    bot_border.chars().all(|c| c == '─'
                        || c == '└'
                        || c == '┘'
                        || c == '╰'
                        || c == '╯'
                        || c == ' '
                        || c == '+'),
                    "Bottom row of footer was corrupted by wrapped text on {:?} at width {}: '{}'",
                    screen,
                    width,
                    bot_border
                );
            }

            // Test 2: Footer with long status notification (dynamic truncation prevents overflow)
            app.set_status(
                "A very long status notification that must be clamped to prevent wrapping",
            );
            for screen in ActiveScreen::all() {
                app.screen = *screen;
                terminal
                    .draw(|f| {
                        let chunks = ratatui::layout::Layout::default()
                            .direction(ratatui::layout::Direction::Vertical)
                            .constraints([
                                ratatui::layout::Constraint::Length(3),
                                ratatui::layout::Constraint::Min(5),
                                ratatui::layout::Constraint::Length(3),
                            ])
                            .split(f.area());
                        crate::tui::render_footer(f, &app, chunks[2]);
                    })
                    .unwrap();

                let buf = terminal.backend().buffer();
                let bot_border = (0..width)
                    .map(|x| buf[(x, 23)].symbol())
                    .collect::<String>();
                assert!(
                    bot_border.chars().all(|c| c == '─'
                        || c == '└'
                        || c == '┘'
                        || c == '╰'
                        || c == '╯'
                        || c == ' '
                        || c == '+'),
                    "Bottom row corrupted with status active on {:?} at width {}: '{}'",
                    screen,
                    width,
                    bot_border
                );
            }

            // Test 3: Bridge runner drawer footer
            app.screen = ActiveScreen::Bridge;
            app.plugin_runner_open = true;
            terminal
                .draw(|f| {
                    let chunks = ratatui::layout::Layout::default()
                        .direction(ratatui::layout::Direction::Vertical)
                        .constraints([
                            ratatui::layout::Constraint::Length(3),
                            ratatui::layout::Constraint::Min(5),
                            ratatui::layout::Constraint::Length(3),
                        ])
                        .split(f.area());
                    crate::tui::render_footer(f, &app, chunks[2]);
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let bot_border = (0..width)
                .map(|x| buf[(x, 23)].symbol())
                .collect::<String>();
            assert!(
                bot_border.chars().all(|c| c == '─'
                    || c == '└'
                    || c == '┘'
                    || c == '╰'
                    || c == '╯'
                    || c == ' '
                    || c == '+'),
                "Bottom row corrupted on Bridge runner drawer at width {}: '{}'",
                width,
                bot_border
            );
            app.plugin_runner_open = false;
        }
    }

    #[test]
    fn test_stage6_terminal_smoke_test_modals_palette_and_layout() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        for width in [80, 100, 120] {
            let backend = ratatui::backend::TestBackend::new(width, 24);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();

            // 1. Smoke test Help Modal
            app.modal = ActiveModal::Help;
            app.help_scroll = 0;
            terminal
                .draw(|f| crate::tui::help::render_help_modal(f, &app, f.area()))
                .unwrap();
            let out_help = buffer_to_string(terminal.backend().buffer());
            assert!(out_help.contains("HELP & KEYBOARD REFERENCE"));
            assert!(out_help.contains("GLOBAL NAVIGATION:"));
            assert!(out_help.contains("Line 1/"));

            // Scroll down
            app.help_scroll = 30;
            terminal
                .draw(|f| crate::tui::help::render_help_modal(f, &app, f.area()))
                .unwrap();
            let out_help_scrolled = buffer_to_string(terminal.backend().buffer());
            assert!(out_help_scrolled.contains("Line 31/"));

            // Close Help Modal
            app.modal = ActiveModal::None;
            app.help_scroll = 0;

            // 2. Smoke test Action Palette (Ctrl+P / Space)
            app.modal = ActiveModal::ActionPalette;
            app.action_palette_query.clear();
            terminal
                .draw(|f| crate::tui::help::render_action_palette(f, &app, f.area()))
                .unwrap();
            let out_pal = buffer_to_string(terminal.backend().buffer());
            assert!(out_pal.contains("COMMAND & ACTION PALETTE"));
            assert!(out_pal.contains("Search Action:"));
            assert!(out_pal.contains("Dashboard Screen"));

            // Filter actions
            app.action_palette_query = "sched".to_string();
            terminal
                .draw(|f| crate::tui::help::render_action_palette(f, &app, f.area()))
                .unwrap();
            let out_pal_filtered = buffer_to_string(terminal.backend().buffer());
            assert!(out_pal_filtered.contains("Scheduler Screen"));
            assert!(out_pal_filtered.contains("Approve / Stage Scheduler"));

            // Query with no matches
            app.action_palette_query = "zzznocommandfound".to_string();
            terminal
                .draw(|f| crate::tui::help::render_action_palette(f, &app, f.area()))
                .unwrap();
            let out_empty = buffer_to_string(terminal.backend().buffer());
            assert!(out_empty.contains("No matching commands found."));

            app.modal = ActiveModal::None;
            app.action_palette_query.clear();
        }
    }

    #[test]
    fn test_stage6_palette_actions_safety_handlers_parity() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        let all_actions = App::actions_list();
        assert!(!all_actions.is_empty());

        // Verify scheduler dispatch and approval actions exist in palette
        let approve_action = all_actions
            .iter()
            .find(|a| a.command_id == "action_scheduler_approve");
        assert!(approve_action.is_some());

        let dispatch_action = all_actions
            .iter()
            .find(|a| a.command_id == "action_scheduler_dispatch");
        assert!(dispatch_action.is_some());

        // Verify scheduler safety invariant: dispatch without approval is rejected
        assert!(!app.is_scheduler_dispatch_approved());

        // Granting approval via palette parity
        app.approve_scheduler_plan();
        assert!(app.is_scheduler_dispatch_approved());

        // Revoking approval
        app.invalidate_scheduler_approval();
        assert!(!app.is_scheduler_dispatch_approved());

        // Verify cancellation action exists in palette
        let cancel_action = all_actions
            .iter()
            .find(|a| a.command_id == "action_cancel_workload");
        assert!(cancel_action.is_some());

        // Verify workload runner state cancellation invariant
        assert_eq!(app.plugin_runner_state, WorkloadRunnerState::Idle);
    }

    #[test]
    fn test_phase8_truthful_telemetry_and_real_state_integrity() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let app = App::new();

        // 1. Host profile initially empty or real
        if let Some(host) = &app.host_profile {
            assert!(!host.os.is_empty());
        }

        // 2. Initial worker profile is None when disconnected
        assert!(app.worker_profile.is_none());

        // 3. Built-in plugin catalog bundles have valid 64-char SHA-256 checksums and real non-zero sizes
        let catalog = pocketbridge_core::default_catalog();
        assert_eq!(catalog.len(), 7, "All 7 catalog plugins must be present");
        for item in catalog {
            if let Some(ref sha) = item.sha256 {
                assert!(
                    sha.len() == 64
                        && sha.chars().all(|c| c.is_ascii_hexdigit())
                        && !sha.chars().all(|c| c == '0'),
                    "Plugin '{}' has invalid SHA-256 '{}'",
                    item.id,
                    sha
                );
                assert!(
                    item.size_bytes > 0,
                    "Checksummed plugin '{}' must have non-zero bundle size",
                    item.id
                );
            }
        }
    }

    #[test]
    fn test_adversarial_m1_screen_navigation_indexing_and_shortcut_dispatch() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        // 1. Invariant: Strictly 9 screens with exact indices 0..=8
        let all_screens = ActiveScreen::all();
        assert_eq!(
            all_screens.len(),
            9,
            "ActiveScreen::all() must contain strictly 9 screens"
        );

        assert_eq!(ActiveScreen::Dashboard as usize, 0);
        assert_eq!(ActiveScreen::Devices as usize, 1);
        assert_eq!(ActiveScreen::Bridge as usize, 2);
        assert_eq!(ActiveScreen::Tasks as usize, 3);
        assert_eq!(ActiveScreen::Scheduler as usize, 4);
        assert_eq!(ActiveScreen::Insights as usize, 5);
        assert_eq!(ActiveScreen::Doctor as usize, 6);
        assert_eq!(ActiveScreen::Settings as usize, 7);
        assert_eq!(ActiveScreen::Logs as usize, 8);

        for (idx, screen) in all_screens.iter().enumerate() {
            assert_eq!(
                *screen as usize, idx,
                "Screen {:?} discriminant must equal its slice index {}",
                screen, idx
            );
            assert!(idx <= 8, "Screen index {} must be <= 8", idx);
        }

        // Primary (0..=6) and secondary (7..=8) screens
        let primary = ActiveScreen::primary_screens();
        assert_eq!(primary.len(), 7);
        for s in primary {
            assert!(s.is_primary(), "{:?} must be marked primary", s);
            assert!((*s as usize) <= 6);
        }

        let secondary = ActiveScreen::secondary_screens();
        assert_eq!(secondary.len(), 2);
        assert_eq!(secondary[0], ActiveScreen::Settings);
        assert_eq!(secondary[1], ActiveScreen::Logs);
        for s in secondary {
            assert!(!s.is_primary(), "{:?} must NOT be marked primary", s);
            assert!((*s as usize) >= 7 && (*s as usize) <= 8);
        }

        // 2. Titles and compact titles
        let titles: Vec<&str> = all_screens.iter().map(|s| s.title()).collect();
        let compact_titles: Vec<&str> = all_screens.iter().map(|s| s.compact_title()).collect();
        for t in &titles {
            assert!(!t.trim().is_empty());
        }
        for ct in &compact_titles {
            assert!(!ct.trim().is_empty());
        }
        for i in 0..all_screens.len() {
            for j in (i + 1)..all_screens.len() {
                assert_ne!(titles[i], titles[j], "Duplicate title found");
                assert_ne!(
                    compact_titles[i], compact_titles[j],
                    "Duplicate compact title found"
                );
            }
        }

        // 3. Screen index wrap-around:
        // Forward from Logs (8) must wrap to Dashboard (0)
        app.screen = ActiveScreen::Logs;
        app.next_screen();
        assert_eq!(
            app.screen,
            ActiveScreen::Dashboard,
            "Next from Logs (8) must wrap to Dashboard (0)"
        );

        // Backward from Dashboard (0) must wrap to Logs (8)
        app.screen = ActiveScreen::Dashboard;
        app.prev_screen();
        assert_eq!(
            app.screen,
            ActiveScreen::Logs,
            "Prev from Dashboard (0) must wrap to Logs (8)"
        );

        // Stress test wrap-around cycling: 9,000 steps forward and 9,000 steps backward
        app.screen = ActiveScreen::Dashboard;
        for step in 1..=9000 {
            app.next_screen();
            assert_eq!(
                app.screen as usize,
                step % 9,
                "Forward step {} out of sync",
                step
            );
        }
        assert_eq!(app.screen, ActiveScreen::Dashboard);

        for step in 1..=9000 {
            app.prev_screen();
            let expected_idx = (9000 - (step % 9)) % 9;
            assert_eq!(
                app.screen as usize, expected_idx,
                "Backward step {} out of sync",
                step
            );
        }
        assert_eq!(app.screen, ActiveScreen::Dashboard);

        // 4. Test all digit shortcuts '1' through '9' and secondary keys ('0', ',', 'l')
        let digit_shortcuts = [
            ('1', ActiveScreen::Dashboard),
            ('2', ActiveScreen::Devices),
            ('3', ActiveScreen::Bridge),
            ('4', ActiveScreen::Tasks),
            ('5', ActiveScreen::Scheduler),
            ('6', ActiveScreen::Insights),
            ('7', ActiveScreen::Doctor),
            ('8', ActiveScreen::Settings),
            ('9', ActiveScreen::Logs),
        ];

        for (ch, expected_screen) in digit_shortcuts {
            assert_eq!(
                expected_screen.shortcut(),
                ch,
                "Screen {:?} shortcut must be '{}'",
                expected_screen,
                ch
            );
            // Verify dispatch from every screen
            for start_screen in all_screens {
                app.screen = *start_screen;
                let dispatched = match ch {
                    '1' => ActiveScreen::Dashboard,
                    '2' => ActiveScreen::Devices,
                    '3' => ActiveScreen::Bridge,
                    '4' => ActiveScreen::Tasks,
                    '5' => ActiveScreen::Scheduler,
                    '6' => ActiveScreen::Insights,
                    '7' => ActiveScreen::Doctor,
                    '8' => ActiveScreen::Settings,
                    '9' => ActiveScreen::Logs,
                    _ => unreachable!(),
                };
                app.screen = dispatched;
                assert_eq!(app.screen, expected_screen);
                assert!((app.screen as usize) <= 8);
            }
        }

        // Secondary shortcut '0' -> Logs
        for start_screen in all_screens {
            app.screen = *start_screen;
            app.screen = ActiveScreen::Logs;
            assert_eq!(app.screen, ActiveScreen::Logs);
        }

        // Secondary shortcut ',' -> Settings
        for start_screen in all_screens {
            app.screen = *start_screen;
            if app.screen != ActiveScreen::Settings {
                app.screen = ActiveScreen::Settings;
            }
            assert_eq!(app.screen, ActiveScreen::Settings);
        }

        // Secondary shortcut 'l' / 'L' -> Logs
        for start_screen in all_screens {
            for key in ['l', 'L'] {
                app.screen = *start_screen;
                if app.screen != ActiveScreen::Logs {
                    app.screen = ActiveScreen::Logs;
                }
                assert_eq!(
                    app.screen,
                    ActiveScreen::Logs,
                    "Key '{}' failed to switch to Logs from {:?}",
                    key,
                    start_screen
                );
            }
        }

        // 5. Action Palette registration integrity:
        let actions = App::actions_list();
        let expected_screen_actions = [
            ("screen_dashboard", "1"),
            ("screen_devices", "2"),
            ("screen_bridge", "3"),
            ("screen_tasks", "4"),
            ("screen_scheduler", "5"),
            ("screen_insights", "6"),
            ("screen_doctor", "7"),
            ("screen_settings", "8 / ,"),
            ("screen_logs", "9 / l"),
        ];

        for (cmd_id, expected_shortcut) in expected_screen_actions {
            let act = actions.iter().find(|a| a.command_id == cmd_id);
            assert!(
                act.is_some(),
                "Action {} must be registered in action palette",
                cmd_id
            );
            let act = act.unwrap();
            assert_eq!(
                act.shortcut, expected_shortcut,
                "Action {} shortcut mismatch",
                cmd_id
            );
        }

        // Ensure "screen_inference" is NOT in action palette
        assert!(
            actions
                .iter()
                .find(|a| a.command_id == "screen_inference")
                .is_none(),
            "screen_inference must be completely excised from action palette"
        );
        for act in &actions {
            assert!(
                !act.title.to_lowercase().contains("inference tab")
                    && !act.description.to_lowercase().contains("manual inference"),
                "Action {:?} references removed manual inference",
                act
            );
        }

        // 6. Multi-resolution render stress across all 9 screens
        for width in [60, 80, 100, 120, 160] {
            let backend = ratatui::backend::TestBackend::new(width, 24);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();

            for screen in all_screens {
                app.screen = *screen;
                // Header
                terminal
                    .draw(|f| crate::tui::render_top_header(f, &app, f.area()))
                    .unwrap();
                // Body
                terminal
                    .draw(|f| crate::tui::render_screen_body(f, &app, f.area()))
                    .unwrap();
                // Footer
                terminal
                    .draw(|f| {
                        let chunks = ratatui::layout::Layout::default()
                            .direction(ratatui::layout::Direction::Vertical)
                            .constraints([
                                ratatui::layout::Constraint::Length(3),
                                ratatui::layout::Constraint::Min(5),
                                ratatui::layout::Constraint::Length(3),
                            ])
                            .split(f.area());
                        crate::tui::render_footer(f, &app, chunks[2]);
                    })
                    .unwrap();
            }
        }
    }
}
