//! In-memory RGB raster chart for opt-in terminal image previews of time-series tables.
//!
//! Conservative by design: only finite, non-negative, comparable time-series tables produce a
//! picture, and two-series charts require compatible explicit units on a shared zero-based scale.

use super::{
    cell, is_non_measure_header, is_time_axis, parse_measure_cell, pick_label_col, strip_decor,
    values_are_comparable, Dim, MAX_RECORDS, MAX_WIDTH, MIN_WIDTH,
};
use crate::motion::{motion, Motion};
use crate::paint::{Depth, Paint};
use crate::signs::Signs;
use crate::text::{clip, width as text_width};
use crate::theme::Role;

const IMG_W: u32 = 900;
const IMG_H: u32 = 330;
const MAX_FINITE_VALUE: f64 = 1e15;
const MAX_SERIES_RATIO: f64 = 25.0;

// Dark navy canvas, restrained slate grid, cyan & gold series matching Eva's night palette.
const BG_OUTER: [u8; 3] = [13, 20, 34];
const BG_PLOT: [u8; 3] = [18, 28, 46];
const PLOT_BORDER: [u8; 3] = [38, 54, 82];
const GRID_LINE: [u8; 3] = [33, 47, 72];
const AXIS_ZERO: [u8; 3] = [74, 96, 132];
const TICK_MARK: [u8; 3] = [62, 82, 114];
const LABEL_TEXT: [u8; 3] = [156, 174, 202];
const SERIES_RGB: [[u8; 3]; 2] = [[56, 189, 248], [246, 199, 102]];
const SERIES_LEGEND_ROLES: [Role; 2] = [Role::Accent, Role::Warn];
const SERIES_MARKERS: [&str; 2] = ["●", "◆"];
const GLYPH_W: i32 = 5;
const GLYPH_H: i32 = 7;
const GLYPH_ADV: i32 = 6;
const LABEL_SCALE: i32 = 2;

/// Render a time-series table as an opaque RGB picture and a short styled legend beneath it, or
/// `None` when the table or terminal does not suit a raster chart.
pub(super) fn picture(
    head: &[String],
    rows: &[Vec<String>],
    columns: usize,
    paint: Paint,
) -> Option<(crate::InlinePicture, String)> {
    picture_with(head, rows, columns, paint, motion())
}

fn picture_with(
    head: &[String],
    rows: &[Vec<String>],
    columns: usize,
    paint: Paint,
    move_kind: Motion,
) -> Option<(crate::InlinePicture, String)> {
    let (w, h, rgb, legend) = render_rgb_with(head, rows, columns, paint, move_kind)?;
    crate::InlinePicture::from_rgb(w, h, &rgb).map(|pic| (pic, legend))
}

fn render_rgb_with(
    head: &[String],
    rows: &[Vec<String>],
    columns: usize,
    paint: Paint,
    move_kind: Motion,
) -> Option<(u32, u32, Vec<u8>, String)> {
    if columns < MIN_WIDTH
        || matches!(paint.depth(), Depth::Plain | Depth::None)
        || paint.signs() == Signs::Ascii
        || paint.is_tagged()
        || move_kind == Motion::Words
        || head.len() < 2
        || rows.len() < 2
    {
        return None;
    }

    let cleaned = clean_rows(rows, head.len());
    let data = strip_trailing_summaries(&cleaned);
    if !(5..=MAX_RECORDS).contains(&data.len()) {
        return None;
    }

    let label_col = pick_label_col(head, data)?;
    let labels: Vec<&str> = data
        .iter()
        .map(|r| strip_decor(cell(r, label_col)))
        .collect();
    if labels
        .iter()
        .enumerate()
        .any(|(i, l)| l.is_empty() || labels[..i].contains(l))
    {
        return None;
    }
    if !is_time_axis(&labels) {
        return None;
    }

    let mut series = Vec::new();
    for col in (0..head.len()).filter(|&c| c != label_col) {
        match analyze_series_column(&head[col], data, col) {
            ColAnalysis::Series(s) => series.push(s),
            ColAnalysis::NotNumeric => {}
            ColAnalysis::Invalid => return None,
        }
    }

    validate_series_selection(&series)?;

    let y_axis = compute_y_axis(&series)?;
    let rgb = draw_chart_rgb(&series, &labels, &y_axis);
    let width = columns.min(MAX_WIDTH);
    let legend = format_legend(&labels, &series, width, paint)?;

    debug_assert!(!legend.starts_with('\n') && !legend.ends_with('\n'));
    Some((IMG_W, IMG_H, rgb, legend))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExplicitUnit {
    Percent,
    Currency(u8),
    Time,
    Bytes,
    RequestsPerSec,
    OpsPerSec,
    QueriesPerSec,
    FramesPerSec,
    Throughput,
    Frequency,
    Power,
    Energy,
}

#[derive(Clone, Copy, Debug)]
struct HeaderUnit {
    unit: ExplicitUnit,
    scale: f64,
}

struct Series {
    name: String,
    unit: Option<ExplicitUnit>,
    binary_bytes: bool,
    values: Vec<f64>,
    raw: Vec<String>,
}

struct YAxis {
    ceiling: f64,
    ticks: [String; 5],
}

struct ChartLayout {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    x_start: f64,
    x_span: f64,
}

enum ColAnalysis {
    Series(Series),
    NotNumeric,
    Invalid,
}

fn clean_rows(rows: &[Vec<String>], expected_cols: usize) -> Vec<Vec<String>> {
    rows.iter()
        .filter(|r| !is_empty_or_rule_row(r))
        .map(|r| {
            let mut v = r.clone();
            if v.len() < expected_cols {
                v.resize(expected_cols, String::new());
            }
            v
        })
        .collect()
}

fn is_empty_or_rule_row(row: &[String]) -> bool {
    row.iter().all(|c| {
        let t = c.trim();
        t.is_empty() || t.bytes().all(|b| matches!(b, b'-' | b':' | b'=' | b' '))
    })
}

fn strip_trailing_summaries(rows: &[Vec<String>]) -> &[Vec<String>] {
    let mut end = rows.len();
    while end >= 3 {
        let row = &rows[end - 1];
        let c0 = strip_decor(cell(row, 0)).to_ascii_lowercase();
        let t0 = c0.trim_end_matches(':').trim();
        let is_summary = if is_summary_label(t0) {
            true
        } else if (t0.is_empty() || t0.bytes().all(|b| b.is_ascii_digit())) && row.len() >= 2 {
            let c1 = strip_decor(cell(row, 1)).to_ascii_lowercase();
            is_summary_label(c1.trim_end_matches(':').trim())
        } else {
            false
        };
        if is_summary {
            end -= 1;
        } else {
            break;
        }
    }
    &rows[..end]
}

fn is_summary_label(label: &str) -> bool {
    matches!(
        label,
        "total"
            | "totals"
            | "sum"
            | "subtotal"
            | "sub-total"
            | "grand total"
            | "all"
            | "average"
            | "avg"
            | "mean"
            | "overall"
            | "ytd"
            | "fy"
            | "full year"
            | "annual"
            | "yearly"
            | "h1"
            | "h2"
    ) || label.starts_with("total ")
        || label.ends_with(" total")
}

fn analyze_series_column(header: &str, rows: &[Vec<String>], col: usize) -> ColAnalysis {
    if is_non_measure_header(header) {
        return ColAnalysis::NotNumeric;
    }

    let mut parsed = Vec::with_capacity(rows.len());
    let mut raw = Vec::with_capacity(rows.len());
    let mut missing = 0usize;

    for r in rows {
        let c = strip_decor(cell(r, col));
        if let Some(p) = parse_measure_cell(c) {
            parsed.push(p);
            raw.push(c.to_string());
        } else {
            missing += 1;
        }
    }

    if missing > 0 {
        // Partially numeric columns indicate malformed or missing data rather than a text note.
        // Unsupported notation must not silently drop a series from the plot.
        let numeric = rows.iter().any(|r| {
            let text = strip_decor(cell(r, col)).trim_start_matches(['+', '-', '$', '€', '£']);
            text.starts_with(|c: char| c.is_ascii_digit())
        });
        return if numeric || !parsed.is_empty() || parse_header_unit(header).is_some() {
            ColAnalysis::Invalid
        } else {
            ColAnalysis::NotNumeric
        };
    }

    if parsed
        .iter()
        .any(|p| !p.value.is_finite() || p.value < 0.0 || p.value > MAX_FINITE_VALUE)
    {
        return ColAnalysis::Invalid;
    }

    if parsed.iter().all(|p| p.bare_year) {
        return ColAnalysis::NotNumeric;
    }

    if let Some(mut ints) = parsed
        .iter()
        .map(|p| p.bare_int)
        .collect::<Option<Vec<i64>>>()
    {
        ints.sort_unstable();
        if ints.len() >= 3
            && (ints[0] == 0 || ints[0] == 1)
            && ints.windows(2).all(|w| w[1] == w[0] + 1)
        {
            return ColAnalysis::NotNumeric;
        }
    }

    let mut cell_dim: Option<Dim> = None;
    for p in parsed.iter().filter(|p| !p.bare_zero) {
        match cell_dim {
            None => cell_dim = Some(p.dim),
            Some(d) if d == p.dim => {}
            Some(_) => return ColAnalysis::Invalid,
        }
    }
    let cell_dim = cell_dim.unwrap_or(Dim::Plain);
    let cell_unit = dim_to_explicit(cell_dim);

    let header_unit = parse_header_unit(header);

    let (unit, scale) = match (header_unit, cell_unit) {
        (Some(hu), Some(cu)) => {
            if hu.unit != cu {
                return ColAnalysis::Invalid;
            }
            // Cell already carried its own unit & magnitude (e.g. "$12k" under "Revenue (USD)").
            // Reject conflicting scale hints like "($k)" paired with "$12,000" to avoid double scaling.
            if (hu.scale - 1.0).abs() > 1e-9 {
                return ColAnalysis::Invalid;
            }
            (Some(cu), 1.0)
        }
        (Some(hu), None) => {
            // Avoid double-scaling cells like "12k" when the header already scales (e.g. "($k)").
            if (hu.scale - 1.0).abs() > 1e-9
                && raw
                    .iter()
                    .any(|s| s.ends_with(['k', 'K', 'm', 'M', 'b', 'B', 't', 'T']))
            {
                return ColAnalysis::Invalid;
            }
            (Some(hu.unit), hu.scale)
        }
        (None, Some(cu)) => (Some(cu), 1.0),
        (None, None) => (None, 1.0),
    };

    let mut values = Vec::with_capacity(parsed.len());
    for p in &parsed {
        let v = p.value * scale;
        if !v.is_finite() || v < 0.0 || v > MAX_FINITE_VALUE {
            return ColAnalysis::Invalid;
        }
        values.push(v);
    }

    let binary_bytes = unit == Some(ExplicitUnit::Bytes) && is_binary_byte_series(header, &raw);
    ColAnalysis::Series(Series {
        name: strip_decor(header).to_string(),
        unit,
        binary_bytes,
        values,
        raw,
    })
}

fn is_binary_byte_series(header: &str, raw: &[String]) -> bool {
    let header_bin =
        header_unit_inner(header).is_some_and(|u| matches!(u, "KiB" | "MiB" | "GiB" | "TiB"));
    let cell_bin = raw
        .iter()
        .any(|s| ["KiB", "MiB", "GiB", "TiB"].iter().any(|u| s.ends_with(u)));
    let cell_dec = raw.iter().any(|s| {
        ["KB", "kB", "MB", "GB", "TB"]
            .iter()
            .any(|u| s.ends_with(u))
    });
    (header_bin || cell_bin) && !cell_dec
}

pub(super) fn header_unit_inner(header: &str) -> Option<&str> {
    let h = strip_decor(header).trim();
    h.strip_suffix(')')
        .and_then(|rest| rest.rsplit_once('(').map(|(_, u)| u.trim()))
        .or_else(|| {
            h.strip_suffix(']')
                .and_then(|rest| rest.rsplit_once('[').map(|(_, u)| u.trim()))
        })
}

// The text chart compares columns with matching header hints. Parentheses
// alone (for example, two "(estimated)" suffixes) don't establish a unit.
pub(super) fn has_trend_unit(hint: Option<&str>, dim: Dim) -> bool {
    match hint {
        Some(h) => match_explicit_unit(h)
            .is_some_and(|u| dim == Dim::Plain || dim_to_explicit(dim) == Some(u.unit)),
        None => matches!(dim, Dim::Currency(_)),
    }
}

fn dim_to_explicit(dim: Dim) -> Option<ExplicitUnit> {
    match dim {
        Dim::Plain => None,
        Dim::Percent => Some(ExplicitUnit::Percent),
        Dim::Currency(c) => Some(ExplicitUnit::Currency(c)),
        Dim::Time => Some(ExplicitUnit::Time),
        Dim::Bytes => Some(ExplicitUnit::Bytes),
    }
}

fn parse_header_unit(header: &str) -> Option<HeaderUnit> {
    match_explicit_unit(header_unit_inner(header)?)
}

fn match_explicit_unit(u: &str) -> Option<HeaderUnit> {
    let hu = |unit, scale| Some(HeaderUnit { unit, scale });
    match u {
        "%" | "pct" | "PCT" | "percent" | "Percent" => hu(ExplicitUnit::Percent, 1.0),

        "USD" | "usd" | "$" | "US$" => hu(ExplicitUnit::Currency(b'$'), 1.0),
        "$k" | "$K" | "kUSD" | "KUSD" | "USD k" | "USD K" | "k USD" | "K USD" | "thousands USD" => {
            hu(ExplicitUnit::Currency(b'$'), 1e3)
        }
        "$M" | "$m" | "MUSD" | "USD M" | "M USD" | "millions USD" => {
            hu(ExplicitUnit::Currency(b'$'), 1e6)
        }
        "$B" | "BUSD" | "USD B" | "B USD" => hu(ExplicitUnit::Currency(b'$'), 1e9),

        "EUR" | "eur" | "€" => hu(ExplicitUnit::Currency(b'E'), 1.0),
        "€k" | "€K" | "EUR k" | "k EUR" => hu(ExplicitUnit::Currency(b'E'), 1e3),
        "€M" | "EUR M" | "M EUR" => hu(ExplicitUnit::Currency(b'E'), 1e6),

        "GBP" | "gbp" | "£" => hu(ExplicitUnit::Currency(b'P'), 1.0),
        "£k" | "£K" | "GBP k" | "k GBP" => hu(ExplicitUnit::Currency(b'P'), 1e3),
        "£M" | "GBP M" | "M GBP" => hu(ExplicitUnit::Currency(b'P'), 1e6),

        "JPY" | "jpy" | "¥" => hu(ExplicitUnit::Currency(b'Y'), 1.0),

        "ns" => hu(ExplicitUnit::Time, 1e-9),
        "us" | "µs" | "μs" => hu(ExplicitUnit::Time, 1e-6),
        "ms" => hu(ExplicitUnit::Time, 1e-3),
        "s" | "sec" | "secs" | "seconds" => hu(ExplicitUnit::Time, 1.0),
        "min" | "mins" | "minutes" => hu(ExplicitUnit::Time, 60.0),
        "h" | "hr" | "hrs" | "hours" => hu(ExplicitUnit::Time, 3600.0),

        "B" | "bytes" | "Bytes" => hu(ExplicitUnit::Bytes, 1.0),
        "KB" | "kB" => hu(ExplicitUnit::Bytes, 1e3),
        "MB" => hu(ExplicitUnit::Bytes, 1e6),
        "GB" => hu(ExplicitUnit::Bytes, 1e9),
        "TB" => hu(ExplicitUnit::Bytes, 1e12),
        "KiB" => hu(ExplicitUnit::Bytes, 1024.0),
        "MiB" => hu(ExplicitUnit::Bytes, 1_048_576.0),
        "GiB" => hu(ExplicitUnit::Bytes, 1_073_741_824.0),
        "TiB" => hu(ExplicitUnit::Bytes, 1_099_511_627_776.0),

        "B/s" => hu(ExplicitUnit::Throughput, 1.0),
        "KB/s" | "kB/s" => hu(ExplicitUnit::Throughput, 1e3),
        "MB/s" => hu(ExplicitUnit::Throughput, 1e6),
        "GB/s" => hu(ExplicitUnit::Throughput, 1e9),

        "req/s" | "rps" | "RPS" => hu(ExplicitUnit::RequestsPerSec, 1.0),
        "ops/s" => hu(ExplicitUnit::OpsPerSec, 1.0),
        "qps" | "QPS" => hu(ExplicitUnit::QueriesPerSec, 1.0),
        "fps" | "FPS" => hu(ExplicitUnit::FramesPerSec, 1.0),

        "Hz" => hu(ExplicitUnit::Frequency, 1.0),
        "kHz" => hu(ExplicitUnit::Frequency, 1e3),
        "MHz" => hu(ExplicitUnit::Frequency, 1e6),
        "GHz" => hu(ExplicitUnit::Frequency, 1e9),

        "W" => hu(ExplicitUnit::Power, 1.0),
        "kW" => hu(ExplicitUnit::Power, 1e3),
        "MW" => hu(ExplicitUnit::Power, 1e6),

        "Wh" => hu(ExplicitUnit::Energy, 1.0),
        "kWh" => hu(ExplicitUnit::Energy, 1e3),
        "MWh" => hu(ExplicitUnit::Energy, 1e6),

        _ => None,
    }
}

fn validate_series_selection(series: &[Series]) -> Option<()> {
    match series {
        [only] => {
            if !values_are_comparable(&only.values) {
                return None;
            }
            Some(())
        }
        [a, b] => {
            // Two-series charts require explicit, identical units on a shared scale.
            let (Some(ua), Some(ub)) = (a.unit, b.unit) else {
                return None;
            };
            if ua != ub {
                return None;
            }
            validate_comparable_pair(&a.values, &b.values)
        }
        _ => None,
    }
}

fn validate_comparable_pair(a: &[f64], b: &[f64]) -> Option<()> {
    let stats = |vs: &[f64]| -> Option<(f64, f64)> {
        let mut sorted = vs.to_vec();
        sorted.sort_by(f64::total_cmp);
        let min = *sorted.first()?;
        let max = *sorted.last()?;
        let second = *sorted.get(sorted.len().checked_sub(2)?)?;
        if !min.is_finite() || !max.is_finite() || min < 0.0 || max <= 0.0 || max > MAX_FINITE_VALUE
        {
            return None;
        }
        // Reject extreme single-point spikes that flatten the rest of the series.
        if second <= 0.0 || max / second >= 100.0 {
            return None;
        }
        Some((min, max))
    };

    let (min_a, max_a) = stats(a)?;
    let (min_b, max_b) = stats(b)?;
    let g_max = max_a.max(max_b);
    let min_peak = max_a.min(max_b);
    if min_peak <= 0.0 || g_max / min_peak > MAX_SERIES_RATIO {
        return None;
    }

    // Require meaningful variation across the chart (either series moves or they differ).
    let span_a = (max_a - min_a) / g_max;
    let span_b = (max_b - min_b) / g_max;
    let max_gap = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs() / g_max)
        .fold(0.0_f64, f64::max);
    if span_a < 0.01 && span_b < 0.01 && max_gap < 0.01 {
        return None;
    }

    Some(())
}

fn compute_y_axis(series: &[Series]) -> Option<YAxis> {
    let raw_max = series
        .iter()
        .flat_map(|s| s.values.iter().copied())
        .fold(0.0_f64, f64::max);
    if !raw_max.is_finite() || raw_max < 1e-300 || raw_max > MAX_FINITE_VALUE {
        return None;
    }

    let unit = series.first()?.unit;
    let binary_bytes = unit == Some(ExplicitUnit::Bytes) && series.iter().all(|s| s.binary_bytes);

    let scaled = |base: f64, units: &[&'static str]| {
        let mut scale = 1.0;
        let mut i = 0;
        while i + 1 < units.len() && raw_max >= scale * base {
            i += 1;
            scale *= base;
        }
        (scale, "", units[i], "0", false)
    };
    let (unit_scale, prefix, fixed_suffix, zero_label, scale_si) = match unit {
        Some(ExplicitUnit::Percent) => (1.0, "", "%", "0%", false),
        Some(ExplicitUnit::Currency(c)) => {
            let (p, z) = match c {
                b'$' => ("$", "$0"),
                b'E' => ("€", "€0"),
                b'P' => ("£", "£0"),
                b'Y' => ("¥", "¥0"),
                _ => ("", "0"),
            };
            (1.0, p, "", z, true)
        }
        Some(ExplicitUnit::Time) => {
            let (s, suf) = [
                (1e-6, 1e-9, "ns"),
                (1e-3, 1e-6, "us"),
                (1.0, 1e-3, "ms"),
                (120.0, 1.0, "s"),
                (7200.0, 60.0, "min"),
            ]
            .into_iter()
            .find(|&(limit, _, _)| raw_max < limit)
            .map(|(_, scale, label)| (scale, label))
            .unwrap_or((3600.0, "h"));
            (s, "", suf, "0", false)
        }
        Some(ExplicitUnit::Bytes) if binary_bytes => {
            scaled(1024.0, &["B", "KiB", "MiB", "GiB", "TiB", "PiB"])
        }
        Some(ExplicitUnit::Bytes) => scaled(1000.0, &["B", "KB", "MB", "GB", "TB", "PB"]),
        Some(ExplicitUnit::Throughput) => {
            scaled(1000.0, &["B/s", "KB/s", "MB/s", "GB/s", "TB/s", "PB/s"])
        }
        Some(ExplicitUnit::Frequency) => scaled(1000.0, &["Hz", "kHz", "MHz", "GHz", "THz"]),
        Some(ExplicitUnit::Power) => scaled(1000.0, &["W", "kW", "MW", "GW"]),
        Some(ExplicitUnit::Energy) => scaled(1000.0, &["Wh", "kWh", "MWh", "GWh"]),
        None
        | Some(
            ExplicitUnit::RequestsPerSec
            | ExplicitUnit::OpsPerSec
            | ExplicitUnit::QueriesPerSec
            | ExplicitUnit::FramesPerSec,
        ) => (1.0, "", "", "0", true),
    };

    let scaled_max = raw_max / unit_scale;
    let (step_tenths, step_exp) = nice_decimal_step(scaled_max)?;
    let top_in_unit = 4.0 * (step_tenths as f64 / 10.0) * 10.0_f64.powi(step_exp);
    let ceiling = top_in_unit * unit_scale;
    if !ceiling.is_finite() || ceiling < raw_max {
        return None;
    }

    let (suffix, exp_shift) = if scale_si {
        if top_in_unit >= 1e12 * (1.0 - 1e-9) {
            ("T", -12)
        } else if top_in_unit >= 1e9 * (1.0 - 1e-9) {
            ("B", -9)
        } else if top_in_unit >= 1e6 * (1.0 - 1e-9) {
            ("M", -6)
        } else if top_in_unit >= 1e4 * (1.0 - 1e-9) {
            ("k", -3)
        } else {
            ("", 0)
        }
    } else {
        (fixed_suffix, 0)
    };

    let ticks = format_exact_ticks(
        step_tenths,
        step_exp + exp_shift,
        prefix,
        suffix,
        zero_label,
    );
    Some(YAxis { ceiling, ticks })
}

/// Choose an exact decimal step `step_tenths * 10^(exp - 1)` with `step_tenths ∈ {10, 20, 25, 50, 75}`
/// so all 4 grid levels are terminating decimals with gentle top headroom above `scaled_max`.
fn nice_decimal_step(scaled_max: f64) -> Option<(u64, i32)> {
    if !scaled_max.is_finite() || scaled_max <= 0.0 {
        return None;
    }
    let step_raw = (scaled_max * 1.05) / 4.0;
    let mut exp = step_raw.log10().floor() as i32;
    let mut mag = 10.0_f64.powi(exp);
    if !mag.is_normal() {
        return None;
    }
    let mut frac = step_raw / mag;
    if frac < 1.0 - 1e-12 {
        exp -= 1;
        mag = 10.0_f64.powi(exp);
        if !mag.is_normal() {
            return None;
        }
        frac = step_raw / mag;
    }
    let (step_tenths, exp) = if frac <= 1.0 {
        (10, exp)
    } else if frac <= 2.0 {
        (20, exp)
    } else if frac <= 2.5 {
        (25, exp)
    } else if frac <= 5.0 {
        (50, exp)
    } else if frac <= 7.5 {
        (75, exp)
    } else {
        (10, exp + 1)
    };
    let top = 4.0 * (step_tenths as f64 / 10.0) * 10.0_f64.powi(exp);
    (top.is_finite() && top >= scaled_max).then_some((step_tenths, exp))
}

/// Format `[0, 1*step, 2*step, 3*step, 4*step]` with zero rounding or truncation.
fn format_exact_ticks(
    step_tenths: u64,
    display_exp: i32,
    prefix: &str,
    suffix: &str,
    zero_label: &str,
) -> [String; 5] {
    // Each tick has at most three significant digits. Rust prints the shortest
    // decimal for that exact input, including at the extremes of the scale.
    let values: [f64; 4] = std::array::from_fn(|i| {
        let coefficient = step_tenths * (i as u64 + 1);
        format!("{coefficient}e{}", display_exp - 1)
            .parse()
            .expect("bounded decimal tick")
    });
    let scientific = values.iter().any(|v| v.to_string().len() > 6);
    std::array::from_fn(|i| {
        if i == 0 {
            return zero_label.to_owned();
        }
        let v = values[i - 1];
        if scientific {
            format!("{prefix}{v:e}{suffix}")
        } else {
            format!("{prefix}{v}{suffix}")
        }
    })
}

fn format_x_labels(labels: &[&str]) -> Vec<String> {
    if let Some(months) = labels
        .iter()
        .map(|s| month_abbrev(s))
        .collect::<Option<Vec<_>>>()
    {
        return months.into_iter().map(str::to_string).collect();
    }
    if let Some(ym) = labels
        .iter()
        .map(|s| year_month_abbrev(s))
        .collect::<Option<Vec<_>>>()
    {
        let all_distinct = ym.iter().enumerate().all(|(i, m)| !ym[..i].contains(m));
        if all_distinct {
            return ym.into_iter().map(str::to_string).collect();
        }
    }
    if labels.iter().all(|s| {
        let t = s.trim();
        t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit())
    }) {
        return labels.iter().map(|s| s.trim().to_string()).collect();
    }
    if let Some(days) = labels
        .iter()
        .map(|s| weekday_abbrev(s))
        .collect::<Option<Vec<_>>>()
    {
        return days.into_iter().map(str::to_string).collect();
    }
    (1..=labels.len()).map(|i| i.to_string()).collect()
}

fn month_abbrev(s: &str) -> Option<&'static str> {
    const SHORT: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let idx = match s.trim().to_ascii_lowercase().as_str() {
        "jan" | "january" => 0,
        "feb" | "february" => 1,
        "mar" | "march" => 2,
        "apr" | "april" => 3,
        "may" => 4,
        "jun" | "june" => 5,
        "jul" | "july" => 6,
        "aug" | "august" => 7,
        "sep" | "sept" | "september" => 8,
        "oct" | "october" => 9,
        "nov" | "november" => 10,
        "dec" | "december" => 11,
        _ => return None,
    };
    Some(SHORT[idx])
}

fn year_month_abbrev(s: &str) -> Option<&'static str> {
    const SHORT: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let t = s.trim();
    let is_year = |y: &str| {
        y.len() == 4
            && y.bytes().all(|b| b.is_ascii_digit())
            && y.parse::<u16>().is_ok_and(|n| (1900..=2100).contains(&n))
    };
    if let Some((y, m)) = t.split_once('-').or_else(|| t.split_once('/')) {
        if is_year(y) && !m.contains(['-', '/']) {
            let mo = m.parse::<usize>().ok().filter(|n| (1..=12).contains(n))?;
            return Some(SHORT[mo - 1]);
        }
    }
    let parts: Vec<&str> = t
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|x| !x.is_empty())
        .collect();
    let [a, b] = parts.as_slice() else {
        return None;
    };
    if is_year(b) {
        return month_abbrev(a);
    }
    None
}

fn weekday_abbrev(s: &str) -> Option<&'static str> {
    Some(match s.trim().to_ascii_lowercase().as_str() {
        "mon" | "monday" => "Mon",
        "tue" | "tues" | "tuesday" => "Tue",
        "wed" | "wednesday" => "Wed",
        "thu" | "thur" | "thurs" | "thursday" => "Thu",
        "fri" | "friday" => "Fri",
        "sat" | "saturday" => "Sat",
        "sun" | "sunday" => "Sun",
        _ => return None,
    })
}

fn compute_layout(n: usize, y_axis: &YAxis) -> ChartLayout {
    let max_y_w = y_axis
        .ticks
        .iter()
        .map(|t| text_px_width(t, LABEL_SCALE))
        .max()
        .unwrap_or(0);
    let left = (max_y_w + 22).clamp(54, 180) as f64;
    let right = IMG_W as f64 - 28.0;
    let top = 24.0_f64;
    let bottom = IMG_H as f64 - 44.0;
    let plot_w = right - left;
    let pad_x = (plot_w / (n as f64 * 2.0)).clamp(20.0, 34.0);
    let x_start = left + pad_x;
    let x_span = (right - pad_x) - x_start;
    ChartLayout {
        left,
        right,
        top,
        bottom,
        x_start,
        x_span,
    }
}

impl ChartLayout {
    fn x_at(&self, i: usize, n: usize) -> f64 {
        if n <= 1 {
            (self.left + self.right) * 0.5
        } else {
            self.x_start + self.x_span * (i as f64 / (n - 1) as f64)
        }
    }

    fn y_at(&self, v: f64, y_max: f64) -> f64 {
        let frac = (v / y_max).clamp(0.0, 1.0);
        self.bottom - frac * (self.bottom - self.top)
    }
}

fn pick_x_label_indices(x_labels: &[String], layout: &ChartLayout) -> Vec<usize> {
    let n = x_labels.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![0];
    }

    let min_gap = 20.0_f64;
    let max_w = x_labels
        .iter()
        .map(|s| text_px_width(s, LABEL_SCALE))
        .max()
        .unwrap_or(0) as f64;
    let dx = layout.x_span / (n - 1) as f64;
    let stride = if dx > 0.0 {
        ((max_w + min_gap) / dx).ceil().max(1.0) as usize
    } else {
        n
    };

    let w_first = text_px_width(&x_labels[0], LABEL_SCALE) as f64;
    let w_last = text_px_width(&x_labels[n - 1], LABEL_SCALE) as f64;
    let mut last_right = layout.x_at(0, n) + w_first * 0.5;
    let end_left = layout.x_at(n - 1, n) - w_last * 0.5;

    let mut chosen = vec![0];
    let mut i = stride;
    while i < n - 1 {
        let cx = layout.x_at(i, n);
        let half = text_px_width(&x_labels[i], LABEL_SCALE) as f64 * 0.5;
        if cx - half >= last_right + min_gap && cx + half + min_gap <= end_left {
            chosen.push(i);
            last_right = cx + half;
        }
        i += stride;
    }
    if end_left >= last_right + min_gap {
        chosen.push(n - 1);
    }
    chosen
}

fn draw_chart_rgb(series: &[Series], labels: &[&str], y_axis: &YAxis) -> Vec<u8> {
    let mut canvas = Canvas::new(IMG_W, IMG_H, BG_OUTER);
    let n = series[0].values.len();
    let layout = compute_layout(n, y_axis);
    let (left, right, top, bottom) = (layout.left, layout.right, layout.top, layout.bottom);
    let plot_h = bottom - top;

    // Inner panel and subtle 1px frame.
    canvas.fill_rect(
        left as i32,
        top as i32,
        right as i32,
        bottom as i32,
        BG_PLOT,
    );
    canvas.stroke_rect(
        left as i32,
        top as i32,
        right as i32,
        bottom as i32,
        PLOT_BORDER,
    );

    // 4 evenly spaced horizontal grid intervals from 0 to ceiling, with left tick marks & labels.
    for step in 0..=4 {
        let y = (bottom - plot_h * (step as f64 / 4.0)).round() as i32;
        if (1..4).contains(&step) {
            canvas.hline(left as i32 + 1, right as i32 - 1, y, GRID_LINE);
        }
        canvas.hline(left as i32 - 4, left as i32 - 1, y, TICK_MARK);
        let tick = &y_axis.ticks[step];
        let tw = text_px_width(tick, LABEL_SCALE);
        let tx = (left as i32 - 8 - tw).max(4);
        let ty = y - (GLYPH_H * LABEL_SCALE) / 2;
        canvas.draw_text(tx, ty, tick, LABEL_SCALE, LABEL_TEXT);
    }

    // Stronger zero baseline at bottom of plot.
    canvas.hline(left as i32, right as i32, bottom as i32, AXIS_ZERO);
    canvas.hline(left as i32, right as i32, bottom as i32 + 1, AXIS_ZERO);

    let x_labels = format_x_labels(labels);
    let labeled_x = pick_x_label_indices(&x_labels, &layout);

    // Restrained vertical guides & bottom tick marks at each time sample.
    for i in 0..n {
        let x = layout.x_at(i, n).round() as i32;
        canvas.vline_blended(x, top as i32 + 1, bottom as i32 - 1, GRID_LINE, 0.35);
        let tick_end = if labeled_x.contains(&i) {
            bottom as i32 + 8
        } else {
            bottom as i32 + 6
        };
        canvas.vline(x, bottom as i32 + 2, tick_end, TICK_MARK);
    }

    // Centered, non-overlapping X-axis labels below the ticks.
    let x_label_y = bottom as i32 + 13;
    for &i in &labeled_x {
        let text = &x_labels[i];
        let tw = text_px_width(text, LABEL_SCALE);
        let tx = (layout.x_at(i, n).round() as i32 - tw / 2).clamp(4, IMG_W as i32 - tw - 4);
        canvas.draw_text(tx, x_label_y, text, LABEL_SCALE, LABEL_TEXT);
    }

    let series_pts: Vec<Vec<(f64, f64)>> = series
        .iter()
        .map(|s| {
            s.values
                .iter()
                .enumerate()
                .map(|(i, &v)| (layout.x_at(i, n), layout.y_at(v, y_axis.ceiling)))
                .collect()
        })
        .collect();

    // Subtle series area tint under the primary line (very low alpha so grid stays crisp).
    if series.len() == 1 {
        canvas.fill_under_polyline(&series_pts[0], bottom, SERIES_RGB[0], 0.11);
    }

    // Draw series lines first, then markers with dark navy cutout rings on top.
    for (si, pts) in series_pts.iter().enumerate() {
        let color = SERIES_RGB[si % SERIES_RGB.len()];
        let stroke = if si == 0 { 3.4 } else { 3.0 };
        for w in pts.windows(2) {
            canvas.draw_segment(w[0], w[1], stroke, color);
        }
    }

    let marker_scale = if n > 24 { 0.8 } else { 1.0 };
    // Draw all dark navy halos first so coincident points keep both shapes visible.
    for (si, pts) in series_pts.iter().enumerate() {
        for &(cx, cy) in pts {
            if si == 0 {
                canvas.draw_circle(cx, cy, 8.6 * marker_scale, BG_PLOT);
            } else {
                canvas.draw_diamond(cx, cy, 9.8 * marker_scale, BG_PLOT);
            }
        }
    }
    for (si, pts) in series_pts.iter().enumerate() {
        let color = SERIES_RGB[si % SERIES_RGB.len()];
        for &(cx, cy) in pts {
            if si == 0 {
                // Series 0 (cyan): filled circle.
                canvas.draw_circle(cx, cy, 6.4 * marker_scale, color);
            } else {
                // Series 1 (gold): rotated diamond.
                canvas.draw_diamond(cx, cy, 7.4 * marker_scale, color);
            }
        }
    }

    canvas.pixels
}

fn format_legend(labels: &[&str], series: &[Series], width: usize, paint: Paint) -> Option<String> {
    let range = format!("{}–{}", labels.first()?, labels.last()?);
    let range_styled = paint.dim(&range);
    let range_w = text_width(&range);
    let m0_w = text_width(SERIES_MARKERS[0]);
    let m1_w = text_width(SERIES_MARKERS[1]);

    let (line1, range_on_line1) = match series {
        [a] => {
            let prefix_w = m0_w + 1;
            let fixed = prefix_w + 3 + range_w;
            let mark = paint.role(SERIES_LEGEND_ROLES[0], SERIES_MARKERS[0]);
            if width >= fixed + 3 {
                let name = clip(&a.name, width - fixed);
                (
                    format!("{mark} {}   {range_styled}", paint.bold(&name)),
                    true,
                )
            } else {
                let name = clip(&a.name, width.saturating_sub(prefix_w));
                (format!("{mark} {}", paint.bold(&name)), false)
            }
        }
        [a, b] => {
            let base = m0_w + 1 + 3 + m1_w + 1;
            let fixed = base + 3 + range_w;
            let m0 = paint.role(SERIES_LEGEND_ROLES[0], SERIES_MARKERS[0]);
            let m1 = paint.role(SERIES_LEGEND_ROLES[1], SERIES_MARKERS[1]);
            if width > fixed + 8 {
                let each = (width - fixed) / 2;
                let na = clip(&a.name, each);
                let nb = clip(&b.name, width - fixed - text_width(&na));
                (
                    format!(
                        "{m0} {}   {m1} {}   {range_styled}",
                        paint.bold(&na),
                        paint.bold(&nb)
                    ),
                    true,
                )
            } else {
                let each = width.saturating_sub(base) / 2;
                let na = clip(&a.name, each);
                let nb = clip(&b.name, width.saturating_sub(base + text_width(&na)));
                (
                    format!("{m0} {}   {m1} {}", paint.bold(&na), paint.bold(&nb)),
                    false,
                )
            }
        }
        _ => return None,
    };

    let prefix = if range_on_line1 {
        "Zero-based scale".to_string()
    } else {
        format!("{range} · Zero-based scale")
    };
    let line2_plain = match series {
        [a] => {
            let hi = a
                .values
                .iter()
                .copied()
                .enumerate()
                .max_by(|x, y| x.1.total_cmp(&y.1))?
                .0;
            format!(
                "{prefix} · first {} · high {} · last {}",
                a.raw[0],
                a.raw[hi],
                a.raw[a.raw.len() - 1]
            )
        }
        [a, b] => {
            let n = a.raw.len();
            format!(
                "{prefix} · {} {} → {} · {} {} → {}",
                short_name(&a.name),
                a.raw[0],
                a.raw[n - 1],
                short_name(&b.name),
                b.raw[0],
                b.raw[n - 1],
            )
        }
        _ => return None,
    };
    let line2 = paint.dim(&clip(&line2_plain, width));

    if text_width(&line1) > width || text_width(&line2) > width {
        return None;
    }
    Some(format!("{line1}\n{line2}"))
}

fn short_name(name: &str) -> &str {
    // Drop trailing parenthetical/bracketed unit for the compact summary line when present.
    let s = name.trim();
    if let Some(rest) = s.strip_suffix(')') {
        if let Some((head, _)) = rest.rsplit_once('(') {
            let h = head.trim();
            if !h.is_empty() {
                return h;
            }
        }
    }
    if let Some(rest) = s.strip_suffix(']') {
        if let Some((head, _)) = rest.rsplit_once('[') {
            let h = head.trim();
            if !h.is_empty() {
                return h;
            }
        }
    }
    s
}

struct Canvas {
    w: u32,
    h: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(w: u32, h: u32, bg: [u8; 3]) -> Self {
        Self {
            w,
            h,
            pixels: (&bg[..]).repeat((w as usize) * (h as usize)),
        }
    }

    fn draw_text(&mut self, x: i32, y: i32, text: &str, scale: i32, rgb: [u8; 3]) {
        let mut cx = x;
        for ch in text.chars() {
            let rows = glyph(ch);
            for (ry, &bits) in rows.iter().enumerate() {
                for rx in 0..GLYPH_W {
                    if (bits & (1 << (GLYPH_W - 1 - rx))) != 0 {
                        let px = cx + rx * scale;
                        let py = y + (ry as i32) * scale;
                        self.fill_rect(px, py, px + scale - 1, py + scale - 1, rgb);
                    }
                }
            }
            cx += GLYPH_ADV * scale;
        }
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, rgb: [u8; 3], alpha: f64) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let idx = ((y as usize) * (self.w as usize) + (x as usize)) * 3;
        if a >= 1.0 - 1e-6 {
            self.pixels[idx] = rgb[0];
            self.pixels[idx + 1] = rgb[1];
            self.pixels[idx + 2] = rgb[2];
        } else {
            let inv = 1.0 - a;
            for c in 0..3 {
                let dst = f64::from(self.pixels[idx + c]);
                let src = f64::from(rgb[c]);
                self.pixels[idx + c] = (src * a + dst * inv).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, rgb: [u8; 3]) {
        let x0 = x0.max(0);
        let y0 = y0.max(0);
        let x1 = x1.min(self.w as i32 - 1);
        let y1 = y1.min(self.h as i32 - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.blend(x, y, rgb, 1.0);
            }
        }
    }

    fn stroke_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, rgb: [u8; 3]) {
        self.hline(x0, x1, y0, rgb);
        self.hline(x0, x1, y1, rgb);
        self.vline(x0, y0, y1, rgb);
        self.vline(x1, y0, y1, rgb);
    }

    fn hline(&mut self, x0: i32, x1: i32, y: i32, rgb: [u8; 3]) {
        let lo = x0.min(x1).max(0);
        let hi = x0.max(x1).min(self.w as i32 - 1);
        for x in lo..=hi {
            self.blend(x, y, rgb, 1.0);
        }
    }

    fn vline(&mut self, x: i32, y0: i32, y1: i32, rgb: [u8; 3]) {
        self.vline_blended(x, y0, y1, rgb, 1.0);
    }

    fn vline_blended(&mut self, x: i32, y0: i32, y1: i32, rgb: [u8; 3], alpha: f64) {
        let lo = y0.min(y1).max(0);
        let hi = y0.max(y1).min(self.h as i32 - 1);
        for y in lo..=hi {
            self.blend(x, y, rgb, alpha);
        }
    }

    fn fill_under_polyline(&mut self, pts: &[(f64, f64)], bottom: f64, rgb: [u8; 3], alpha: f64) {
        let y_bot = (bottom.floor() as i32).min(self.h as i32 - 1);
        for seg in pts.windows(2) {
            let (x0, y0) = seg[0];
            let (x1, y1) = seg[1];
            let dx = x1 - x0;
            if dx.abs() < 1e-6 {
                continue;
            }
            let xi0 = (x0.ceil() as i32).max(0);
            let xi1 = (x1.floor() as i32).min(self.w as i32 - 1);
            for x in xi0..=xi1 {
                let t = ((x as f64 - x0) / dx).clamp(0.0, 1.0);
                let y_top = (y0 + t * (y1 - y0)).ceil() as i32;
                let span = (y_bot - y_top).max(1) as f64;
                for y in y_top..y_bot {
                    // Gentle vertical fade toward the baseline.
                    let fade = 1.0 - 0.65 * ((y - y_top) as f64 / span);
                    self.blend(x, y, rgb, alpha * fade);
                }
            }
        }
    }

    fn draw_segment(&mut self, a: (f64, f64), b: (f64, f64), thickness: f64, rgb: [u8; 3]) {
        let half = thickness * 0.5;
        let pad = half + 1.5;
        let x0 = (a.0.min(b.0) - pad).floor() as i32;
        let x1 = (a.0.max(b.0) + pad).ceil() as i32;
        let y0 = (a.1.min(b.1) - pad).floor() as i32;
        let y1 = (a.1.max(b.1) + pad).ceil() as i32;
        let vx = b.0 - a.0;
        let vy = b.1 - a.1;
        let len_sq = vx * vx + vy * vy;

        for y in y0..=y1 {
            let py = y as f64 + 0.5;
            for x in x0..=x1 {
                let px = x as f64 + 0.5;
                let t = if len_sq > 1e-9 {
                    (((px - a.0) * vx + (py - a.1) * vy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = px - (a.0 + t * vx);
                let dy = py - (a.1 + t * vy);
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, rgb, cov);
                }
            }
        }
    }

    fn draw_circle(&mut self, cx: f64, cy: f64, radius: f64, rgb: [u8; 3]) {
        let pad = radius + 1.5;
        let x0 = (cx - pad).floor() as i32;
        let x1 = (cx + pad).ceil() as i32;
        let y0 = (cy - pad).floor() as i32;
        let y1 = (cy + pad).ceil() as i32;
        for y in y0..=y1 {
            let dy = (y as f64 + 0.5) - cy;
            for x in x0..=x1 {
                let dx = (x as f64 + 0.5) - cx;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, rgb, cov);
                }
            }
        }
    }

    fn draw_diamond(&mut self, cx: f64, cy: f64, radius: f64, rgb: [u8; 3]) {
        let pad = radius + 1.5;
        let x0 = (cx - pad).floor() as i32;
        let x1 = (cx + pad).ceil() as i32;
        let y0 = (cy - pad).floor() as i32;
        let y1 = (cy + pad).ceil() as i32;
        // Scale L1 distance by 1/sqrt(2) so anti-aliased edge width matches Euclidean ~1px.
        let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
        for y in y0..=y1 {
            let dy = ((y as f64 + 0.5) - cy).abs();
            for x in x0..=x1 {
                let dx = ((x as f64 + 0.5) - cx).abs();
                let dist = (dx + dy - radius) * inv_sqrt2;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, rgb, cov);
                }
            }
        }
    }
}

fn text_px_width(text: &str, scale: i32) -> i32 {
    let count = text.chars().count() as i32;
    if count == 0 {
        0
    } else {
        (count * GLYPH_ADV - (GLYPH_ADV - GLYPH_W)) * scale
    }
}

/// Original 5x7 bitmap glyphs for axis ticks and short calendar/index labels.
fn glyph(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00110, 0b00110,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b01110, 0b00000, 0b00000, 0b00000,
        ],
        '/' => [
            0b00001, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b10000,
        ],
        '%' => [
            0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011,
        ],
        '$' => [
            0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100,
        ],
        '€' => [
            0b00110, 0b01001, 0b11100, 0b01000, 0b11100, 0b01001, 0b00110,
        ],
        '£' => [
            0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b11111,
        ],
        '¥' => [
            0b10001, 0b01010, 0b00100, 0b11111, 0b00100, 0b11111, 0b00100,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        'a' => [
            0b00000, 0b00000, 0b01110, 0b00001, 0b01111, 0b10001, 0b01111,
        ],
        'b' => [
            0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'c' => [
            0b00000, 0b00000, 0b01110, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'd' => [
            0b00001, 0b00001, 0b01111, 0b10001, 0b10001, 0b10001, 0b01111,
        ],
        'e' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110,
        ],
        'f' => [
            0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b01000,
        ],
        'g' => [
            0b00000, 0b01111, 0b10001, 0b10001, 0b01111, 0b00001, 0b01110,
        ],
        'h' => [
            0b10000, 0b10000, 0b10110, 0b11001, 0b10001, 0b10001, 0b10001,
        ],
        'i' => [
            0b00100, 0b00000, 0b01100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'j' => [
            0b00010, 0b00000, 0b00110, 0b00010, 0b00010, 0b10010, 0b01100,
        ],
        'k' => [
            0b10000, 0b10000, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010,
        ],
        'l' => [
            0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'm' => [
            0b00000, 0b00000, 0b11010, 0b10101, 0b10101, 0b10001, 0b10001,
        ],
        'n' => [
            0b00000, 0b00000, 0b10110, 0b11001, 0b10001, 0b10001, 0b10001,
        ],
        'o' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'p' => [
            0b00000, 0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000,
        ],
        'q' => [
            0b00000, 0b01111, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001,
        ],
        'r' => [
            0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000,
        ],
        's' => [
            0b00000, 0b00000, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110,
        ],
        't' => [
            0b01000, 0b01000, 0b11100, 0b01000, 0b01000, 0b01001, 0b00110,
        ],
        'u' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101,
        ],
        'v' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'w' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b10101, 0b10101, 0b01010,
        ],
        'x' => [
            0b00000, 0b00000, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001,
        ],
        'y' => [
            0b00000, 0b10001, 0b10001, 0b10001, 0b01111, 0b00001, 0b01110,
        ],
        'z' => [
            0b00000, 0b00000, 0b11111, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests;
