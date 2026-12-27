//! The helpers of a conversation: list them, open one to follow its steps and report, open a step
//! whole, move between neighbours, or stop one.

use super::facts::Facts;
use super::steps_window::{is_back, scroll_key, thousands, StepView, MOST_WORDS};
use eva_tui::panels::{
    helper_name_width, helper_role, helper_row, helper_row_aligned, helper_state_word, helpers_end_row_in, helpers_head, HelperRow, HelperRowStyle, Step, StepState, Steps,
};
use eva_tui::{
    is_steps, markdown_lines, parse_command, Action, Command, Event, KeyCode, Keys, Line, Motion, Paint, Part, Press, Role, Screen, Typed, View, MARK,
};
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::time::{Duration, Instant};

/// Live helper progress in the zone is updated at most this often (4 times a second).
const HELPER_PACE: Duration = Duration::from_millis(250);

/// Whether an action asks to open the helpers list (with optional filter/target text).
pub(crate) fn asked(action: &Action, commands: &[Command]) -> Option<String> {
    match action {
        Action::Press(Press::Helpers) => Some(String::new()),
        Action::Submit(msg) if !msg.plain && !commands.is_empty() => match parse_command(&msg.text, commands) {
            Typed::Command { name, rest } if name == "helpers" => Some(rest),
            _ => None,
        },
        _ => None,
    }
}

/// Keeps the live helper rows of one turn in the zone, throttled to a few redraws per second, and
/// writes the one-line summary once the answer ends.
pub(crate) struct TurnHelpers {
    /// Helpers that were already finished before this turn began.
    prior_done: HashSet<String>,
    /// When helpers without their own clock began running.
    began: HashMap<String, Instant>,
    /// When the first helper of this turn began working, and when the last one ended.
    first_started: Option<Instant>,
    last_ended: Option<Instant>,
    /// This turn's helpers in the order they appeared, including those that finished during it.
    staged: Vec<HelperRow>,
    dirty: bool,
    drawn: Option<Instant>,
}

impl TurnHelpers {
    pub(crate) fn begin(facts: &Facts) -> Self {
        let prior_done = facts.all_helpers().into_iter().filter(|h| !is_open(h.state)).map(|h| h.id).collect();
        Self {
            prior_done,
            began: HashMap::new(),
            first_started: None,
            last_ended: None,
            staged: Vec::new(),
            dirty: false,
            drawn: None,
        }
    }

    /// A `TurnEvent::Helpers` crew just arrived; pull its current rows for this turn.
    pub(crate) fn on_crew<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, facts: &Facts) -> usize {
        self.pull(facts);
        self.flush(screen, true)
    }

    /// A `TurnEvent::Helper` arrived (from Work, daemon chat, or the local engine).
    pub(crate) fn on_event<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, facts: &mut Facts, mut row: HelperRow) -> usize {
        self.prior_done.remove(&row.id);
        let now = Instant::now();
        if row.state == StepState::Running {
            let started = *self.began.entry(row.id.clone()).or_insert(now);
            if row.time.is_none() {
                row.time = Some(now.saturating_duration_since(started)).filter(|t| t.as_secs() > 0);
            }
        } else if !is_open(row.state) {
            if let Some(started) = self.began.get(&row.id) {
                if row.time.is_none() {
                    row.time = Some(now.saturating_duration_since(*started)).filter(|t| t.as_secs() > 0);
                }
            }
        }
        let state_changed = facts.remember_helper(row);
        self.pull(facts);
        if state_changed || self.drawn.is_none_or(|t| t.elapsed() >= HELPER_PACE) {
            return self.flush(screen, true);
        }
        self.dirty = true;
        self.active_count()
    }

    /// Called on every status tick; refreshes from `facts.crew` or flushes staged progress at most
    /// every [`HELPER_PACE`].
    pub(crate) fn tick<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, facts: &Facts) -> usize {
        if self.drawn.is_some_and(|t| t.elapsed() < HELPER_PACE) {
            return self.active_count();
        }
        let had_crew = facts.crew.is_some();
        if had_crew {
            self.pull(facts);
        } else {
            let now = Instant::now();
            for row in self.staged.iter_mut().filter(|r| r.state == StepState::Running) {
                let Some(started) = self.began.get(&row.id) else { continue };
                let elapsed = now.saturating_duration_since(*started);
                if elapsed.as_secs() > 0 && row.time.is_none_or(|t| t.as_secs() != elapsed.as_secs()) {
                    (row.time, self.dirty) = (Some(elapsed), true);
                }
            }
        }
        if had_crew || self.dirty { self.flush(screen, false) } else { self.active_count() }
    }

    pub(crate) fn has_active(&self) -> bool {
        self.active_count() > 0
    }

    pub(crate) fn had_any(&self) -> bool {
        self.staged.iter().any(|h| h.state != StepState::Waiting)
    }

    /// Total steps reported by this turn's helpers so far.
    pub(crate) fn steps(&mut self, facts: &Facts) -> usize {
        if facts.crew.is_some() {
            self.pull(facts);
        }
        self.staged.iter().map(|h| h.steps).sum()
    }

    /// Clear the live zone rows of this turn and print the post-answer summary when helpers ran.
    pub(crate) fn end_turn<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, facts: &mut Facts, said_end: bool) -> io::Result<()> {
        if facts.crew.is_some() {
            self.pull(facts);
        }
        (screen.zone().helpers, screen.zone().helpers_from, facts.helpers) = (Vec::new(), 0, 0);
        let rows = std::mem::take(&mut self.staged);
        let first_started = self.first_started.take();
        let last_ended = self.last_ended.take();
        (self.dirty, self.drawn) = (false, None);
        for row in rows.iter().filter(|r| !is_open(r.state)) {
            self.prior_done.insert(row.id.clone());
            self.began.remove(&row.id);
        }
        if !screen.takes_text() || screen.motion() == Motion::Words {
            return Ok(());
        }
        let rows: Vec<HelperRow> = rows.into_iter().filter(|r| r.state != StepState::Waiting).collect();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        let wall = facts.helper_span(&ids).or_else(|| {
            let start = first_started?;
            let end = last_ended.unwrap_or_else(Instant::now);
            Some(end.saturating_duration_since(start))
        });
        let max_one = rows.iter().filter_map(|h| h.time).max();
        let elapsed = match (wall, max_one) {
            (Some(w), Some(m)) => Some(w.max(m)),
            (Some(w), None) => Some(w),
            (None, m) => m,
        };
        if let Some(line) = helpers_end_row_in(&rows, elapsed, screen.columns()) {
            if !said_end {
                screen.gap()?;
            }
            screen.rows(vec![line])?;
        }
        Ok(())
    }

    fn pull(&mut self, facts: &Facts) {
        let next: Vec<HelperRow> = facts.all_helpers().into_iter().filter(|h| !self.prior_done.contains(&h.id)).collect();
        if next != self.staged {
            let now = Instant::now();
            if self.first_started.is_none() && next.iter().any(|h| h.state != StepState::Waiting) {
                self.first_started = Some(now);
            }
            let newly_ended = next.iter().any(|h| {
                !is_open(h.state)
                    && self
                        .staged
                        .iter()
                        .find(|old| old.id == h.id)
                        .is_none_or(|old| is_open(old.state))
            });
            if newly_ended {
                self.last_ended = Some(now);
            }
            (self.staged, self.dirty) = (next, true);
        }
    }

    fn flush<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, force_time: bool) -> usize {
        let from = self.prior_done.len();
        if self.dirty || screen.zone_now().helpers != self.staged || screen.zone_now().helpers_from != from {
            (screen.zone().helpers, screen.zone().helpers_from) = (self.staged.clone(), from);
            (self.dirty, self.drawn) = (false, Some(Instant::now()));
        } else if force_time {
            self.drawn = Some(Instant::now());
        }
        self.active_count()
    }

    fn active_count(&self) -> usize {
        self.staged.iter().filter(|h| is_open(h.state)).count()
    }
}

fn is_open(state: StepState) -> bool {
    matches!(state, StepState::Running | StepState::Waiting)
}

fn find_helper<'a>(rows: &'a [HelperRow], query: &str) -> Option<(usize, &'a HelperRow)> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Ok(n) = q.parse::<usize>() {
        if n >= 1 && n <= rows.len() {
            return Some((n - 1, &rows[n - 1]));
        }
    }
    rows.iter()
        .enumerate()
        .find(|(_, h)| h.id.eq_ignore_ascii_case(q) || h.name.eq_ignore_ascii_case(q))
        .or_else(|| {
            let low = q.to_lowercase();
            rows.iter().enumerate().find(|(_, h)| h.name.to_lowercase().starts_with(&low))
        })
}

/// Open at a failure in this turn, otherwise at the first open helper or
/// the latest entry. Numbers and colours always follow launch order.
fn initial_selection(rows: &[HelperRow], live: &[HelperRow]) -> usize {
    live.iter()
        .rfind(|row| row.state == StepState::Failed)
        .and_then(|failed| rows.iter().position(|row| row.id == failed.id))
        .or_else(|| rows.iter().position(|row| is_open(row.state)))
        .unwrap_or_else(|| rows.len().saturating_sub(1))
}

/// Show the helpers list (or one helper when named in `rest`) until the person leaves, or until
/// `stays` says the screen is needed for a question.
pub(crate) fn helpers_window<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    facts: &Facts,
    rest: &str,
    stays: &mut dyn FnMut() -> bool,
) -> io::Result<()> {
    let rows = facts.all_helpers();
    if rows.is_empty() {
        return say_dim(screen, "No helper has worked in this conversation yet.");
    }
    let trimmed = rest.trim();
    if let Some(target) = trimmed.strip_prefix("stop ").or_else(|| trimmed.strip_prefix("STOP ")) {
        return stop_by_name(screen, facts, &rows, target);
    }
    let start_at = if trimmed.is_empty() {
        None
    } else {
        match find_helper(&rows, trimmed) {
            Some((idx, row)) => Some((idx, row.id.clone())),
            None => return say_dim(screen, &format!("No helper named \"{trimmed}\" in this conversation.")),
        }
    };

    if screen.motion() == Motion::Words {
        return match start_at {
            Some((idx, _)) => print_helper_words(screen, facts, &rows[idx], idx),
            None => print_list_words(screen, &rows, facts.crew.is_some()),
        };
    }

    let mode = match start_at {
        Some((idx, id)) => Mode::Detail(DetailState::new(id, is_open(rows[idx].state))),
        None => Mode::List { selected: initial_selection(&rows, &screen.zone_now().helpers), top: 0 },
    };
    let status = screen.zone_now().status.clone();
    screen.view(&mut HelpersView::new(facts, mode, rows, stays).with_status(status))
}

fn say_dim<K: Keys, W: Write>(screen: &mut Screen<K, W>, msg: &str) -> io::Result<()> {
    if screen.motion() == Motion::Words { screen.say(msg, Paint::dim) } else { screen.hint(msg) }
}

fn stop_by_name<K: Keys, W: Write>(screen: &mut Screen<K, W>, facts: &Facts, rows: &[HelperRow], target: &str) -> io::Result<()> {
    let Some((_, row)) = find_helper(rows, target) else {
        return say_dim(screen, &format!("No helper named \"{}\" in this conversation.", target.trim()));
    };
    if !is_open(row.state) {
        return say_dim(screen, &format!("{} is already {}.", row.name, helper_state_word(row.state)));
    }
    if facts.stop_helper(&row.id) {
        say_dim(screen, &format!("Stopped {}.", row.name))
    } else {
        say_dim(screen, "Helpers cannot be stopped from here.")
    }
}

/// Linear output of the helpers list for `Motion::Words`.
fn print_list_words<K: Keys, W: Write>(screen: &mut Screen<K, W>, rows: &[HelperRow], can_stop: bool) -> io::Result<()> {
    let columns = screen.columns();
    let name_w = helper_name_width(rows);
    let mut out = vec![helpers_head(rows, "", usize::MAX)];
    for (i, row) in rows.iter().enumerate() {
        let num = format!("{}. ", i + 1);
        out.push(Line::new().with(Role::Dim, &num).and(helper_row_aligned(row, i, HelperRowStyle::Crew, name_w, columns.saturating_sub(num.len()))));
    }
    let hint = if can_stop && rows.iter().any(|r| is_open(r.state)) {
        "Type /helpers <number or name> to read one, or /helpers stop <number or name> to stop one."
    } else {
        "Type /helpers <number or name> to read one."
    };
    out.push(Line::new().with(Role::Dim, hint));
    screen.rows(out.into_iter().flat_map(|row| row.wrap(columns, 2)).collect())
}

/// Linear output of one helper's header, steps, and report for `Motion::Words`.
fn print_helper_words<K: Keys, W: Write>(screen: &mut Screen<K, W>, facts: &Facts, row: &HelperRow, idx: usize) -> io::Result<()> {
    let columns = screen.columns();
    let mut out = detail_header_rows(row, idx, columns, false);
    let steps = facts.helper_steps(&row.id);
    out.extend(group_steps(&steps, columns).into_iter().flat_map(|item| item.rows));
    let words = facts.helper_words(&row.id);
    let md = markdown_lines(&words, columns);
    if !steps.is_empty() && !md.is_empty() {
        out.push(Line::new());
    }
    out.extend(md);
    let more = out.len().saturating_sub(MOST_WORDS);
    out.truncate(MOST_WORDS);
    if more > 0 {
        out.push(Line::new().with(Role::Dim, &format!("And {} more lines.", thousands(more))));
    }
    screen.rows(out)
}

#[derive(Default)]
struct MdCache {
    key: (String, usize, String),
    rows: Vec<Line>,
}

impl MdCache {
    fn lines(&mut self, id: &str, columns: usize, words: &str) -> &[Line] {
        if self.key.0 != id || self.key.1 != columns || self.key.2 != words {
            self.key = (id.into(), columns, words.into());
            self.rows = markdown_lines(words, columns);
        }
        &self.rows
    }
}

struct DetailState {
    id: String,
    top: usize,
    follow: bool,
    selected_step: Option<usize>,
}

impl DetailState {
    fn new(id: String, follow: bool) -> Self {
        Self { id, top: 0, follow, selected_step: None }
    }
}

enum Mode {
    List { selected: usize, top: usize },
    Detail(DetailState),
    StepWhole { back: DetailState, view: StepView },
}

/// Minimum window height to keep the usual conversation footer below the keys row.
const FOOTER_MIN_HEIGHT: usize = 12;

struct StepItem {
    rows: Vec<Line>,
    indices: Vec<usize>,
}

/// Group consecutive read/search/web steps using [`Steps`] so helper pages match the main view.
fn group_steps(steps: &[Step], columns: usize) -> Vec<StepItem> {
    let mut g = Steps::default();
    let mut items = Vec::new();
    let mut held: Vec<usize> = Vec::new();

    for (i, step) in steps.iter().enumerate() {
        if step.open() {
            if !held.is_empty() {
                let rows = g.flush(columns);
                if !rows.is_empty() {
                    items.push(StepItem { rows, indices: std::mem::take(&mut held) });
                }
            }
            items.push(StepItem { rows: vec![step.row(columns)], indices: vec![i] });
            continue;
        }
        let mut emitted = g.take(step.clone(), columns);
        if g.holds() {
            if !emitted.is_empty() {
                items.push(StepItem { rows: emitted, indices: std::mem::take(&mut held) });
            }
            held.push(i);
        } else {
            let own = emitted.pop();
            if !emitted.is_empty() {
                items.push(StepItem { rows: emitted, indices: std::mem::take(&mut held) });
            } else {
                held.clear();
            }
            if let Some(row) = own {
                items.push(StepItem { rows: vec![row], indices: vec![i] });
            }
        }
    }
    if !held.is_empty() {
        let rows = g.flush(columns);
        if !rows.is_empty() {
            items.push(StepItem { rows, indices: held });
        }
    }
    items
}

/// Only the highlighted helper is previewed, inside the temporary window.
/// Progress ticks and resizing need no further copies of a finished report.
#[derive(Default)]
struct Preview {
    row: HelperRow,
    lines: Vec<Line>,
}

impl Preview {
    fn lines(&mut self, row: &HelperRow, facts: &Facts) -> &[Line] {
        let old = &self.row;
        if old.id == row.id && old.state == row.state && old.task == row.task && old.doing == row.doing {
            return &self.lines;
        }
        self.row = row.clone();
        self.lines.clear();
        let mut add = |role, label: &str, text: &str| {
            let safe = eva_agent::secrets::without_locks(&eva_agent::secrets::without_keys(&eva_tui::clean(text)));
            let brief = eva_tui::clip(&safe, 120);
            if !brief.is_empty() {
                self.lines.push(Line::new().with(role, &format!("{label:<9}")).text(&brief));
            }
        };
        add(Role::Dim, "Task", &row.task);
        match row.state {
            StepState::Running => add(Role::Accent, "Working", &row.doing),
            StepState::Waiting => add(Role::Warn, "Waiting", &row.doing),
            StepState::Failed if !row.doing.is_empty() => add(Role::Bad, "Failed", &row.doing),
            state => {
                let (role, label) = match state {
                    StepState::Failed => (Role::Bad, "Failed"),
                    StepState::Refused => (Role::Dim, "Stopped"),
                    _ => (Role::Ok, "Result"),
                };
                let words = facts.helper_words(&row.id);
                let first = words.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
                add(role, label, first.trim_start_matches('#').trim());
            }
        }
        &self.lines
    }
}

fn list_keys(rows: &[HelperRow], selected: usize, can_stop: bool, room: usize) -> Line {
    let has = |state| rows.iter().enumerate().any(|(i, r)| i != selected && r.state == state);
    let jump = match (has(StepState::Failed), has(StepState::Waiting)) {
        (true, true) => "Tab failed/waiting · ",
        (true, false) => "Tab failed · ",
        (false, true) => "Tab waiting · ",
        _ => "",
    };
    let stop = if can_stop { "x stop · " } else { "" };
    let options = [
        format!("↑↓ choose · {jump}Enter open · {stop}Esc back"),
        format!("{jump}Enter · {stop}Esc"),
        format!("{jump}Enter · Esc"),
        if jump.is_empty() { "Enter · Esc" } else { "Tab · Enter · Esc" }.into(),
    ];
    let keys = options.iter().find(|s| eva_tui::width(s) <= room).map_or("Enter/Esc", String::as_str);
    Line::new().with(Role::Dim, keys).clip(room)
}

struct HelpersView<'a> {
    facts: &'a Facts,
    status: Vec<Part>,
    mode: Mode,
    stays: &'a mut dyn FnMut() -> bool,
    md_cache: MdCache,
    preview: Preview,
    last_rows: Vec<HelperRow>,
    last_page: usize,
    last_step_spans: Vec<(usize, usize)>,
    last_step_indices: Vec<Vec<usize>>,
    last_step_lines: usize,
    last_body_len: usize,
    last_running: bool,
}

impl<'a> HelpersView<'a> {
    fn new(facts: &'a Facts, mode: Mode, last_rows: Vec<HelperRow>, stays: &'a mut dyn FnMut() -> bool) -> Self {
        Self {
            facts,
            status: Vec::new(),
            mode,
            stays,
            md_cache: MdCache::default(),
            preview: Preview::default(),
            last_rows,
            last_page: 1,
            last_step_spans: Vec::new(),
            last_step_indices: Vec::new(),
            last_step_lines: 0,
            last_body_len: 0,
            last_running: false,
        }
    }

    fn with_status(mut self, status: Vec<Part>) -> Self {
        self.status = status;
        self
    }

    fn status_row(&self, columns: usize, height: usize) -> Option<Line> {
        if height < FOOTER_MIN_HEIGHT {
            return None;
        }
        let line = if !self.status.is_empty() {
            eva_tui::fit(&self.status, columns)
        } else {
            let working = self.last_rows.iter().any(|h| is_open(h.state));
            let mut status = self.facts.status(working);
            if !self.last_rows.is_empty() {
                status.places = None;
            }
            eva_tui::fit(&status.parts(), columns)
        };
        (!line.is_empty()).then_some(line)
    }

    fn render_list(&mut self, columns: usize, height: usize) -> Vec<Line> {
        let room = columns.saturating_sub(1).max(8);
        let before = std::mem::replace(&mut self.last_rows, self.facts.all_helpers());
        let status = self.status_row(columns, height);
        let Mode::List { selected, top } = &mut self.mode else { unreachable!() };
        if self.last_rows.is_empty() {
            return vec![
                Line::new().with(Role::Subheading, "Helpers"),
                Line::new().with(Role::Dim, "No helper has worked in this conversation yet."),
            ];
        }
        // Waiting slots can disappear and new helpers can arrive out of order.
        *selected = before.get(*selected)
            .and_then(|old| self.last_rows.iter().position(|row| row.id == old.id))
            .unwrap_or_else(|| (*selected).min(self.last_rows.len() - 1));
        let current = &self.last_rows[*selected];
        let can_stop = self.facts.crew.is_some() && is_open(current.state);
        let has_footer = height >= 4;
        let bottom = usize::from(has_footer) + usize::from(has_footer && status.is_some());
        // Reserve a separator and two lines so the list does not jump when
        // another helper has no task or no report.
        let preview = height >= 8;
        let page = height.saturating_sub(1 + bottom + if preview { 3 } else { 0 }).max(1);
        self.last_page = page;
        *top = (*top).clamp((*selected + 1).saturating_sub(page), (*selected).min(self.last_rows.len().saturating_sub(page)));

        let name_w = helper_name_width(&self.last_rows);
        let mut out = Vec::with_capacity(height);
        out.push(helpers_head(&self.last_rows, &format!("{} of {}", *selected + 1, self.last_rows.len()), room));
        out.extend(self.last_rows.iter().enumerate().skip(*top).take(page).map(|(i, row)| {
            helper_row_aligned(row, i, HelperRowStyle::List { selected: i == *selected }, name_w, room)
        }));
        if preview {
            out.push(Line::new());
            out.extend(self.preview.lines(current, self.facts).iter().cloned().map(|line| line.clip(room)));
        }
        if has_footer {
            out.resize(height - bottom, Line::new());
            out.push(list_keys(&self.last_rows, *selected, can_stop, room));
            if let Some(status) = status {
                out.push(status);
            }
        }
        out
    }

    fn render_detail(&mut self, columns: usize, height: usize) -> Vec<Line> {
        let room = columns.saturating_sub(1).max(8);
        self.last_rows = self.facts.all_helpers();
        let status = self.status_row(columns, height);
        let Mode::Detail(state) = &mut self.mode else { unreachable!() };
        if self.last_rows.is_empty() {
            return vec![Line::new().with(Role::Dim, "No helper to show.")];
        }
        let idx = self.last_rows.iter().position(|h| h.id == state.id).unwrap_or(0);
        let row = self.last_rows[idx].clone();
        state.id = row.id.clone();

        let header = detail_header_rows(&row, idx, room, true);
        let steps = self.facts.helper_steps(&row.id);
        let words = self.facts.helper_words(&row.id);
        let md_rows = self.md_cache.lines(&row.id, room, &words);
        let running = is_open(row.state);

        let step_room = if state.selected_step.is_some() { room.saturating_sub(2).max(8) } else { room };
        let grouped = group_steps(&steps, step_room);
        if let Some(sel) = state.selected_step {
            state.selected_step = (!grouped.is_empty()).then(|| sel.min(grouped.len() - 1));
        }

        let mut body = Vec::with_capacity(grouped.len() + md_rows.len() + 2);
        let mut spans = Vec::with_capacity(grouped.len());
        let mut indices = Vec::with_capacity(grouped.len());
        for (i, item) in grouped.into_iter().enumerate() {
            let start = body.len();
            if let Some(sel) = state.selected_step {
                for (n, line) in item.rows.into_iter().enumerate() {
                    let lead = if i == sel && n == 0 {
                        Line::new().with(Role::Accent, MARK).text(" ")
                    } else {
                        Line::new().text("  ")
                    };
                    body.push(lead.and(line));
                }
            } else {
                body.extend(item.rows);
            }
            spans.push((start, body.len()));
            indices.push(item.indices);
        }
        let step_lines = body.len();
        if !steps.is_empty() && !md_rows.is_empty() {
            body.push(Line::new());
        }
        body.extend(md_rows.iter().cloned());
        if body.is_empty() && running {
            body.extend(Line::new().with(Role::Dim, if row.doing.is_empty() { "Working…" } else { &row.doing }).wrap(room, 0));
        }

        let has_footer = height >= header.len() + 3;
        let bottom = usize::from(has_footer) + usize::from(has_footer && status.is_some());
        let page = height.saturating_sub(header.len() + bottom).max(1);
        let max_top = body.len().saturating_sub(page);
        state.top = if state.follow { max_top } else { state.top.min(max_top) };
        (self.last_page, self.last_step_spans, self.last_step_indices, self.last_step_lines, self.last_body_len, self.last_running) =
            (page, spans, indices, step_lines, body.len(), running);

        let mut out = Vec::with_capacity(height);
        out.extend(header);
        out.extend(body.into_iter().skip(state.top).take(page));
        if has_footer {
            out.resize(height - bottom, Line::new());
            out.push(detail_footer(room, !steps.is_empty(), self.last_rows.len() > 1));
            if let Some(status) = status {
                out.push(status);
            }
        }
        out
    }

    fn switch_neighbour(&mut self, delta: isize) {
        let Mode::Detail(state) = &mut self.mode else { return };
        if self.last_rows.is_empty() {
            return;
        }
        let idx = self.last_rows.iter().position(|h| h.id == state.id).unwrap_or(0);
        let next = (idx as isize + delta).clamp(0, (self.last_rows.len() - 1) as isize) as usize;
        if next != idx {
            let row = &self.last_rows[next];
            *state = DetailState::new(row.id.clone(), is_open(row.state));
        }
    }

    fn open_step_whole(&mut self) {
        let Mode::Detail(state) = &self.mode else { return };
        let steps = self.facts.helper_steps(&state.id);
        if steps.is_empty() {
            return;
        }
        let at = match state.selected_step.and_then(|sel| self.last_step_indices.get(sel)) {
            Some(group) => *group.first().unwrap_or(&0),
            None => {
                if state.top < self.last_step_lines {
                    self.last_step_spans
                        .iter()
                        .zip(&self.last_step_indices)
                        .rfind(|((start, _), _)| *start < state.top + self.last_page)
                        .and_then(|(_, group)| group.last().copied())
                        .unwrap_or(steps.len() - 1)
                } else {
                    steps.len() - 1
                }
            }
        }
        .min(steps.len() - 1);
        let idx = self.last_rows.iter().position(|h| h.id == state.id).unwrap_or(0);
        let name = self.last_rows.get(idx).map_or(state.id.as_str(), |h| h.name.as_str());
        let prefix = Line::new().with(helper_role(idx), name);
        let details = self.facts.helper_details(&state.id);
        let Mode::Detail(back) = std::mem::replace(&mut self.mode, Mode::List { selected: 0, top: 0 }) else { unreachable!() };
        self.mode = Mode::StepWhole { back, view: StepView::for_helper(prefix, steps, at, details) };
    }
}

impl View for HelpersView<'_> {
    fn rows(&mut self, columns: usize, height: usize) -> Vec<Line> {
        match &mut self.mode {
            Mode::List { .. } => self.render_list(columns, height),
            Mode::Detail(_) => self.render_detail(columns, height),
            Mode::StepWhole { view, .. } => view.render(columns, height),
        }
    }

    fn key(&mut self, ev: &Event) -> bool {
        let Event::Key(key) = ev else { return true };
        let plain = !key.modifiers.intersects(eva_tui::KeyModifiers::CONTROL | eva_tui::KeyModifiers::ALT);
        match &mut self.mode {
            Mode::List { selected, .. } => {
                if is_back(key.code) {
                    return false;
                }
                let Some(row) = self.last_rows.get((*selected).min(self.last_rows.len().saturating_sub(1))) else { return true };
                if scroll_key(key.code, selected, self.last_rows.len() - 1, self.last_page) {
                    return true;
                }
                match key.code {
                    KeyCode::Tab => {
                        let count = self.last_rows.len();
                        if let Some(at) = (1..count).map(|d| (*selected + d) % count)
                            .find(|&at| matches!(self.last_rows[at].state, StepState::Failed | StepState::Waiting))
                        {
                            *selected = at;
                        }
                    }
                    KeyCode::Enter | KeyCode::Right => self.mode = Mode::Detail(DetailState::new(row.id.clone(), is_open(row.state))),
                    KeyCode::Char('x' | 'X') if plain && is_open(row.state) => { self.facts.stop_helper(&row.id); }
                    _ => {}
                }
            }
            Mode::Detail(state) => {
                let (steps_len, step_lines, page, running) =
                    (self.last_step_spans.len(), self.last_step_lines, self.last_page.max(1), self.last_running);
                let max_top = self.last_body_len.saturating_sub(page);
                if is_back(key.code) {
                    let selected = self.last_rows.iter().position(|h| h.id == state.id).unwrap_or(0);
                    self.mode = Mode::List { selected, top: 0 };
                    return true;
                }
                match key.code {
                    KeyCode::Left => self.switch_neighbour(-1),
                    KeyCode::Right => self.switch_neighbour(1),
                    KeyCode::Enter => self.open_step_whole(),
                    _ if is_steps(ev) => self.open_step_whole(),
                    KeyCode::Char('x' | 'X') if plain && running => { self.facts.stop_helper(&state.id); }
                    KeyCode::Up | KeyCode::Char('k') => {
                        state.follow = false;
                        match state.selected_step {
                            Some(sel) if sel > 0 => {
                                let prev = sel - 1;
                                state.selected_step = Some(prev);
                                if let Some(&(start, _)) = self.last_step_spans.get(prev) {
                                    state.top = state.top.min(start);
                                }
                            }
                            Some(_) => state.top = 0,
                            None if state.top > 0 && state.top + page > step_lines => state.top -= 1,
                            None if steps_len > 0 => {
                                let pick = self
                                    .last_step_spans
                                    .iter()
                                    .rposition(|&(start, _)| start < state.top + page)
                                    .unwrap_or(steps_len - 1);
                                state.selected_step = Some(pick);
                            }
                            None => state.top = state.top.saturating_sub(1),
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        match state.selected_step {
                            Some(sel) if sel + 1 < steps_len => {
                                let next = sel + 1;
                                state.selected_step = Some(next);
                                if let Some(&(_, end)) = self.last_step_spans.get(next) {
                                    state.top = state.top.max(end.saturating_sub(page));
                                }
                            }
                            _ => (state.selected_step, state.top) = (None, (state.top + 1).min(max_top)),
                        }
                        state.follow = state.selected_step.is_none() && state.top >= max_top && running;
                    }
                    other if scroll_key(other, &mut state.top, max_top, page) => {
                        state.selected_step = (other == KeyCode::Home && steps_len > 0).then_some(0);
                        state.follow = state.selected_step.is_none() && state.top >= max_top && running;
                    }
                    _ => {}
                }
            }
            Mode::StepWhole { view, .. } => {
                if !view.handle_key(ev) {
                    let Mode::StepWhole { back, .. } = std::mem::replace(&mut self.mode, Mode::List { selected: 0, top: 0 }) else { unreachable!() };
                    self.mode = Mode::Detail(back);
                }
            }
        }
        true
    }

    fn stays(&mut self) -> bool {
        (self.stays)()
    }
}

fn detail_header_rows(helper: &HelperRow, idx: usize, columns: usize, clip_task: bool) -> Vec<Line> {
    let mut out = vec![helper_row(helper, idx, HelperRowStyle::Head, columns)];
    if !helper.task.is_empty() {
        let mut task = Line::new().text(&helper.task).wrap(columns, 0);
        if clip_task && task.len() > 2 {
            task.truncate(2);
            if let Some(last) = task.last_mut() {
                *last = std::mem::take(last).clip(columns.saturating_sub(1)).with(Role::Dim, "…");
            }
        }
        out.extend(task);
    }
    out.push(Line::new());
    out
}

fn detail_footer(columns: usize, has_steps: bool, has_neighbours: bool) -> Line {
    let parts = [Some("↑↓ scroll"), has_steps.then_some("Enter step"), has_neighbours.then_some("←→ helper"), Some("Esc back")];
    let text = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    Line::new().with(Role::Dim, &text).clip(columns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::details::{Detail, Details, ONLY_ITS_LINE};
    use crate::chat::helpers_seen::{Crew, Helpers};
    use crate::chat::turn::{watch, Approval, Decision, TurnEvent};
    use eva_harness::kept::KeptRow;
    use eva_tui::panels::{Step, StepKind};
    use eva_tui::testing::{ctrl, key, press, Paper, Reader, Script, Term};
    use eva_tui::{Depth, Editor, Signs, Theme};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, LazyLock, Mutex};

    struct FakeCrew {
        rows: Mutex<Vec<HelperRow>>,
        steps: Mutex<HashMap<String, Vec<Step>>>,
        words: Mutex<HashMap<String, String>>,
        details: Mutex<HashMap<String, Details>>,
        stopped: Mutex<Vec<String>>,
    }

    impl FakeCrew {
        fn new(rows: Vec<HelperRow>) -> Arc<Self> {
            Arc::new(Self {
                rows: Mutex::new(rows),
                steps: Mutex::new(HashMap::new()),
                words: Mutex::new(HashMap::new()),
                details: Mutex::new(HashMap::new()),
                stopped: Mutex::new(Vec::new()),
            })
        }

        fn set_steps(&self, id: &str, steps: Vec<Step>) {
            self.steps.lock().unwrap().insert(id.into(), steps);
        }

        fn set_words(&self, id: &str, words: &str) {
            self.words.lock().unwrap().insert(id.into(), words.into());
        }

        fn set_details(&self, id: &str, details: Details) {
            self.details.lock().unwrap().insert(id.into(), details);
        }
    }

    impl Helpers for FakeCrew {
        fn rows(&self) -> Vec<HelperRow> {
            self.rows.lock().unwrap().clone()
        }

        fn steps(&self, id: &str) -> Vec<Step> {
            self.steps.lock().unwrap().get(id).cloned().unwrap_or_default()
        }

        fn details(&self, id: &str) -> Option<Details> {
            self.details.lock().unwrap().get(id).cloned()
        }

        fn words(&self, id: &str) -> String {
            self.words.lock().unwrap().get(id).cloned().unwrap_or_default()
        }

        fn stop(&self, id: &str) {
            self.stopped.lock().unwrap().push(id.into());
            for row in self.rows.lock().unwrap().iter_mut() {
                if row.id == id {
                    row.state = StepState::Refused;
                    row.doing = "stopped".into();
                }
            }
        }
    }

    fn sample_crew() -> Arc<FakeCrew> {
        let crew = FakeCrew::new(vec![
            HelperRow {
                id: "h1".into(),
                name: "Benchmarks".into(),
                state: StepState::Running,
                doing: "reads crates/eva-tui/src/line.rs".into(),
                time: Some(Duration::from_secs(75)),
                task: "Check how fast the table layout is".into(),
                model: "Muse 30B".into(),
                steps: 2,
                filled: Some(38),
            },
            HelperRow {
                id: "h2".into(),
                name: "Reviewer".into(),
                state: StepState::Done,
                doing: "done".into(),
                time: Some(Duration::from_secs(240)),
                task: "Review error paths".into(),
                model: "Qwen 32B".into(),
                steps: 4,
                filled: Some(61),
            },
        ]);
        crew.set_steps("h1", vec![
            Step { id: "s1".into(), kind: StepKind::Read, state: StepState::Done, label: "Read src/line.rs".into(), note: String::new(), time: Some(Duration::from_secs(2)), path: None, added: 0, removed: 0 },
            Step { id: "s2".into(), kind: StepKind::Run, state: StepState::Running, label: "Running cargo bench".into(), note: String::new(), time: None, path: None, added: 0, removed: 0 },
        ]);
        crew.set_words("h1", "## Findings\n\n- `Line::clip` stays linear.\n- **No extra copy** on short rows.\n");
        let details = Details::new(|id| match id {
            "s1" => Ok(Detail {
                input: "src/line.rs".into(),
                output: "fn clip() {}".into(),
                rows: vec![
                    KeptRow { sign: '-', line: 1, text: "old".into() },
                    KeptRow { sign: '+', line: 1, text: "new".into() },
                ],
                ..Detail::default()
            }),
            _ => Err(ONLY_ITS_LINE.into()),
        });
        crew.set_details("h1", details);
        crew.set_steps("h2", vec![Step::said("r1", StepState::Done, "Read src/error.rs")]);
        crew.set_words("h2", "Everything looks **clean**.");
        crew
    }

    #[test]
    fn list_and_helper_match_design_sheet_at_80_and_120_columns() {
        let mk = |id: &str, name: &str, state, doing: &str, task: &str, steps, filled, secs| HelperRow {
            id: id.into(),
            name: name.into(),
            state,
            doing: doing.into(),
            time: Some(Duration::from_secs(secs)),
            task: task.into(),
            model: "Demo 32B".into(),
            steps,
            filled: Some(filled),
        };
        let crew = FakeCrew::new(vec![
            mk("h1", "Rates", StepState::Running, "Tracing requests to the carrier", "Trace carrier requests.", 5, 16, 23),
            mk("h2", "Payments", StepState::Running, "Comparing card checks", "Compare card checks for local and regional orders.", 3, 11, 20),
            mk("h3", "Cart", StepState::Done, "done", "Check cart size.", 2, 8, 12),
            mk("h4", "Tests", StepState::Running, "Running checkout tests", "Run checkout tests.", 4, 14, 19),
        ]);
        crew.set_steps("h2", vec![
            Step::said("s1", StepState::Done, "Read payments.py"),
            Step { time: Some(Duration::from_secs(2)), ..Step::said("s2", StepState::Done, "Ran python trace.py --card") },
            Step { time: Some(Duration::from_secs(3)), ..Step::said("s3", StepState::Running, "Comparing card checks") },
        ]);
        crew.set_words("h2", "### Card checks\nBoth zones use **one request** per card.\n");
        let facts = Facts { crew: Some(Crew(Arc::clone(&crew) as Arc<dyn Helpers>)), ..Facts::default() };
        let mut stays = || true;
        let mut view = HelpersView::new(&facts, Mode::List { selected: 1, top: 0 }, Vec::new(), &mut stays);
        let list80: Vec<String> = view.rows(80, 6).iter().map(Line::plain).collect();
        assert_eq!(list80, [
            "Helpers · 3 working · 1 done                                             2 of 4",
            "  ○ Rates    Tracing requests to the carrier          5 steps · 16% used · 23 s",
            "› ○ Payments Comparing card checks                    3 steps · 11% used · 20 s",
            "  ✓ Cart · done · 12 s",
            "  ○ Tests    Running checkout tests                   4 steps · 14% used · 19 s",
            "↑↓ choose · Enter open · x stop · Esc back",
        ]);
        let list120: Vec<String> = view.rows(120, 6).iter().map(Line::plain).collect();
        assert_eq!(list120[0], "Helpers · 3 working · 1 done                                                                                     2 of 4");
        assert_eq!(list120[2], "› ○ Payments Comparing card checks                                                            3 steps · 11% used · 20 s");

        // Open Payments: check exact helper layout and Markdown roles (Subheading + Bold).
        assert!(view.key(&press(KeyCode::Enter)));
        let detail = view.rows(80, 11);
        let plain: Vec<String> = detail.iter().map(Line::plain).collect();
        assert_eq!(plain, [
            "Payments · Demo 32B · 3 steps · 11% used · 20 s",
            "Compare card checks for local and regional orders.",
            "",
            "✓ Read payments.py",
            "✓ Ran python trace.py --card · 2 s",
            "○ Comparing card checks · 3 s",
            "",
            "Card checks",
            "Both zones use one request per card.",
            "",
            "↑↓ scroll · Enter step · ←→ helper · Esc back",
        ]);
        assert_eq!(detail[0].spans()[0].role, helper_role(1));
        assert_eq!(detail[7].spans()[0].role, Role::Subheading);
        assert!(detail[8].spans().iter().any(|s| s.role == Role::Bold && s.text == "one request"));
    }

    #[test]
    fn tab_visits_failed_and_waiting_helpers_and_refresh_keeps_the_selected_id() {
        let crew = sample_crew();
        let waiting = HelperRow {
            id: "h3".into(), name: "Docs".into(), state: StepState::Waiting,
            task: "Check examples".into(), doing: "waits for a free place".into(), ..HelperRow::default()
        };
        let failed = HelperRow {
            id: "h4".into(), name: "Tests".into(), state: StepState::Failed,
            task: "Verify all cases".into(), doing: "test timed out".into(), ..HelperRow::default()
        };
        crew.rows.lock().unwrap().extend([waiting, failed]);
        let facts = Facts { crew: Some(Crew(crew.clone())), ..Facts::default() };
        let rows = facts.all_helpers();
        assert_eq!(initial_selection(&rows, &rows), 3);
        assert_eq!(initial_selection(&rows, &[]), 0);
        let mut stays = || true;
        let mut view = HelpersView::new(&facts, Mode::List { selected: 0, top: 0 }, rows, &mut stays);
        let render = |view: &mut HelpersView<'_>, columns, height| {
            let lines = view.rows(columns, height);
            assert!(lines.len() <= height && lines.iter().all(|l| l.width() < columns));
            lines.iter().map(Line::plain).collect::<Vec<_>>().join("\n")
        };
        let shown = render(&mut view, 80, 14);
        assert!(shown.contains("Tab failed/waiting") && shown.contains("Task     Check how fast"));
        assert!(view.key(&press(KeyCode::Tab)));
        let waiting = render(&mut view, 80, 14);
        assert!(waiting.contains("› ○ Docs") && waiting.contains("Waiting  waits for a free place"), "{waiting}");
        crew.rows.lock().unwrap().remove(0);
        let narrow = render(&mut view, 24, 8);
        assert!(narrow.contains("› ○ Docs") && narrow.contains("Tab · Enter · Esc"), "{narrow}");
        assert!(view.key(&ctrl('x')));
        assert!(crew.stopped.lock().unwrap().is_empty());
        assert!(view.key(&press(KeyCode::Tab)));
        let failed = render(&mut view, 80, 12);
        assert!(failed.contains("› × Tests") && failed.contains("Failed   test timed out"));
        assert!(view.key(&press(KeyCode::Tab)));
        assert!(render(&mut view, 80, 12).contains("› ○ Docs"));
        assert!(view.key(&key('x')));
        assert_eq!(crew.stopped.lock().unwrap().as_slice(), ["h3"]);
    }

    #[test]
    fn selected_helper_result_is_clean_and_keeps_drafts_and_waiting_messages_intact() {
        let crew = sample_crew();
        let facts = Facts { crew: Some(Crew(crew.clone())), ..Facts::default() };
        let secret = "sample-value-418";
        crew.set_words("h2", &format!("\x1b[2JReviewed. {}={secret}\nAnother line", "password"));
        let keys = Script::new().sized(80, 14).now(press(KeyCode::Down)).now(press(KeyCode::Esc));
        let paper = Paper::default();
        let mut screen = Screen::new(keys, paper.clone(), Paint::PLAIN, Editor::default());
        screen.editor().set("Keep this draft");
        screen.zone().waiting = vec!["Also check the docs".into()];
        helpers_window(&mut screen, &facts, "", &mut || true).unwrap();
        let out = paper.text();
        assert!(out.contains("Task     Review error paths") && out.contains("Result   Reviewed."), "{out}");
        assert!(out.contains("[REDACTED]") && !out.contains(secret) && !out.contains("Another line"), "{out}");
        assert_eq!(screen.editor().text(), "Keep this draft");
        assert_eq!(screen.zone_now().waiting, ["Also check the docs"]);
        assert!(crew.stopped.lock().unwrap().is_empty());
    }

    #[test]
    fn list_detail_step_neighbour_stop_and_esc_back() {
        let crew = sample_crew();
        let facts = Facts { crew: Some(Crew(Arc::clone(&crew) as Arc<dyn Helpers>)), ..Facts::default() };
        let (mut screen, paper) = Reader::sit((80, 24), vec![
            // List opens with both helpers; Enter opens Benchmarks.
            ("Reviewer", vec![press(KeyCode::Enter)]),
            // Detail shows name, model, task, steps, and Markdown report; Up picks step 2, Up picks step 1, Enter opens step 1 whole.
            ("Line::clip", vec![press(KeyCode::Up), press(KeyCode::Up), press(KeyCode::Enter)]),
            // Step whole shows the diff from Details; Esc goes back to Detail.
            ("1 + new", vec![press(KeyCode::Esc)]),
            // Right goes to neighbour (Reviewer); Left goes back to Benchmarks.
            ("Check how fast", vec![press(KeyCode::Right)]),
            ("Review error paths", vec![press(KeyCode::Left)]),
            // x stops Benchmarks without asking; Esc returns to list; Esc again leaves to conversation.
            ("Check how fast", vec![key('x'), press(KeyCode::Esc)]),
            ("stopped", vec![press(KeyCode::Esc)]),
        ]);
        helpers_window(&mut screen, &facts, "", &mut || true).unwrap();
        assert_eq!(crew.stopped.lock().unwrap().as_slice(), ["h1"]);
        // Alt-screen returned cleanly to main screen.
        let mut term = Term::new(80, 24);
        term.feed(paper.text().as_bytes());
        assert!(term.all().iter().all(|row| eva_tui::width(row) < 80));
    }

    #[test]
    fn detail_follows_tail_while_running_and_pauses_on_scroll_up() {
        let lines: String = (1..=40).map(|n| format!("Line {n} of the helper report.\n")).collect();
        let crew = FakeCrew::new(vec![HelperRow {
            id: "h1".into(),
            name: "Scout".into(),
            state: StepState::Running,
            doing: "writing".into(),
            task: "Write report".into(),
            ..HelperRow::default()
        }]);
        crew.set_words("h1", &lines);
        let facts = Facts { crew: Some(Crew(Arc::clone(&crew) as Arc<dyn Helpers>)), ..Facts::default() };
        let mut stays = || true;
        let mut view = HelpersView::new(&facts, Mode::Detail(DetailState::new("h1".into(), true)), Vec::new(), &mut stays);
        let first = view.rows(80, 14).iter().map(Line::plain).collect::<Vec<_>>();
        assert!(first.iter().any(|r| r.contains("Line 40")), "{first:#?}");

        // Streaming new lines stays pinned at the end while following.
        crew.set_words("h1", &format!("{lines}Line 41 arrived.\n"));
        let followed = view.rows(80, 14).iter().map(Line::plain).collect::<Vec<_>>();
        assert!(followed.iter().any(|r| r.contains("Line 41")), "{followed:#?}");

        // Scrolling up stops following even when more lines arrive.
        assert!(view.key(&press(KeyCode::PageUp)));
        let paused = view.rows(80, 14).iter().map(Line::plain).collect::<Vec<_>>();
        let top_after_up = paused[3].clone();
        crew.set_words("h1", &format!("{lines}Line 41 arrived.\nLine 42 arrived.\n"));
        let stayed = view.rows(80, 14).iter().map(Line::plain).collect::<Vec<_>>();
        assert_eq!(stayed[3], top_after_up);
        assert!(!stayed.iter().any(|r| r.contains("Line 42")));

        // End jumps back to bottom and resumes following.
        assert!(view.key(&press(KeyCode::End)));
        let resumed = view.rows(80, 14).iter().map(Line::plain).collect::<Vec<_>>();
        assert!(resumed.iter().any(|r| r.contains("Line 42")));
    }

    #[test]
    fn ctrl_o_opens_step_whole_and_stays_closes_for_a_question() {
        let crew = sample_crew();
        let facts = Facts { crew: Some(Crew(Arc::clone(&crew) as Arc<dyn Helpers>)), ..Facts::default() };
        // Ctrl+O in detail opens the newest step whole.
        let mut stays = || true;
        let mut view = HelpersView::new(&facts, Mode::Detail(DetailState::new("h1".into(), false)), Vec::new(), &mut stays);
        let _ = view.rows(80, 24);
        assert!(view.key(&ctrl('o')));
        assert!(matches!(view.mode, Mode::StepWhole { .. }));
        let rows = view.rows(80, 24).iter().map(Line::plain).collect::<Vec<_>>();
        assert!(rows[0].contains("Step 2 of 2"), "{rows:#?}");
        assert!(view.key(&press(KeyCode::Esc)));
        assert!(matches!(view.mode, Mode::Detail(_)));

        // When stays returns false (Eva asked a question), helpers_window returns at once.
        let mut screen = Screen::new(Script::new().sized(80, 24), Vec::new(), Paint::PLAIN, Editor::default());
        let mut asked = 0usize;
        helpers_window(&mut screen, &facts, "", &mut || {
            asked += 1;
            asked < 2
        }).unwrap();
        assert_eq!(asked, 2);
    }

    #[test]
    fn motion_words_prints_list_and_helper_as_plain_lines_and_works_without_colour() {
        let crew = sample_crew();
        let facts = Facts { crew: Some(Crew(Arc::clone(&crew) as Arc<dyn Helpers>)), ..Facts::default() };
        static THEME: LazyLock<Theme> = LazyLock::new(Theme::terminal);
        let no_color = Paint::new(&THEME, Depth::None, Signs::Ascii);
        let paper = Paper::default();
        let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), no_color, Editor::default());
        screen.set_motion(Motion::Words);

        helpers_window(&mut screen, &facts, "", &mut || true).unwrap();
        helpers_window(&mut screen, &facts, "Benchmarks", &mut || true).unwrap();
        helpers_window(&mut screen, &facts, "stop 1", &mut || true).unwrap();

        let out = paper.text();
        assert!(!out.contains("\x1b[?1049h"), "motion words never uses alt-screen");
        assert!(!out.contains("\x1b[3"), "NO_COLOR emits no colour codes: {out}");
        assert!(out.contains("1. ") && out.contains("Benchmarks") && out.contains("Reviewer"), "{out}");
        assert!(out.contains("Muse 30B") && out.contains("Read src/line.rs") && out.contains("Line::clip"), "{out}");
        assert!(out.contains("Stopped Benchmarks."), "{out}");
    }

    #[test]
    fn without_crew_unknown_steps_and_words_are_left_out() {
        let facts = Facts::default();
        facts.remember_helper(HelperRow {
            id: "helper_1".into(),
            name: "Helper 1".into(),
            state: StepState::Running,
            doing: "works on: Read the prices".into(),
            task: "Read the prices".into(),
            ..HelperRow::default()
        });
        let paper = Paper::default();
        let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, Editor::default());
        screen.set_motion(Motion::Words);
        helpers_window(&mut screen, &facts, "", &mut || true).unwrap();
        helpers_window(&mut screen, &facts, "1", &mut || true).unwrap();
        let out = paper.text();
        assert!(!out.contains("/helpers stop"), "{out}");
        assert!(out.contains("Helper 1") && out.contains("Read the prices"), "{out}");
    }

    #[test]
    fn watch_shows_done_rows_opens_with_left_returns_on_question_and_prints_summary() {
        let one = |id: &str, name: &str, state, steps, secs| HelperRow {
            id: id.into(),
            name: name.into(),
            state,
            doing: "reads src/lib.rs".into(),
            time: Some(Duration::from_secs(secs)),
            task: format!("Inspect {name}"),
            model: "Muse 30B".into(),
            steps,
            filled: Some(30),
        };
        let crew = FakeCrew::new(vec![
            one("h1", "Benchmarks", StepState::Running, 10, 180),
            one("h2", "Reviewer", StepState::Done, 8, 240),
            one("h3", "Tests", StepState::Done, 12, 120),
            one("h4", "Docs", StepState::Done, 8, 200),
        ]);
        let (tx, rx) = channel();
        let crew_for_thread = Arc::clone(&crew);
        let answered = Arc::new(Mutex::new(None::<Decision>));
        let answered_tx = Arc::clone(&answered);
        let (mut screen, paper) = Reader::sit((80, 24), vec![
            // Zone shows live running + done rows and the hint; Left on empty line opens list.
            ("Benchmarks", vec![press(KeyCode::Left)]),
            // Inside the helpers list, Eva's approval question brings the person back at once; answer 1 + Enter.
            ("Allow once", vec![key('1'), press(KeyCode::Enter)]),
        ]);
        let producer = std::thread::spawn(move || {
            let _ = tx.send(TurnEvent::Helpers(crew_for_thread as Arc<dyn Helpers>));
            // Wait until the user opened the helpers list (alt-screen entered).
            std::thread::sleep(Duration::from_millis(120));
            let _ = tx.send(TurnEvent::Approval(Approval {
                title: "Run cargo test".into(),
                detail: "cargo test".into(),
                change: None,
                cut: false,
                why: String::new(),
                yes: "Allow once".into(),
                no: None,
                always: None,
                tool: false,
                everything: None,
                until: None,
                reply: Box::new(move |d| {
                    *answered_tx.lock().unwrap() = Some(d);
                    Ok(())
                }),
                local: None,
                gone: Box::new(|| None),
            }));
            let _ = tx.send(TurnEvent::Text("All four helpers finished.\n".into()));
            let _ = tx.send(TurnEvent::Done(None));
        });
        let mut facts = Facts::default();
        watch(&mut screen, &rx, false, &mut facts, &mut || {}).unwrap();
        producer.join().unwrap();
        assert_eq!(*answered.lock().unwrap(), Some(Decision::Once));

        let shown = eva_tui::testing::show(paper.text().as_bytes(), 80).join("\n");
        assert!(shown.contains("4 helpers · 38 steps · 4 min · ← shows them"), "missing summary line:\n{shown}");

        // A second turn with no new helpers must NOT re-show Turn 1's finished helpers or print another summary.
        crew.rows.lock().unwrap().iter_mut().for_each(|h| h.state = StepState::Done);
        let (tx2, rx2) = channel();
        let _ = tx2.send(TurnEvent::Text("Second turn.\n".into()));
        let _ = tx2.send(TurnEvent::Done(None));
        let paper2 = Paper::default();
        let mut screen2 = Screen::new(Script::new().sized(80, 24), paper2.clone(), Paint::PLAIN, Editor::default());
        watch(&mut screen2, &rx2, false, &mut facts, &mut || {}).unwrap();
        let shown2 = eva_tui::testing::show(paper2.text().as_bytes(), 80).join("\n");
        assert!(!shown2.contains("4 helpers"), "turn 2 must not repeat turn 1 helpers:\n{shown2}");
        // Yet the helpers list still holds all helpers of the conversation afterwards!
        assert_eq!(facts.all_helpers().len(), 4);
    }

    #[test]
    fn turn_helpers_throttles_same_state_updates_and_flushes_state_changes_at_once() {
        let mut screen = Screen::new(Script::new().sized(80, 24), Vec::new(), Paint::PLAIN, Editor::default());
        let mut facts = Facts::default();
        let mut th = TurnHelpers::begin(&facts);
        let mk = |state, doing: &str| HelperRow {
            id: "h1".into(),
            name: "Scout".into(),
            state,
            doing: doing.into(),
            ..HelperRow::default()
        };
        // First event (new helper) flushes immediately.
        assert_eq!(th.on_event(&mut screen, &mut facts, mk(StepState::Running, "reads a.rs")), 1);
        assert_eq!(screen.zone_now().helpers[0].doing, "reads a.rs");
        // Immediate same-state update is staged, not redrawn yet (throttled within 250ms).
        assert_eq!(th.on_event(&mut screen, &mut facts, mk(StepState::Running, "reads b.rs")), 1);
        assert_eq!(screen.zone_now().helpers[0].doing, "reads a.rs");
        // State transition (Running -> Done) flushes immediately and stays in zone until turn end.
        assert_eq!(th.on_event(&mut screen, &mut facts, mk(StepState::Done, "done")), 0);
        assert_eq!(screen.zone_now().helpers.len(), 1);
        assert_eq!(screen.zone_now().helpers[0].state, StepState::Done);
    }

    #[test]
    fn end_turn_skips_unstarted_waiting_helpers_and_uses_crew_wall_clock_span() {
        struct TimedCrew {
            rows: Vec<HelperRow>,
            wall: Duration,
        }
        impl Helpers for TimedCrew {
            fn rows(&self) -> Vec<HelperRow> { self.rows.clone() }
            fn steps(&self, _: &str) -> Vec<Step> { Vec::new() }
            fn details(&self, _: &str) -> Option<Details> { None }
            fn words(&self, _: &str) -> String { String::new() }
            fn stop(&self, _: &str) {}
            fn span(&self, _: &[&str]) -> Option<Duration> { Some(self.wall) }
        }

        // Serial helpers: individual max is 30 s, wall-clock span is 1 min 13 s; unstarted waiting helper excluded.
        let crew = Arc::new(TimedCrew {
            rows: vec![
                HelperRow { id: "h1".into(), name: "Benchmarks".into(), state: StepState::Done, steps: 8, time: Some(Duration::from_secs(25)), ..HelperRow::default() },
                HelperRow { id: "h2".into(), name: "Prices".into(), state: StepState::Done, steps: 9, time: Some(Duration::from_secs(30)), ..HelperRow::default() },
                HelperRow { id: "h3".into(), name: "Licences".into(), state: StepState::Done, steps: 7, time: Some(Duration::from_secs(18)), ..HelperRow::default() },
                HelperRow { id: "h4".into(), name: "Speed".into(), state: StepState::Waiting, doing: "waits for its turn".into(), ..HelperRow::default() },
            ],
            wall: Duration::from_secs(73),
        });
        let paper = Paper::default();
        let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, Editor::default());
        let mut facts = Facts::default();
        let mut th = TurnHelpers::begin(&facts);
        facts.crew = Some(Crew(crew));
        th.on_crew(&mut screen, &facts);
        th.end_turn(&mut screen, &mut facts, false).unwrap();
        let shown = eva_tui::testing::show(paper.text().as_bytes(), 80).join("\n");
        assert!(
            shown.contains("3 helpers · 24 steps · 1 min 13 s · ← shows them"),
            "expected wall-clock 1 min 13 s and 3 started helpers:\n{shown}"
        );
    }

    #[test]
    fn list_and_detail_keep_usual_footer_at_twelve_rows_and_keys_alone_below() {
        let crew = sample_crew();
        let facts = Facts {
            allowed: crate::asking_off::Allowed { words: "Smart".into(), all: false },
            model: "Demo 32B".into(),
            place: crate::chat::place::Place { folder: "demo-shop".into(), branch: "main".into(), ..Default::default() },
            title: "Speed up checkout".into(),
            crew: Some(Crew(Arc::clone(&crew) as Arc<dyn Helpers>)),
            ..Facts::default()
        };
        let mut stays = || true;
        let mut view = HelpersView::new(&facts, Mode::List { selected: 0, top: 0 }, Vec::new(), &mut stays);

        // At 12 rows: usual footer is the last row, keys row directly above it.
        let list12: Vec<String> = view.rows(80, 12).iter().map(Line::plain).collect();
        assert_eq!(list12.len(), 12);
        assert_eq!(list12[10], "↑↓ choose · Enter open · x stop · Esc back");
        assert!(list12[11].starts_with("Smart · Demo 32B · demo-shop main") && list12[11].ends_with("Speed up checkout"), "{:?}", list12[11]);

        // Below 12 rows: keys alone as the last row.
        let list11: Vec<String> = view.rows(80, 11).iter().map(Line::plain).collect();
        assert_eq!(list11.len(), 11);
        assert_eq!(list11[10], "↑↓ choose · Enter open · x stop · Esc back");
        assert!(!list11.iter().any(|r| r.contains("Speed up checkout")));

        // Helper page at 12 rows and at 11 rows.
        assert!(view.key(&press(KeyCode::Enter)));
        let detail12: Vec<String> = view.rows(80, 12).iter().map(Line::plain).collect();
        assert_eq!(detail12.len(), 12);
        assert_eq!(detail12[10], "↑↓ scroll · Enter step · ←→ helper · Esc back");
        assert!(detail12[11].starts_with("Smart · Demo 32B · demo-shop main") && detail12[11].ends_with("Speed up checkout"), "{:?}", detail12[11]);

        let detail11: Vec<String> = view.rows(80, 11).iter().map(Line::plain).collect();
        assert_eq!(detail11.len(), 11);
        assert_eq!(detail11[10], "↑↓ scroll · Enter step · ←→ helper · Esc back");
        assert!(!detail11.iter().any(|r| r.contains("Speed up checkout")));
    }

    #[test]
    fn detail_groups_consecutive_reads_and_enter_opens_in_step_view() {
        let crew = FakeCrew::new(vec![HelperRow {
            id: "h1".into(),
            name: "Benchmarks".into(),
            state: StepState::Done,
            doing: "done".into(),
            task: "Inspect files".into(),
            model: "Demo 32B".into(),
            steps: 3,
            ..HelperRow::default()
        }]);
        crew.set_steps("h1", vec![
            Step { kind: StepKind::Read, ..Step::said("r1", StepState::Done, "Read README.md") },
            Step { kind: StepKind::Read, ..Step::said("r2", StepState::Done, "Read shop.txt") },
            Step { kind: StepKind::Run, ..Step::said("c1", StepState::Done, "Ran cargo test") },
        ]);
        crew.set_details("h1", Details::new(|id| match id {
            "r1" => Ok(Detail { input: "README.md".into(), output: "Readme body".into(), ..Detail::default() }),
            "r2" => Ok(Detail { input: "shop.txt".into(), output: "Shop body".into(), ..Detail::default() }),
            "c1" => Ok(Detail { input: "cargo test".into(), output: "ok".into(), ..Detail::default() }),
            _ => Err(ONLY_ITS_LINE.into()),
        }));
        let facts = Facts { crew: Some(Crew(Arc::clone(&crew) as Arc<dyn Helpers>)), ..Facts::default() };
        let mut stays = || true;
        let mut view = HelpersView::new(&facts, Mode::Detail(DetailState::new("h1".into(), false)), Vec::new(), &mut stays);

        let detail: Vec<String> = view.rows(80, 11).iter().map(Line::plain).collect();
        assert_eq!(detail[3], "✓ Read README.md and shop.txt");
        assert_eq!(detail[4], "✓ Ran cargo test");

        // Up selects `Ran cargo test`; Enter opens Step 3 of 3 (not step 2!).
        assert!(view.key(&press(KeyCode::Up)));
        assert!(view.key(&press(KeyCode::Enter)));
        let step3: Vec<String> = view.rows(80, 20).iter().map(Line::plain).collect();
        assert!(step3[0].contains("Step 3 of 3") && step3[1].contains("Ran cargo test"), "{step3:#?}");
        assert!(view.key(&press(KeyCode::Esc)));

        // Up again selects the grouped reads row; Enter opens Step 1 of 3 (README.md), Right moves to Step 2 of 3 (shop.txt).
        let _ = view.rows(80, 11);
        assert!(view.key(&press(KeyCode::Up)));
        assert!(view.key(&press(KeyCode::Enter)));
        let step1: Vec<String> = view.rows(80, 20).iter().map(Line::plain).collect();
        assert!(step1[0].contains("Step 1 of 3") && step1[1].contains("Read README.md"), "{step1:#?}");
        assert!(view.key(&press(KeyCode::Right)));
        let step2: Vec<String> = view.rows(80, 20).iter().map(Line::plain).collect();
        assert!(step2[0].contains("Step 2 of 3") && step2[1].contains("Read shop.txt"), "{step2:#?}");
    }
}
