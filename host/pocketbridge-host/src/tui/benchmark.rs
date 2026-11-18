#![allow(dead_code)]
use super::app::App;
use super::theme::*;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Gauge, Paragraph, Row, Table},
    Frame,
};

pub struct BenchmarkTarget {
    pub name: &'static str,
    pub adapter_id: &'static str,
    pub classification: &'static str,
    pub description: &'static str,
    pub is_supported: bool,
    pub default_records: u32,
}

pub fn supported_benchmarks() -> &'static [BenchmarkTarget] {
    &[
        BenchmarkTarget {
            name: "USB Link Latency & Echo Sweep",
            adapter_id: "link_echo.v1",
            classification: "Transport Benchmark",
            description: "Measures 64B, 1KB pings and 1MB, 10MB, 100MB throughput round-trips over physical USB link.",
            is_supported: true,
            default_records: 20,
        },
        BenchmarkTarget {
            name: "SIMD Core Transform Calibration",
            adapter_id: "chunk_transform.v1",
            classification: "Synthetic Benchmark",
            description: "PRNG bit-diffusion and AVX2 / ARM NDK SIMD transform with bit-exact SHA-256 validation.",
            is_supported: true,
            default_records: 50_000,
        },
        BenchmarkTarget {
            name: "Image Batch Parallel Filter",
            adapter_id: "image_batch.v1",
            classification: "Real Computation",
            description: "Multi-threaded RGBA inversion, downscaling and box blur across laptop and phone.",
            is_supported: true,
            default_records: 2_000,
        },
        BenchmarkTarget {
            name: "Data Analytics Table Reduction",
            adapter_id: "data_analytics.v1",
            classification: "Real Computation",
            description: "Parallel CSV numerical aggregation, floating-point sum, min/max, and outlier filtering.",
            is_supported: true,
            default_records: 100_000,
        },
        BenchmarkTarget {
            name: "GGUF Model Layer Partition Analysis",
            adapter_id: "model_plan.v1",
            classification: "Model Inspection",
            description: "Binary GGUF tensor inspection and dynamic layer allocation for dual-device memory.",
            is_supported: true,
            default_records: 32,
        },
        BenchmarkTarget {
            name: "Distributed LLM Token Generation",
            adapter_id: "llm_pipeline.v1",
            classification: "Real Inference",
            description: "Genuine distributed LLM inference across laptop CPU and Android worker phone via GGML RPC (port 50052).",
            is_supported: true,
            default_records: 48,
        },
    ]
}

pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(8), // Benchmark selection menu & parameters
            Constraint::Length(3), // Running Progress or Execution trigger
            Constraint::Min(8),    // Benchmark Results Table & Comparison
        ])
        .split(area);

    // 1. Benchmark Selection Menu
    render_selection_menu(f, app, chunks[0]);

    // 2. Status / Progress Banner
    render_progress_banner(f, app, chunks[1]);

    // 3. Results Table
    render_results_table(f, app, chunks[2]);
}

fn render_selection_menu(f: &mut Frame, app: &App, area: Rect) {
    let benchmarks = supported_benchmarks();
    let _selected = &benchmarks[app.selected_benchmark_index.min(benchmarks.len() - 1)];

    let mut menu_lines = Vec::new();
    for (i, b) in benchmarks.iter().enumerate() {
        let is_sel = i == app.selected_benchmark_index;
        let prefix = if is_sel { "▶ " } else { "  " };

        let name_style = if !b.is_supported {
            Style::default().fg(color_muted())
        } else if is_sel {
            Style::default()
                .fg(color_accent())
                .add_modifier(Modifier::BOLD)
        } else {
            style_value()
        };

        let tag_style = if !b.is_supported {
            Style::default().fg(color_error())
        } else {
            Style::default().fg(color_secondary())
        };

        menu_lines.push(Line::from(vec![
            Span::styled(prefix, Style::default().fg(color_accent())),
            Span::styled(format!("{:<34} ", b.name), name_style),
            Span::styled(format!("[{:<20}] ", b.classification), tag_style),
            Span::styled(b.description, Style::default().fg(color_muted())),
        ]));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_focused())
        .title(format!(
            " INSIGHTS & BENCHMARK PERFORMANCE SUITES (↑/↓ to choose, Repetitions: {}, Port: {}) ",
            app.benchmark_runs, app.port
        ));

    f.render_widget(Paragraph::new(menu_lines).block(block), area);
}

fn render_progress_banner(f: &mut Frame, app: &App, area: Rect) {
    let benchmarks = supported_benchmarks();
    let selected = &benchmarks[app.selected_benchmark_index.min(benchmarks.len() - 1)];

    if app.benchmark_running {
        let (done, total) = app.benchmark_progress;
        let ratio = if total > 0 {
            (done as f64 / total as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let gauge = Gauge::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(active_border_type())
                    .border_style(style_border_focused()),
            )
            .gauge_style(Style::default().fg(color_accent()))
            .ratio(ratio)
            .label(format!("{:.0}% — {}", ratio * 100.0, app.benchmark_stage));
        f.render_widget(gauge, area);
    } else if !selected.is_supported {
        let p = Paragraph::new(Line::from(vec![
            badge_err("UNSUPPORTED"),
            Span::raw(" "),
            Span::styled(
                "This benchmark is disabled: Native distributed inference requires upstream llama.cpp RPC integration.",
                Style::default().fg(color_error()),
            ),
        ]))
        .block(Block::default().borders(Borders::ALL)
        .border_type(active_border_type()).border_style(style_border_normal()));
        f.render_widget(p, area);
    } else {
        let parity_str = if app.benchmark_parity_verified {
            "Parity: Verified"
        } else if app.benchmark_results.is_empty() {
            "Parity: Unverified (Run to verify)"
        } else {
            "Parity: Unverified on Active Target"
        };
        let line_spans = if area.width >= 110 {
            vec![
                Span::styled("Ready: ", style_label()),
                Span::styled(
                    selected.name,
                    Style::default()
                        .fg(color_accent())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" | Press ", style_label()),
                Span::styled(
                    "[Enter]",
                    Style::default()
                        .fg(color_success())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        " to Run | [+/-] Runs ({}) | [s] Save | {}",
                        app.benchmark_runs, parity_str
                    ),
                    style_value(),
                ),
            ]
        } else {
            let parity_compact = if app.benchmark_parity_verified {
                "Parity: Verified"
            } else {
                "Parity: Unverified"
            };
            vec![
                Span::styled(
                    "[Enter] Run",
                    Style::default()
                        .fg(color_success())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        " | [+/-] Runs ({}) | [s] Save | {}",
                        app.benchmark_runs, parity_compact
                    ),
                    style_value(),
                ),
            ]
        };
        let p = Paragraph::new(Line::from(line_spans)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(active_border_type())
                .border_style(style_border_normal()),
        );
        f.render_widget(p, area);
    }
}

fn render_results_table(f: &mut Frame, app: &App, area: Rect) {
    let is_wide = area.width >= 100;
    let header = if is_wide {
        Row::new(vec![
            "TEST / PAYLOAD SIZE",
            "TEST TYPE",
            "RUNS",
            "MEDIAN TIME",
            "P95 TIME",
            "MIN / MAX",
            "THROUGHPUT",
        ])
        .style(
            Style::default()
                .fg(color_secondary())
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Row::new(vec![
            "PAYLOAD",
            "TEST TYPE",
            "RUNS",
            "MEDIAN",
            "P95",
            "THROUGHPUT",
        ])
        .style(
            Style::default()
                .fg(color_secondary())
                .add_modifier(Modifier::BOLD),
        )
    };

    let rows: Vec<Row> = if app.benchmark_results.is_empty() {
        if is_wide {
            vec![Row::new(vec![
                Span::styled(
                    "No benchmark results in memory. Select a suite above and press [Enter].",
                    Style::default().fg(color_muted()),
                ),
                Span::raw(""),
                Span::raw(""),
                Span::raw(""),
                Span::raw(""),
                Span::raw(""),
                Span::raw(""),
            ])]
        } else {
            vec![Row::new(vec![
                Span::styled(
                    "No results in memory. Press [Enter] to run.",
                    Style::default().fg(color_muted()),
                ),
                Span::raw(""),
                Span::raw(""),
                Span::raw(""),
                Span::raw(""),
                Span::raw(""),
            ])]
        }
    } else {
        app.benchmark_results
            .iter()
            .map(|r| {
                let size_str = format_bytes(r.payload_size_bytes as u64);
                let tp_str = match r.stats.throughput_mbps {
                    Some(tp) => format!("{:.1} Mbps", tp),
                    None => "-".to_string(),
                };

                if is_wide {
                    Row::new(vec![
                        Span::styled(size_str, style_value()),
                        Span::styled(r.test_type.to_string(), Style::default().fg(color_accent())),
                        Span::styled(format!("{}", r.runs), style_value()),
                        Span::styled(
                            format_duration(r.stats.median_ms),
                            Style::default().fg(color_success()),
                        ),
                        Span::styled(format_duration(r.stats.p95_ms), style_value()),
                        Span::styled(
                            format!(
                                "{} / {}",
                                format_duration(r.stats.min_ms),
                                format_duration(r.stats.max_ms)
                            ),
                            Style::default().fg(color_muted()),
                        ),
                        Span::styled(
                            tp_str,
                            Style::default()
                                .fg(color_accent())
                                .add_modifier(Modifier::BOLD),
                        ),
                    ])
                } else {
                    Row::new(vec![
                        Span::styled(size_str, style_value()),
                        Span::styled(r.test_type.to_string(), Style::default().fg(color_accent())),
                        Span::styled(format!("{}", r.runs), style_value()),
                        Span::styled(
                            format_duration(r.stats.median_ms),
                            Style::default().fg(color_success()),
                        ),
                        Span::styled(format_duration(r.stats.p95_ms), style_value()),
                        Span::styled(
                            tp_str,
                            Style::default()
                                .fg(color_accent())
                                .add_modifier(Modifier::BOLD),
                        ),
                    ])
                }
            })
            .collect()
    };

    let title = if let Some(path) = &app.last_saved_report {
        format!(
            " BENCHMARK MEASUREMENTS & LATENCY DISTRIBUTIONS (Saved: {}) ",
            path
        )
    } else {
        " BENCHMARK MEASUREMENTS & LATENCY DISTRIBUTIONS ".to_string()
    };

    let table = if is_wide {
        Table::new(
            rows,
            [
                Constraint::Length(22),
                Constraint::Length(18),
                Constraint::Length(8),
                Constraint::Length(14),
                Constraint::Length(14),
                Constraint::Length(22),
                Constraint::Length(16),
            ],
        )
    } else {
        Table::new(
            rows,
            [
                Constraint::Length(12),
                Constraint::Length(16),
                Constraint::Length(6),
                Constraint::Length(12),
                Constraint::Length(12),
                Constraint::Length(14),
            ],
        )
    }
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(active_border_type())
            .border_style(style_border_normal())
            .title(title),
    );

    f.render_widget(table, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_benchmark_progress_ratio_clamp() {
        let _guard = THEME_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        app.benchmark_running = true;
        // Simulating tokens done > total tokens: ratio must clamp without panic
        app.benchmark_progress = (100, 50);
        app.benchmark_stage = "Streaming tokens...".to_string();

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).expect("Terminal init failed");
        let draw_res = terminal.draw(|f| render(f, &app, f.area()));
        assert!(draw_res.is_ok(), "Render must not panic when done > total");

        // Also test zero total
        app.benchmark_progress = (0, 0);
        let draw_res = terminal.draw(|f| render(f, &app, f.area()));
        assert!(draw_res.is_ok(), "Render must not panic when total == 0");
    }
}
