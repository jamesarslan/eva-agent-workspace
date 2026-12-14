//! Rich, calm Scandinavian `ratatui` UI views for `wb-ui` (zero dead space, Sparkline, Guardrails, Telemetry Deck).

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Gauge, Paragraph, Row, Sparkline, Table, TableState, Tabs,
    Wrap,
};
use ratatui::Frame;

use crate::state::{App, HistoryFilter, VERSION};

const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];

const STAGES_ROW1: [(&str, &str, &str); 6] = [
    ("intake", "01 Intake", "worktree"),
    ("spec", "02 Spec", "architect"),
    ("critic", "03 Critic", "audit loop"),
    ("spec_review", "04 Plan", "review"),
    ("build", "05 Build", "code+tests"),
    ("gate", "06 Check", "suite"),
];
const STAGES_ROW2: [(&str, &str, &str); 5] = [
    ("distil", "11 Distil", "commit/pr"),
    ("approve", "10 Approve", "sha-256"),
    ("guardrails", "09 Guard", "sec/uni"),
    ("review", "08 Review", "3x base"),
    ("negative_test", "07 Neg Test", "fail->pass"),
];

const LOGO: [&str; 5] = [
    r" __        __         _    _                      _        ____ _     ___ ",
    r" \ \      / /__  _ __| | _| |__   ___ _ __   ___ | |__    / ___| |   |_ _|",
    r"  \ \ /\ / / _ \| '__| |/ / '_ \ / _ \ '_ \ / __|| '_ \  | |   | |    | | ",
    r"   \ V  V / (_) | |  |   <| |_) |  __/ | | | (__ | | | | | |___| |___ | | ",
    r"    \_/\_/ \___/|_|  |_|\_\_.__/ \___|_| |_|\___||_| |_|  \____|_____|___|",
];

// Calm Nordic palette
const SLATE_BORDER: Color = Color::Rgb(78, 96, 114);
const SLATE_DIM: Color = Color::Rgb(115, 130, 145);
const TEAL: Color = Color::Rgb(108, 212, 212);
const EMERALD: Color = Color::Rgb(104, 206, 144);
const AMBER: Color = Color::Rgb(236, 196, 108);
const CORAL: Color = Color::Rgb(235, 114, 114);
const PANEL_BG: Color = Color::Rgb(14, 19, 26);

fn rounded_block(title: impl Into<String>, border_color: Color) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .title(title.into())
}

fn harness_style(harness: &str) -> Style {
    match harness {
        "CLAUDE" => Style::default().fg(Color::Black).bg(Color::Rgb(238, 168, 92)).add_modifier(Modifier::BOLD),
        "PARETO" => Style::default().fg(Color::White).bg(Color::Rgb(138, 86, 232)).add_modifier(Modifier::BOLD),
        "AGY" => Style::default().fg(Color::Black).bg(TEAL).add_modifier(Modifier::BOLD),
        "PI" | "PI+QWEN" => Style::default().fg(Color::Black).bg(EMERALD).add_modifier(Modifier::BOLD),
        "OMP" => Style::default().fg(Color::Black).bg(AMBER).add_modifier(Modifier::BOLD),
        "CODEX" => Style::default().fg(Color::White).bg(Color::Rgb(110, 102, 224)).add_modifier(Modifier::BOLD),
        "DEEPSEEK" => Style::default().fg(Color::White).bg(Color::Rgb(72, 128, 224)).add_modifier(Modifier::BOLD),
        "HYBRID" => Style::default().fg(Color::Black).bg(Color::Rgb(198, 132, 232)).add_modifier(Modifier::BOLD),
        _ => Style::default().fg(Color::Black).bg(Color::Rgb(150, 160, 170)).add_modifier(Modifier::BOLD),
    }
}

// Keep every estimate within the eight cells reserved for it. Clipping a
// tiny amount to fit the terminal could make it look like zero.
fn cost_cell(usd: f64) -> String {
    if !crate::has_run_price(usd) {
        return "-".into();
    }
    if usd < 0.0001 {
        return "<$0.0001".into();
    }
    let text = crate::run_cost_text(usd);
    if text.len() <= 8 {
        return text;
    }
    let cents = format!("${usd:.2}");
    if cents.len() <= 8 { cents } else { format!("${usd:.1e}") }
}

fn token_count(n: i64) -> String {
    if n > 0 { n.to_string() } else { "-".into() }
}

pub fn draw_ui(f: &mut Frame, app: &App) {
    if app.boot_frames > 0 {
        draw_splash(f, app);
        return;
    }

    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Tab bar
            Constraint::Length(3), // KPI strip
            Constraint::Min(14),   // Active tab
            Constraint::Length(1), // Footer
        ])
        .split(f.area());

    let spin = SPINNER[(app.tick as usize / 6) % SPINNER.len()];
    let tab_titles: Vec<Line> = [
        "1:Mission",
        "2:Factory Floor",
        "3:5-Harness Proof",
        "4:Harnesses",
        "5:Commands",
    ]
    .iter()
    .map(|t| Line::from(format!(" {t} ")))
    .collect();

    let tabs = Tabs::new(tab_titles)
        .select(app.tab)
        .block(rounded_block(
            format!(" Workbench CLI v{VERSION} · Rust Mission Control [{spin}] "),
            SLATE_BORDER,
        ))
        .highlight_style(Style::default().fg(Color::Black).bg(TEAL).add_modifier(Modifier::BOLD));
    f.render_widget(tabs, root[0]);

    // Global KPI strip
    let active = app.instances.iter().filter(|i| i.status == "running").count();
    let awaiting = app.instances.iter().filter(|i| i.status == "awaiting_approval" || i.status == "needs_input").count();
    let done = app.instances.iter().filter(|i| i.status == "completed" || i.status == "merged").count();
    let failed = app.instances.iter().filter(|i| matches!(i.status.as_str(), "failed" | "blocked")).count();
    // The loaded window can mix accounts and omit prices. It is not a bill.
    let coverage = if app.instances.is_empty() {
        "no runs loaded".into()
    } else {
        let priced = app.instances.iter().filter(|i| crate::has_run_price(i.cost_usd)).count();
        format!("{priced}/{} loaded runs", app.instances.len())
    };
    let mode_tag = if app.demo_mode { " DEMO " } else { " LIVE " };
    let ram_color = if app.mem.available_ram_gb < 2.0 {
        CORAL
    } else if app.mem.available_ram_gb < 4.0 {
        AMBER
    } else {
        EMERALD
    };

    let mut kpi_spans = vec![
        Span::styled(
            mode_tag,
            Style::default()
                .fg(Color::Black)
                .bg(if app.demo_mode { Color::Rgb(198, 132, 232) } else { EMERALD })
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled("INSTANCES ", Style::default().fg(TEAL).add_modifier(Modifier::BOLD)),
        Span::raw(format!("{active} run · ")),
    ];
    if awaiting > 0 {
        kpi_spans.push(Span::styled(format!("{awaiting} await · "), Style::default().fg(AMBER).add_modifier(Modifier::BOLD)));
    }
    kpi_spans.extend(vec![
        Span::raw(format!("{done} done · {failed} err   ")),
        Span::styled("RAM ", Style::default().fg(TEAL).add_modifier(Modifier::BOLD)),
        Span::styled(
            format!("{:.1}/{:.1}GB free   ", app.mem.available_ram_gb, app.mem.total_ram_gb),
            Style::default().fg(ram_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled("COST EST. ", Style::default().fg(TEAL).add_modifier(Modifier::BOLD)),
        Span::raw(format!("{coverage}   ")),
        Span::styled(&app.status_note, Style::default().fg(AMBER)),
    ]);
    let kpi_line = Line::from(kpi_spans);
    f.render_widget(Paragraph::new(kpi_line).block(rounded_block("", Color::Rgb(56, 70, 84))), root[1]);

    match app.tab {
        0 => draw_mission_tab(f, app, root[2]),
        1 => draw_floor_tab(f, app, root[2]),
        2 => draw_proof_tab(f, app, root[2]),
        3 => draw_harnesses_tab(f, root[2]),
        _ => draw_commands_tab(f, root[2]),
    }

    let footer = Paragraph::new(Line::from(vec![
        Span::styled(" Tab/1-5 ", Style::default().fg(Color::Black).bg(TEAL)),
        Span::raw(" Tabs  "),
        Span::styled(" f / [/] ", Style::default().fg(Color::Black).bg(TEAL)),
        Span::raw(" Group (All/Active/Finished/Archived)  "),
        Span::styled(" a/u ", Style::default().fg(Color::Black).bg(AMBER)),
        Span::raw(" Archive/Restore  "),
        Span::styled(" Enter ", Style::default().fg(Color::Black).bg(EMERALD)),
        Span::raw(" Inspect Floor  "),
        Span::styled(" d ", Style::default().fg(Color::Black).bg(Color::Rgb(198, 132, 232))),
        Span::raw(" Demo  "),
        Span::styled(" q ", Style::default().fg(Color::Black).bg(CORAL)),
        Span::raw(" Detach"),
    ]));
    f.render_widget(footer, root[3]);
}

fn draw_splash(f: &mut Frame, app: &App) {
    let area = f.area();
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(30), Constraint::Length(9), Constraint::Min(1)])
        .split(area);
    let revealed = (13usize.saturating_sub(app.boot_frames as usize)).min(LOGO.len());
    let palette = [TEAL, Color::Rgb(92, 196, 214), Color::Rgb(88, 174, 224), Color::Rgb(110, 152, 228), Color::Rgb(166, 138, 226)];
    let mut lines: Vec<Line> = Vec::new();
    for (idx, row) in LOGO.iter().take(revealed).enumerate() {
        lines.push(Line::from(Span::styled(*row, Style::default().fg(palette[idx]).add_modifier(Modifier::BOLD))));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("v{VERSION}  ·  Native Rust Mission Control  ·  Zero-Lag 60 FPS TUI"),
        Style::default().fg(SLATE_DIM),
    )));
    f.render_widget(
        Paragraph::new(lines).alignment(Alignment::Center).block(rounded_block("", TEAL)),
        v[1],
    );
}

fn draw_mission_tab(f: &mut Frame, app: &App, area: Rect) {
    // Rich 2-column executive command center (zero dead space)
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(68), Constraint::Percentage(32)])
        .split(area);

    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(9), Constraint::Length(3), Constraint::Length(9)])
        .split(cols[0]);

    // Grouped run history filter bar (`f` / `[` `]`)
    let cnt_all = app.instances.iter().filter(|i| HistoryFilter::All.matches(&i.status)).count();
    let cnt_act = app.instances.iter().filter(|i| HistoryFilter::Active.matches(&i.status)).count();
    let cnt_fin = app.instances.iter().filter(|i| HistoryFilter::Finished.matches(&i.status)).count();
    let cnt_arc = app.instances.iter().filter(|i| HistoryFilter::Archived.matches(&i.status)).count();
    let pill = |f_kind: HistoryFilter, label: String| -> Span<'static> {
        if app.filter == f_kind {
            Span::styled(format!(" {label} "), Style::default().fg(Color::Black).bg(TEAL).add_modifier(Modifier::BOLD))
        } else {
            Span::styled(format!(" {label} "), Style::default().fg(SLATE_DIM))
        }
    };
    let filter_bar = Line::from(vec![
        Span::raw(" "),
        pill(HistoryFilter::All, format!("All ({cnt_all})")),
        Span::raw(" "),
        pill(HistoryFilter::Active, format!("Active ({cnt_act})")),
        Span::raw(" "),
        pill(HistoryFilter::Finished, format!("Finished ({cnt_fin})")),
        Span::raw(" "),
        pill(HistoryFilter::Archived, format!("Archived ({cnt_arc})")),
        Span::styled("   [f: switch group · a: archive · u: restore · Enter: inspect]", Style::default().fg(SLATE_DIM)),
    ]);
    f.render_widget(Paragraph::new(filter_bar), left[0]);

    let spin = SPINNER[(app.tick as usize / 6) % SPINNER.len()];
    let header = Row::new(["ID", "Harness", "Stage", "Progress", "Tokens", "Speed", "Est. USD", "Task"])
        .style(Style::default().fg(TEAL).add_modifier(Modifier::BOLD));

    let vis = app.visible_instances();
    let rows: Vec<Row> = if vis.is_empty() {
        vec![Row::new([
            Cell::from("-"),
            Cell::from("EMPTY"),
            Cell::from("-"),
            Cell::from("[----------]   0%"),
            Cell::from("-"),
            Cell::from("-"),
            Cell::from("-"),
            Cell::from("No instances in this group — press 'f' to switch group or 'd' for live simulation"),
        ])
        .style(Style::default().fg(SLATE_DIM))]
    } else {
        vis.iter()
            .map(|inst| {
                let filled = (inst.progress_pct as usize / 10).min(10);
                let bar = format!("[{}{}] {:3}%", "=".repeat(filled), "-".repeat(10 - filled), inst.progress_pct);
                let icon = match inst.status.as_str() {
                    "running" => spin,
                    "awaiting_approval" | "needs_input" => "?",
                    "completed" | "merged" => "✓",
                    "archived" => "#",
                    "failed" | "blocked" | "rejected" => "x",
                    _ => "·",
                };
                let st_col = match inst.status.as_str() {
                    "running" => TEAL,
                    "awaiting_approval" | "needs_input" => AMBER,
                    "completed" | "merged" => EMERALD,
                    "archived" => SLATE_DIM,
                    "failed" | "blocked" | "rejected" => CORAL,
                    _ => SLATE_DIM,
                };
                Row::new([
                    Cell::from(inst.id.clone()).style(Style::default().fg(TEAL).add_modifier(Modifier::BOLD)),
                    Cell::from(format!(" {:^8} ", inst.harness)).style(harness_style(&inst.harness)),
                    Cell::from(format!("{icon} {}", inst.stage_label)).style(Style::default().fg(st_col)),
                    Cell::from(bar).style(Style::default().fg(st_col)),
                    Cell::from(if inst.prompt_tokens > 0 && inst.completion_tokens > 0 {
                        token_count(inst.prompt_tokens.checked_add(inst.completion_tokens).unwrap_or_default())
                    } else {
                        "-".into()
                    }),
                    Cell::from(if inst.tok_per_s > 0.0 { format!("{:.1}t/s", inst.tok_per_s) } else { "-".into() })
                        .style(Style::default().fg(AMBER)),
                    Cell::from(cost_cell(inst.cost_usd)),
                    Cell::from(format!("[{}] {}", inst.repo, inst.task)),
                ])
            })
            .collect()
    };

    let mut state = TableState::default();
    if !vis.is_empty() {
        state.select(Some(app.selected_instance.min(vis.len() - 1)));
    }
    let table = Table::new(
        rows,
        [
            Constraint::Length(10),
            Constraint::Length(11),
            Constraint::Length(10),
            Constraint::Length(17),
            Constraint::Length(7),
            Constraint::Length(8),
            Constraint::Min(8),
            Constraint::Min(18),
        ],
    )
    .header(header)
    .block(rounded_block(" Factory Instances & Run History ", TEAL))
    .highlight_symbol("▸ ")
    .row_highlight_style(Style::default().add_modifier(Modifier::BOLD));
    f.render_stateful_widget(table, left[1], &mut state);

    let focus = app.focused_instance();
    let (pct, label) = if let Some(inst) = focus {
        (inst.progress_pct, format!("{} · {} · {}% · {}", inst.id, inst.harness, inst.progress_pct, inst.bubble))
    } else {
        (0, "No instance selected — press 'd' for 4-harness simulation".into())
    };
    let gauge = Gauge::default()
        .block(rounded_block(" Focused Instance Progress ", SLATE_BORDER))
        .gauge_style(Style::default().fg(TEAL).bg(PANEL_BG))
        .percent(pct)
        .label(label);
    f.render_widget(gauge, left[2]);

    let log_lines: Vec<Line> = if app.events.is_empty() {
        vec![Line::from(Span::styled("  ▸ Waiting for factory events...", Style::default().fg(SLATE_DIM)))]
    } else {
        app.events
            .iter()
            .rev()
            .take(7)
            .rev()
            .map(|e| {
                let c = if e.style.contains("green") {
                    EMERALD
                } else if e.style.contains("yellow") {
                    AMBER
                } else if e.style.contains("red") {
                    CORAL
                } else {
                    TEAL
                };
                Line::from(vec![
                    Span::styled(format!("  {} ", e.instance_id), Style::default().fg(TEAL).add_modifier(Modifier::BOLD)),
                    Span::styled(format!("▸ {}", e.message), Style::default().fg(c)),
                ])
            })
            .collect()
    };
    f.render_widget(
        Paragraph::new(log_lines).block(rounded_block(" Live Task Output & Event Stream ", SLATE_BORDER)),
        left[3],
    );

    // Right Telemetry Sidebar: Sparkline + System RAM Guard + Security & Routing Health
    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(7), Constraint::Length(7), Constraint::Min(8)])
        .split(cols[1]);

    let spark = Sparkline::default()
        .block(rounded_block(" Throughput Wave (tok/s) ", SLATE_BORDER))
        .data(&app.speed_history)
        .style(Style::default().fg(TEAL));
    f.render_widget(spark, right[0]);

    let ram_pct = (app.mem.used_pct.clamp(0.0, 100.0)) as u16;
    let ram_bar_col = if app.mem.available_ram_gb < 2.0 {
        CORAL
    } else if app.mem.available_ram_gb < 4.0 {
        AMBER
    } else {
        EMERALD
    };
    let budget_box = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([Constraint::Length(2), Constraint::Length(1), Constraint::Length(2)])
        .split(right[1]);
    f.render_widget(rounded_block(" Hardware & usage ", SLATE_BORDER), right[1]);
    f.render_widget(
        Gauge::default()
            .gauge_style(Style::default().fg(ram_bar_col).bg(PANEL_BG))
            .percent(ram_pct)
            .label(format!(
                "RAM {:.1}/{:.1}GB used ({:.1}GB free)",
                app.mem.used_ram_gb, app.mem.total_ram_gb, app.mem.available_ram_gb
            )),
        budget_box[0],
    );
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("GPU: ", Style::default().fg(SLATE_DIM)),
            Span::styled(
                if app.mem.vram_total_gb > 0.5 {
                    format!("{} ({:.0}/{:.0}GB)", app.mem.gpu_name, app.mem.vram_free_gb, app.mem.vram_total_gb)
                } else {
                    format!("{} ({} cores)", app.mem.gpu_name, app.mem.cpu_cores)
                },
                Style::default().fg(TEAL),
            ),
        ])),
        budget_box[1],
    );
    f.render_widget(
        Paragraph::new("- = unavailable. Check your provider for charges.")
            .style(Style::default().fg(SLATE_DIM))
            .wrap(Wrap { trim: true }),
        budget_box[2],
    );

    let sec_lines = vec![
        Line::from(vec![Span::styled(" ✓ ", Style::default().fg(EMERALD)), Span::raw("Isolated git worktree per job")]),
        Line::from(vec![Span::styled(" ✓ ", Style::default().fg(EMERALD)), Span::raw("RAM admission guard (anti-OOM)")]),
        Line::from(vec![Span::styled(" ✓ ", Style::default().fg(EMERALD)), Span::raw("Interruptive explain-loop checkpoints")]),
        Line::from(vec![Span::styled(" ✓ ", Style::default().fg(EMERALD)), Span::raw("Rust BiDi Trojan-Source + secret scan")]),
        Line::from(vec![Span::styled(" ✓ ", Style::default().fg(EMERALD)), Span::raw("Zero-Python native Rust binary")]),
        Line::from(""),
        Line::from(Span::styled(" Supported Harnesses:", Style::default().fg(TEAL).add_modifier(Modifier::BOLD))),
        Line::from("  claude · agy · pi · omp · codex · local"),
    ];
    f.render_widget(
        Paragraph::new(sec_lines)
            .wrap(Wrap { trim: false })
            .block(rounded_block(" Security & Runtime Guardrails ", SLATE_BORDER)),
        right[2],
    );
}

fn draw_floor_tab(f: &mut Frame, app: &App, area: Rect) {
    let frame = (app.tick as usize / 8) % 4;
    let spin = SPINNER[frame];
    let focus = app.focused_instance();
    // A stage ID locates the run. It cannot say which optional checks ran.
    let status = focus.map(|i| i.status.as_str());
    let waiting = matches!(status, Some("awaiting_approval" | "needs_input"));
    let (label, color, badge) = match status {
        Some("running") => ("Running", TEAL, spin),
        Some("awaiting_approval") => ("Needs review", AMBER, "?"),
        Some("needs_input") => ("Needs input", AMBER, "?"),
        Some("blocked") => ("Held back", CORAL, "!"),
        Some("failed") => ("Failed", CORAL, "!"),
        Some("queued") => ("Queued", SLATE_DIM, "·"),
        Some("paused") => ("Paused", AMBER, "·"),
        Some("completed" | "merged") => ("Finished", TEAL, "·"),
        Some("rejected" | "cancelled" | "stopped") => ("Stopped", SLATE_DIM, "·"),
        Some("archived") => ("Archived", SLATE_DIM, "·"),
        Some(_) => ("Unknown", SLATE_DIM, "·"),
        None => ("No run selected", SLATE_DIM, "·"),
    };
    let task_line = focus
        .map(|i| format!("{}  ·  {}  ·  {}", i.id, i.harness, i.task))
        .unwrap_or_else(|| "Standby — press 'd' for live simulation or run `wb run ... --bg`".into());
    let bubble = focus.map(|i| i.bubble.as_str()).unwrap_or_default();

    let outer = rounded_block(" Software Factory Pipeline & Live Telemetry Deck ", SLATE_BORDER);
    let inner = outer.inner(area);
    f.render_widget(outer, area);

    let v = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(3), // Header
            Constraint::Length(5), // Row 1 (01 -> 06)
            Constraint::Length(2), // Turnaround
            Constraint::Length(5), // Row 2 (11 <- 07)
            Constraint::Min(9),    // 3-Pane Live Telemetry Deck (zero wasted space!)
        ])
        .split(inner);

    let hdr = Paragraph::new(vec![
        Line::from(Span::styled(task_line, Style::default().fg(Color::White).add_modifier(Modifier::BOLD))),
        Line::from(vec![
            Span::styled(format!("{label}  "), Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Span::styled(bubble, Style::default().fg(TEAL)),
        ]),
    ]);
    f.render_widget(hdr, v[0]);

    let render_stage_row = |f: &mut Frame, row_area: Rect, stages: &[(&str, &str, &str)], right_dir: bool| {
        let mut constraints: Vec<Constraint> = Vec::new();
        for i in 0..stages.len() {
            constraints.push(Constraint::Fill(1));
            if i + 1 < stages.len() {
                constraints.push(Constraint::Length(3));
            }
        }
        let cols = Layout::default().direction(Direction::Horizontal).constraints(constraints).split(row_area);
        let arrow_r = if frame % 2 == 0 { "──>" } else { "─->" };
        let arrow_l = if frame % 2 == 0 { "<──" } else { "<-─" };

        for (i, (sid, title, sub)) in stages.iter().enumerate() {
            let current = focus.is_some_and(|run| run.stage_id == *sid);
            let (border_col, title_col, badge, status_txt) = if current {
                let text = if waiting { "Waiting" } else { label };
                (color, color, badge, text)
            } else {
                (Color::Rgb(62, 74, 88), SLATE_DIM, "·", *sub)
            };

            let card = Paragraph::new(vec![
                Line::from(Span::styled(
                    format!("{badge} {title}"),
                    Style::default().fg(title_col).add_modifier(if current { Modifier::BOLD } else { Modifier::empty() }),
                )),
                Line::from(Span::styled(status_txt, Style::default().fg(title_col))),
            ])
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(if current { BorderType::Thick } else { BorderType::Rounded })
                    .border_style(Style::default().fg(border_col)),
            );
            f.render_widget(card, cols[i * 2]);

            if i + 1 < stages.len() {
                let conn_col = Color::Rgb(56, 68, 80);
                let conn = Paragraph::new(vec![
                    Line::from(""),
                    Line::from(""),
                    Line::from(Span::styled(if right_dir { arrow_r } else { arrow_l }, Style::default().fg(conn_col))),
                ])
                .alignment(Alignment::Center);
                f.render_widget(conn, cols[i * 2 + 1]);
            }
        }
    };

    render_stage_row(f, v[1], &STAGES_ROW1, true);

    let turn_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(85), Constraint::Percentage(15)])
        .split(v[2]);
    let turn_col = Color::Rgb(56, 68, 80);
    f.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled("│", Style::default().fg(turn_col))),
            Line::from(Span::styled("v", Style::default().fg(turn_col))),
        ])
        .alignment(Alignment::Center),
        turn_cols[1],
    );

    render_stage_row(f, v[3], &STAGES_ROW2, false);

    // 3-Pane Live Telemetry Deck filling the lower canvas cleanly
    let deck = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(32), Constraint::Percentage(40), Constraint::Percentage(28)])
        .split(v[4]);

    let inspector_lines = if let Some(inst) = focus {
        vec![
            Line::from(vec![Span::styled("Instance : ", Style::default().fg(SLATE_DIM)), Span::styled(&inst.id, Style::default().fg(TEAL).add_modifier(Modifier::BOLD))]),
            Line::from(vec![Span::styled("Harness  : ", Style::default().fg(SLATE_DIM)), Span::styled(format!(" {} ", inst.harness), harness_style(&inst.harness))]),
            Line::from(vec![Span::styled("Branch   : ", Style::default().fg(SLATE_DIM)), Span::raw(if inst.branch.is_empty() { "-" } else { &inst.branch })]),
            Line::from(vec![Span::styled("Diff SHA : ", Style::default().fg(SLATE_DIM)), Span::styled(if inst.diff_sha.is_empty() { "pending" } else { &inst.diff_sha }, Style::default().fg(AMBER))]),
            Line::from(vec![Span::styled("Tokens   : ", Style::default().fg(SLATE_DIM)), Span::raw(format!("{} in / {} out", token_count(inst.prompt_tokens), token_count(inst.completion_tokens)))]),
            Line::from(vec![Span::styled("Speed    : ", Style::default().fg(SLATE_DIM)), Span::styled(format!("{:.1} tok/s", inst.tok_per_s), Style::default().fg(AMBER))]),
            Line::from(vec![Span::styled("Est. cost  ", Style::default().fg(SLATE_DIM)), Span::raw(crate::run_cost_text(inst.cost_usd))]),
        ]
    } else {
        vec![Line::from(Span::styled("No active instance — press 'd' for live demo.", Style::default().fg(SLATE_DIM)))]
    };
    f.render_widget(
        Paragraph::new(inspector_lines).block(rounded_block(" Station Inspector ", SLATE_BORDER)),
        deck[0],
    );

    let feed: Vec<Line> = if app.events.is_empty() {
        vec![Line::from(Span::styled("  ▸ Awaiting pipeline transitions...", Style::default().fg(SLATE_DIM)))]
    } else {
        app.events
            .iter()
            .rev()
            .take(7)
            .rev()
            .map(|e| {
                let c = if e.style.contains("green") { EMERALD } else if e.style.contains("yellow") { AMBER } else if e.style.contains("red") { CORAL } else { TEAL };
                Line::from(vec![
                    Span::styled(format!(" {} ", e.instance_id), Style::default().fg(TEAL)),
                    Span::styled(format!("▸ {}", e.message), Style::default().fg(c)),
                ])
            })
            .collect()
    };
    f.render_widget(
        Paragraph::new(feed).wrap(Wrap { trim: true }).block(rounded_block(" Recent events · all runs ", SLATE_BORDER)),
        deck[1],
    );

    let mut details = vec![Line::styled(label, Style::default().fg(color).add_modifier(Modifier::BOLD))];
    if let Some(inst) = focus {
        details.push(Line::from(inst.raw_id.as_str()));
        details.push(Line::from(""));
        details.push(Line::from(if app.demo_mode {
            "Example run only."
        } else if waiting {
            "Review the request with wb status and this ID."
        } else {
            "Use wb status with this ID to review the recorded steps."
        }));
        details.push(Line::from("A $0 log entry can mean no price was available."));
    }
    f.render_widget(
        Paragraph::new(details).wrap(Wrap { trim: true }).block(rounded_block(" Selected run ", SLATE_BORDER)),
        deck[2],
    );
}

fn draw_proof_tab(f: &mut Frame, app: &App, area: Rect) {
    let Some(ref proof) = app.proof else {
        f.render_widget(
            Paragraph::new("No proofs/multi-harness-proof.json found. Run `wb prove` to generate live proof.")
                .block(rounded_block(" 5-Harness Live Engineering Proof ", SLATE_BORDER)),
            area,
        );
        return;
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(9), Constraint::Min(10)])
        .split(area);

    let header = Row::new(["Config", "Harness Setup", "Solved", "Models", "Time", "Tokens", "Est. USD"])
        .style(Style::default().fg(TEAL).add_modifier(Modifier::BOLD));
    let rows: Vec<Row> = proof
        .scorecard
        .iter()
        .map(|s| {
            let color = if s.solved == s.total && s.total > 0 { EMERALD } else if s.solved > 0 { AMBER } else { CORAL };
            let total = s.total_cost_usd.unwrap_or_default();
            let cases = proof.cells.iter().filter(|c| c.config_id == s.config_id);
            let incomplete = cases.clone().any(|c| !c.cost_usd.is_some_and(crate::has_run_price))
                || (!proof.cells.is_empty() && cases.count() != s.total);
            let estimate = if crate::has_run_price(total) && incomplete {
                "partial".into()
            } else {
                cost_cell(total)
            };
            Row::new([
                Cell::from(s.config_id.clone()).style(Style::default().fg(TEAL)),
                Cell::from(s.label.clone()),
                Cell::from(format!("{}/{} ({:.0}%)", s.solved, s.total, s.pass_rate_pct))
                    .style(Style::default().fg(color).add_modifier(Modifier::BOLD)),
                Cell::from(s.models_seen.join(", ")).style(Style::default().fg(SLATE_DIM)),
                Cell::from(format!("{:.1}s", s.total_duration_s)).style(Style::default().fg(AMBER)),
                Cell::from(token_count(s.total_tokens.unwrap_or_default())),
                Cell::from(estimate),
            ])
        })
        .collect();
    let score_tbl = Table::new(
        rows,
        [
            Constraint::Length(18),
            Constraint::Min(28),
            Constraint::Length(12),
            Constraint::Length(22),
            Constraint::Length(8),
            Constraint::Length(9),
            Constraint::Min(8),
        ],
    )
    .header(header)
    .block(rounded_block(
        format!(
            " 5-Harness Simultaneous Proof Scorecard ({} · Wall {:.1}s) ",
            proof.generated_at_utc, proof.wall_clock_seconds
        ),
        TEAL,
    ));
    f.render_widget(score_tbl, chunks[0]);

    let bottom = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(44), Constraint::Percentage(56)])
        .split(chunks[1]);

    let compact = bottom[0].width < 66;
    let cell_rows: Vec<Row> = proof
        .cells
        .iter()
        .map(|c| {
            let (badge, col) = match (c.solved, compact) {
                (true, true) => ("PASS", EMERALD),
                (false, true) => ("FAIL", CORAL),
                (true, false) => ("✓ SOLVED", EMERALD),
                (false, false) => ("x FAILED", CORAL),
            };
            Row::new([
                Cell::from(c.config_id.clone()).style(Style::default().fg(TEAL)),
                Cell::from(c.case_id.clone()),
                Cell::from(badge).style(Style::default().fg(col).add_modifier(Modifier::BOLD)),
                Cell::from(format!("{:.1}s", c.duration_s)),
                Cell::from(cost_cell(c.cost_usd.unwrap_or_default())),
            ])
        })
        .collect();
    let mut cstate = TableState::default();
    if !proof.cells.is_empty() {
        cstate.select(Some(app.selected_proof_cell.min(proof.cells.len() - 1)));
    }
    let cell_tbl = Table::new(
        cell_rows,
        [
            Constraint::Length(if compact { 8 } else { 17 }),
            Constraint::Min(if compact { 6 } else { 18 }),
            Constraint::Length(if compact { 7 } else { 9 }),
            Constraint::Length(if compact { 6 } else { 7 }),
            Constraint::Min(8),
        ],
    )
    .header(Row::new(["Config", "Bug Case", "Verdict", "Time", "Est. USD"]).style(Style::default().fg(TEAL)))
    .block(rounded_block(" 5 x 3 Verified Cells (↑/↓ to inspect patch) ", SLATE_BORDER))
    .row_highlight_style(Style::default().bg(Color::Rgb(28, 42, 58)));
    f.render_stateful_widget(cell_tbl, bottom[0], &mut cstate);

    let sel_cell = proof.cells.get(app.selected_proof_cell.min(proof.cells.len().saturating_sub(1)));
    let diff_lines: Vec<Line> = if let Some(c) = sel_cell {
        if c.patch_diff.is_empty() {
            vec![Line::from(Span::styled(
                format!("No diff recorded.\nEval: {}", c.eval_summary),
                Style::default().fg(SLATE_DIM),
            ))]
        } else {
            c.patch_diff
                .lines()
                .take(40)
                .map(|l| {
                    let st = if l.starts_with('+') && !l.starts_with("+++") {
                        Style::default().fg(EMERALD)
                    } else if l.starts_with('-') && !l.starts_with("---") {
                        Style::default().fg(CORAL)
                    } else if l.starts_with("@@") {
                        Style::default().fg(TEAL)
                    } else {
                        Style::default().fg(Color::Rgb(175, 185, 195))
                    };
                    Line::from(Span::styled(l.to_string(), st))
                })
                .collect()
        }
    } else {
        vec![]
    };
    let diff_title = sel_cell
        .map(|c| format!(" Verified Patch Diff: {} x {} ({} lines) ", c.config_id, c.case_id, c.diff_lines))
        .unwrap_or_else(|| " Patch Diff ".into());
    f.render_widget(
        Paragraph::new(diff_lines)
            .wrap(Wrap { trim: false })
            .block(rounded_block(diff_title, TEAL)),
        bottom[1],
    );
}

fn draw_harnesses_tab(f: &mut Frame, area: Rect) {
    let rows = vec![
        Row::new(["claude-cli", "Claude Code CLI / CLAUDE_CONFIG_DIR", "plan -> acceptEdits", "Drop-in consulting delivery"]),
        Row::new(["claude-openrouter", "Claude Code -> OpenRouter DeepSeek V4.1 Flash", "OS Vault key", "Anthropic-compatible cloud routing"]),
        Row::new(["agy-cli", "Google Antigravity CLI", "plan -> auto", "Frontier architecture & reasoning"]),
        Row::new(["pi-pareto", "Pi CLI -> OpenRouter `openrouter/auto-code` (small/med/high)", "Pareto router", "Session-aware cost/pass-rate routing"]),
        Row::new(["pi", "Pi Coding Agent (default configured provider/MCPs)", "Lightweight harness", "Fast day-to-day workspace tasks"]),
        Row::new(["pi-local", "Pi CLI + Local Qwen3.8-27B Pi LoRA (or local GGUF)", "Local model", "Lightweight prompt, local GPU"]),
        Row::new(["pi-openrouter", "Pi CLI + OpenRouter DeepSeek V4.1 Flash", "API billing", "Short coding tasks"]),
        Row::new(["claude-pareto", "Claude Code -> OpenRouter `openrouter/auto-code`", "Pareto router", "Claude tools + dynamic coding router"]),
        Row::new(["omp-yolo", "Oh-My-Pi (OMP) CLI (`omp -p --yolo`)", "Full plugin/MCP", "Legacy OMP workspace automation"]),
        Row::new(["codex-cli", "OpenAI Codex CLI (`codex exec --full-auto`)", "CLI account", "Parallel code editing & checks"]),
        Row::new(["dream-team", "Local Critic/Review + Frontier AGY/Claude Builder", "Hybrid", "Local review with cloud builds"]),
    ];
    let tbl = Table::new(
        rows,
        [Constraint::Length(18), Constraint::Min(30), Constraint::Length(19), Constraint::Min(28)],
    )
    .header(
        Row::new(["Profile", "Harness & Model Backend", "Mode / Auth", "Best Consulting Role"])
            .style(Style::default().fg(TEAL).add_modifier(Modifier::BOLD)),
    )
    .block(rounded_block(" Multi-Harness Routing Matrix (Pure Rust wb v1.0.0) ", TEAL));
    f.render_widget(tbl, area);
}

fn draw_commands_tab(f: &mut Frame, area: Rect) {
    let lines = vec![
        Line::from(Span::styled("  Pure Rust `wb` v1.2.0 — Interactive Wizard, Waiting Inbox & Detached Factory", Style::default().fg(TEAL).add_modifier(Modifier::BOLD))),
        Line::from(""),
        Line::from("  wb new        (aliases: start, init, wizard)                               # Guided wizard: picks folder, ready harness, task/file & launches"),
        Line::from("  wb inbox      (aliases: waiting, review)                                   # List runs waiting for your input + reasoning -> select to answer"),
        Line::from("  wb list       (alias: ls, `wb ls -w`)                                      # Numbered list of all active/waiting/finished runs"),
        Line::from("  wb attach     [1 | <id>]                                                   # Inspect actions taken + plan, reply to iterate, approve, or reject"),
        Line::from("  wb approve 1  |  wb reply 1 \"feedback\"  |  wb reject 1                     # One-command continuation shortcuts"),
        Line::from("  wb run \"Task\" --repo . --workflow explain-loop --profile pi --bg           # Direct detached launch (for scripts / Hermes Telegram)"),
        Line::from("  wb doctor  |  wb models  |  wb harnesses  |  wb scan .                     # Hardware/RAM guard, local LLMs, CLIs, Rust security scan"),
    ];
    f.render_widget(
        Paragraph::new(lines).block(rounded_block(" Pure Rust CLI Wizard & Continuation Commands ", TEAL)),
        area,
    );
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn frame(app: &App, width: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(width, 43)).unwrap();
        term.draw(|f| draw_ui(f, app)).unwrap();
        let buf = term.backend().buffer();
        (0..43)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn floor_uses_the_selected_run_without_inventing_check_results() {
        let mut app = App::new(std::path::PathBuf::new(), None, true);
        app.populate_demo();
        app.tab = 1;
        app.instances.truncate(1);
        app.instances[0].branch.clear();
        for (status, expected) in [
            ("awaiting_approval", "Needs review"),
            ("needs_input", "Needs input"),
            ("running", "Running"),
            ("blocked", "Held back"),
            ("failed", "Failed"),
            ("completed", "Finished"),
            ("queued", "Queued"),
        ] {
            app.instances[0].status = status.into();
            for width in [100, 140] {
                let view = frame(&app, width);
                assert!(view.contains(expected) && view.contains("wb status"), "{status} at {width}");
                if matches!(status, "awaiting_approval" | "needs_input") {
                    assert!(view.contains("Waiting"));
                }
                for claim in ["[✓]", "wb/isolated", "Prod-lock clear", "Neg test verify", "✓ 03 Critic"] {
                    assert!(!view.contains(claim), "{status} showed {claim}");
                }
            }
        }
        app.filter = HistoryFilter::Archived;
        let empty = frame(&app, 140);
        assert!(empty.contains("No run selected"));
        assert!(!empty.contains("wb status") && !empty.contains("[✓]"));
    }

    #[test]
    fn narrow_price_cells_do_not_clip_significant_digits() {
        assert_eq!(cost_cell(f64::NAN), "-");
        assert_eq!(cost_cell(0.0), "-");
        assert_eq!(cost_cell(0.000001), "<$0.0001");
        assert_eq!(cost_cell(0.0001), "$0.0001");
        assert_eq!(cost_cell(123.456), "$123.46");
        assert!(cost_cell(f64::MAX).len() <= 8);
    }

    #[test]
    fn dashboard_shows_per_run_estimates_and_coverage_without_implied_savings() {
        let mut app = App::new(std::path::PathBuf::new(), None, true);
        assert!(frame(&app, 140).contains("no runs loaded"));
        app.populate_demo();
        app.instances.truncate(3);
        app.instances[0].cost_usd = 0.0;
        app.instances[0].prompt_tokens = 13;
        app.instances[0].completion_tokens = 0;
        app.instances[1].cost_usd = 0.000001;
        app.instances[2].cost_usd = 0.0003;
        for width in [100, 140, 186] {
            let view = frame(&app, width);
            assert!(view.contains("2/3 loaded"), "{width}");
            assert!(view.contains("<$0.0001") && view.contains("$0.0003"), "{width}");
            for word in ["SPEND", "saved $", "Local GPU Offset", "$0.0000", "cheaper"] {
                assert!(!view.contains(word), "{word}");
            }
        }
        app.tab = 1;
        let detail = frame(&app, 140);
        assert!(detail.contains("unavailable") && detail.contains("13 in / - out"));
        assert!(!detail.contains("saved $"));
        app.filter = HistoryFilter::Archived;
        assert!(app.visible_instances().is_empty());
        assert!(!frame(&app, 140).contains("13 in / - out"));
        app.tab = 0;
        assert!(!frame(&app, 140).contains("$0.0000"));
        app.tab = 3;
        let routing = frame(&app, 186);
        for word in ["$0.00", "cheaper", "lower burn"] {
            assert!(!routing.contains(word));
        }
    }

    #[test]
    fn proof_keeps_unpriced_cases_and_flags_incomplete_estimates() {
        let mut app = App::new(std::path::PathBuf::new(), None, true);
        app.tab = 2;
        let proof = serde_json::json!({
            "scorecard": [{"config_id":"demo", "label":"Example", "solved":2, "total":3,
                "pass_rate_pct":66.7, "total_duration_s":3, "total_tokens":12, "total_cost_usd":0.0003}],
            "cells":[
                {"config_id":"demo", "case_id":"one", "solved":true, "duration_s":1, "diff_lines":2, "cost_usd":0.0003},
                {"config_id":"demo", "case_id":"two", "solved":false, "duration_s":1, "diff_lines":0, "cost_usd":null},
                {"config_id":"demo", "case_id":"three", "solved":true, "duration_s":1, "diff_lines":1}
            ],
        });
        app.proof = Some(serde_json::from_value(proof).unwrap());
        for width in [100, 140] {
            let view = frame(&app, width);
            assert!(view.contains("partial") && view.contains("$0.0003"), "{width}");
            assert!(view.contains("two") && view.contains("three"));
            assert!(view.contains("PASS") && view.contains("FAIL"), "{width}");
            assert!(!view.contains("$0.0000"));
        }
        let proof = app.proof.as_mut().unwrap();
        proof.cells[1].cost_usd = Some(0.01);
        proof.cells[2].cost_usd = Some(0.02);
        proof.scorecard[0].total_cost_usd = Some(0.0303);
        let full = frame(&app, 140);
        assert!(full.contains("$0.0303") && !full.contains("partial"));
    }
}
