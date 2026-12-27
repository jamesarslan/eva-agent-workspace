//! Small letter-drawn charts under Markdown tables of comparable numbers.
//!
//! Three forms only: parts of a whole, horizontal comparison bars, and trends over time.
//! Anything doubtful produces no chart: a missing chart is fine, a wrong or senseless one is not.

use crate::motion::{motion, Motion};
use crate::paint::{Depth, Paint};
use crate::signs::Signs;
use crate::text::{clip, width as text_width};
use crate::theme::Role;

mod raster;

const MAX_WIDTH: usize = 70;
const MIN_WIDTH: usize = 50;
const MAX_HEIGHT: usize = 14;
const MAX_RECORDS: usize = 40;
const MAX_BAR: usize = 42;
const EIGHTHS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
const SPARK: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const FILLS: [char; 6] = ['█', '▓', '▒', '░', '╳', '═'];
const SERIES_ROLES: [Role; 6] = [Role::Accent, Role::Ok, Role::Warn, Role::Bold, Role::Bad, Role::Subheading];

/// Draw a small chart under a completed Markdown table, or `None` when the table or terminal does
/// not suit one.
pub(super) fn under(head: &[String], rows: &[Vec<String>], columns: usize, paint: Paint) -> Option<String> {
    under_with(head, rows, columns, paint, motion())
}

/// Render an opaque RGB raster chart and short styled legend for a time-series table, or `None`
/// when the table or terminal does not suit one.
pub(super) fn picture(head: &[String], rows: &[Vec<String>], columns: usize, paint: Paint) -> Option<(crate::InlinePicture, String)> {
    raster::picture(head, rows, columns, paint)
}

fn under_with(head: &[String], rows: &[Vec<String>], columns: usize, paint: Paint, move_kind: Motion) -> Option<String> {
    if columns < MIN_WIDTH || paint.depth() == Depth::Plain || paint.signs() == Signs::Ascii
        || move_kind == Motion::Words || head.len() < 2 || rows.len() < 2
    {
        return None;
    }
    let width = columns.min(MAX_WIDTH);
    let data = strip_summary_row(rows);
    if !(2..=MAX_RECORDS).contains(&data.len()) { return None; }
    let label_col = pick_label_col(head, data)?;
    let labels: Vec<&str> = data.iter().map(|r| strip_decor(cell(r, label_col))).collect();
    if labels.iter().enumerate().any(|(i, l)| l.is_empty() || labels[..i].contains(l)) { return None; }
    let is_time = is_time_axis(&labels);
    let (mut cols, mut mixed) = (Vec::new(), false);
    for col in (0..head.len()).filter(|&c| c != label_col) {
        match analyze_column(&head[col], data, col) {
            ColKind::Measure(m) => cols.push(m),
            ColKind::MixedUnits => mixed = true,
            ColKind::NotMeasure => {}
        }
    }
    if cols.is_empty() || (cols.len() == 1 && mixed && !is_result_header(&head[cols[0].index])) {
        return None;
    }
    let lines = match select_measures(head, cols, is_time)? {
        Chosen::Parts(m) => render_parts(&labels, &m, width, paint)?,
        Chosen::Time(m) => render_time(&m, width, paint)?,
        Chosen::Trends(s) => render_trends(&labels, &s, width, paint)?,
        Chosen::Separate(s) => {
            let mut lines = Vec::new();
            for m in &s {
                lines.push(paint.bold(&clip(&m.name, width)));
                lines.extend(render_compare(&labels, std::slice::from_ref(m), width, paint)?);
            }
            lines
        }
        Chosen::Compare(s) => render_compare(&labels, &s, width, paint)?,
    };
    if lines.is_empty() || lines.len() > MAX_HEIGHT || lines.iter().any(|l| text_width(l) > width) {
        return None;
    }
    Some(lines.join("\n"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dim { Plain, Percent, Currency(u8), Time, Bytes }

#[derive(Clone, Copy)]
struct ParsedVal { value: f64, dim: Dim, bare_zero: bool, bare_year: bool, bare_int: Option<i64> }

impl ParsedVal {
    fn unit(value: f64, dim: Dim) -> Self {
        Self { value, dim, bare_zero: false, bare_year: false, bare_int: None }
    }
}

struct MeasureCol { index: usize, name: String, dim: Dim, values: Vec<f64>, raw: Vec<String> }
enum ColKind { Measure(MeasureCol), MixedUnits, NotMeasure }
enum Chosen { Parts(MeasureCol), Time(MeasureCol), Trends(Vec<MeasureCol>), Separate(Vec<MeasureCol>), Compare(Vec<MeasureCol>) }

fn cell(row: &[String], i: usize) -> &str { row.get(i).map_or("", |s| s.trim()) }

fn strip_decor(s: &str) -> &str {
    let mut t = s.trim();
    for (a, b) in [("**", "**"), ("__", "__"), ("*", "*"), ("`", "`")] {
        while let Some(inner) = t.strip_prefix(a).and_then(|x| x.strip_suffix(b)).filter(|x| !x.is_empty()) {
            t = inner.trim();
        }
    }
    t
}

fn parse_measure_cell(raw: &str) -> Option<ParsedVal> {
    let s = strip_decor(raw);
    if s.is_empty() || s.contains(['\n', '/', ':', '(', ')']) { return None; }
    let s = s.strip_prefix(['~', '≈']).unwrap_or(s).trim_start();
    if s.is_empty() { return None; }
    if let Some(secs) = parse_compound_time(s) { return Some(ParsedVal::unit(secs, Dim::Time)); }
    let (neg, rest) = match s.strip_prefix(['-', '−']) {
        Some(r) => (true, r.trim_start()),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let sign = if neg { -1.0 } else { 1.0 };
    let (curr, rest) = [("US$", b'$'), ("$", b'$'), ("€", b'E'), ("£", b'P'), ("¥", b'Y')]
        .into_iter()
        .find_map(|(p, tag)| rest.strip_prefix(p).map(|r| (Some(tag), r.trim_start())))
        .unwrap_or((None, rest));
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).unwrap_or(rest.len());
    if end == 0 { return None; }
    let (num_str, tail_raw) = (&rest[..end], &rest[end..]);
    let (had_space, tail) = (tail_raw.starts_with(char::is_whitespace), tail_raw.trim());
    let (num, has_comma, has_dot) = parse_number_token(num_str)?;
    if let Some(c) = curr {
        let mult = match tail { "" => 1.0, "k" | "K" => 1e3, "m" | "M" => 1e6, "b" | "B" => 1e9, "t" | "T" => 1e12, _ => return None };
        return Some(ParsedVal::unit(sign * num * mult, Dim::Currency(c)));
    }
    if tail.is_empty() {
        let bare_int = (!neg && !has_comma && !has_dot).then(|| num_str.parse::<i64>().ok()).flatten();
        let bare_year = bare_int.is_some_and(|n| (1900..=2100).contains(&n) && num_str.len() == 4);
        return Some(ParsedVal { value: sign * num, dim: Dim::Plain, bare_zero: num == 0.0 && !neg, bare_year, bare_int });
    }
    let (dim, mult) = parse_suffix(tail, had_space)?;
    Some(ParsedVal::unit(sign * num * mult, dim))
}

fn parse_number_token(tok: &str) -> Option<(f64, bool, bool)> {
    if tok.is_empty() || tok.starts_with(',') || tok.ends_with([',', '.']) { return None; }
    let mut parts = tok.split('.');
    let (int_part, frac_part) = (parts.next()?, parts.next());
    if parts.next().is_some() || int_part.is_empty() { return None; }
    let (has_comma, digits) = (int_part.contains(','), |s: &str| s.bytes().all(|b| b.is_ascii_digit()));
    if has_comma {
        let g: Vec<&str> = int_part.split(',').collect();
        if g[0].is_empty() || g[0].len() > 3 || !digits(g[0]) || g[1..].iter().any(|x| x.len() != 3 || !digits(x)) {
            return None;
        }
    } else if int_part.len() > 1 && int_part.starts_with('0') {
        return None;
    }
    if frac_part.is_some_and(|f| f.is_empty() || !digits(f)) { return None; }
    let val = tok.replace(',', "").parse::<f64>().ok()?;
    val.is_finite().then_some((val, has_comma, frac_part.is_some()))
}

fn parse_suffix(tail: &str, had_space: bool) -> Option<(Dim, f64)> {
    Some(match tail {
        "%" => (Dim::Percent, 1.0),
        "k" | "K" => (Dim::Plain, 1e3), "M" => (Dim::Plain, 1e6), "T" => (Dim::Plain, 1e12),
        "B" if !had_space => (Dim::Plain, 1e9), "B" | "bytes" | "byte" => (Dim::Bytes, 1.0),
        "ns" => (Dim::Time, 1e-9), "us" | "µs" | "μs" => (Dim::Time, 1e-6), "ms" => (Dim::Time, 1e-3),
        "s" | "sec" | "secs" => (Dim::Time, 1.0), "min" | "mins" => (Dim::Time, 60.0),
        "m" if had_space => (Dim::Time, 60.0), "m" => (Dim::Plain, 1e6), "h" | "hr" | "hrs" => (Dim::Time, 3600.0),
        "KB" | "kB" => (Dim::Bytes, 1e3), "MB" => (Dim::Bytes, 1e6), "GB" => (Dim::Bytes, 1e9), "TB" => (Dim::Bytes, 1e12),
        "KiB" => (Dim::Bytes, 1024.0), "MiB" => (Dim::Bytes, 1_048_576.0),
        "GiB" => (Dim::Bytes, 1_073_741_824.0), "TiB" => (Dim::Bytes, 1_099_511_627_776.0),
        "USD" => (Dim::Currency(b'$'), 1.0), "EUR" => (Dim::Currency(b'E'), 1.0),
        "GBP" => (Dim::Currency(b'P'), 1.0), "JPY" => (Dim::Currency(b'Y'), 1.0),
        _ => return None,
    })
}

fn parse_compound_time(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if !(2..=3).contains(&parts.len()) { return None; }
    let (mut total, mut last_rank) = (0.0, 0u8);
    for part in parts {
        let idx = part.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
        let n: f64 = part[..idx].parse().ok().filter(|n: &f64| n.is_finite() && *n >= 0.0)?;
        let (rank, mult) = match &part[idx..] {
            "h" | "hr" | "hrs" => (1, 3600.0), "m" | "min" | "mins" => (2, 60.0),
            "s" | "sec" | "secs" => (3, 1.0), "ms" => (4, 1e-3), _ => return None,
        };
        if rank <= last_rank { return None; }
        last_rank = rank;
        total += n * mult;
    }
    Some(total)
}

fn strip_summary_row(rows: &[Vec<String>]) -> &[Vec<String>] {
    let Some(last) = rows.last().filter(|_| rows.len() >= 3) else { return rows };
    match strip_decor(cell(last, 0)).to_ascii_lowercase().as_str() {
        "total" | "sum" | "subtotal" | "all" | "average" | "avg" | "mean" => &rows[..rows.len() - 1],
        _ => rows,
    }
}

fn pick_label_col(head: &[String], rows: &[Vec<String>]) -> Option<usize> {
    if !is_row_number_col(&head[0], rows, 0) { return Some(0); }
    (1..head.len()).find(|&c| !is_non_measure_header(&head[c]) && rows.iter().any(|r| parse_measure_cell(cell(r, c)).is_none()))
}

fn is_row_number_col(header: &str, rows: &[Vec<String>], col: usize) -> bool {
    let h = strip_decor(header).to_ascii_lowercase();
    if matches!(h.as_str(), "#" | "no" | "no." | "num" | "step" | "rank" | "pos" | "position" | "index" | "idx" | "id" | "row") {
        return true;
    }
    rows.iter()
        .map(|r| parse_measure_cell(cell(r, col)).and_then(|v| v.bare_int))
        .collect::<Option<Vec<i64>>>()
        .is_some_and(|ns| [0i64, 1].iter().any(|&base| ns.iter().enumerate().all(|(i, &n)| n == i as i64 + base)))
}

fn is_non_measure_header(header: &str) -> bool {
    let h = strip_decor(header).to_ascii_lowercase();
    let w: Vec<&str> = h.split(|c: char| !c.is_ascii_alphanumeric() && c != '#').filter(|s| !s.is_empty()).collect();
    if w.is_empty() { return false; }
    const EXACT: &[&str] = &[
        "#", "id", "ids", "uid", "uuid", "pid", "gid", "port", "ports", "year", "years", "date", "dates",
        "month", "day", "week", "quarter", "version", "versions", "ver", "release", "tag", "rank", "ranking",
        "place", "position", "pos", "step", "phase", "stage", "order", "row", "index", "idx", "no", "number",
        "code", "status", "zip", "postal", "phone", "tel", "ip", "host", "address", "line", "col", "column",
    ];
    const ANY: &[&str] = &["port", "version", "uuid", "phone", "postal", "zip", "rank", "year", "date"];
    w.iter().all(|s| EXACT.contains(s))
        || w.iter().any(|s| ANY.contains(s))
        || w.last().is_some_and(|s| matches!(*s, "id" | "ids" | "no" | "code" | "number"))
}

fn is_result_header(header: &str) -> bool {
    strip_decor(header).to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        matches!(
            w,
            "result" | "results" | "total" | "score" | "share" | "outcome" | "final" | "net"
                | "profit" | "revenue" | "savings" | "summary" | "overall" | "pass" | "passed"
                | "accuracy" | "speedup"
        )
    })
}

fn analyze_column(header: &str, rows: &[Vec<String>], col: usize) -> ColKind {
    if is_non_measure_header(header) { return ColKind::NotMeasure; }
    let (mut parsed, mut raw) = (Vec::with_capacity(rows.len()), Vec::with_capacity(rows.len()));
    for r in rows {
        let c = strip_decor(cell(r, col));
        if let Some(p) = parse_measure_cell(c) { parsed.push(p); raw.push(c.to_string()); }
    }
    if parsed.len() < rows.len() {
        return if parsed.len() * 2 >= rows.len() && parsed.len() >= 2 { ColKind::MixedUnits } else { ColKind::NotMeasure };
    }
    if parsed.iter().any(|p| p.value < 0.0 || !p.value.is_finite()) || parsed.iter().all(|p| p.bare_year) {
        return ColKind::NotMeasure;
    }
    if let Some(mut ints) = parsed.iter().map(|p| p.bare_int).collect::<Option<Vec<i64>>>() {
        ints.sort_unstable();
        if ints.len() >= 3 && (ints[0] == 0 || ints[0] == 1) && ints.windows(2).all(|w| w[1] == w[0] + 1) {
            return ColKind::NotMeasure;
        }
    }
    let mut dim = None;
    for p in parsed.iter().filter(|p| !p.bare_zero) {
        match dim {
            None => dim = Some(p.dim),
            Some(d) if d == p.dim => {}
            Some(_) => return ColKind::MixedUnits,
        }
    }
    let values: Vec<f64> = parsed.iter().map(|p| p.value).collect();
    if !values_are_comparable(&values) { return ColKind::NotMeasure; }
    ColKind::Measure(MeasureCol { index: col, name: strip_decor(header).to_string(), dim: dim.unwrap_or(Dim::Plain), values, raw })
}

fn values_are_comparable(values: &[f64]) -> bool {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let (min, max) = (sorted[0], sorted[sorted.len() - 1]);
    if max <= 0.0 || (max - min) / max < 0.01 { return false; }
    let (mut max_run, mut run) = (1usize, 1usize);
    for w in sorted.windows(2) {
        run = if (w[1] - w[0]).abs() <= max * 1e-6 { run + 1 } else { 1 };
        max_run = max_run.max(run);
    }
    if values.len() >= 4 && max_run * 5 >= values.len() * 4 { return false; }
    let second = sorted[sorted.len() - 2];
    second > 0.0 && max / second < 100.0
}

fn select_measures(head: &[String], mut cols: Vec<MeasureCol>, is_time: bool) -> Option<Chosen> {
    let n_rows = cols[0].values.len();
    if let [a, b] = cols.as_slice() {
        // Bare numbers can still have units in the headers. Dollars and stock counts
        // each need their own maximum, even if the cells all parse as plain numbers.
        let (u, v) = (raster::header_unit_inner(&a.name), raster::header_unit_inner(&b.name));
        if !is_time && u != v {
            return (n_rows >= 3 && 2 * (n_rows + 1) <= MAX_HEIGHT).then_some(Chosen::Separate(cols));
        }
        if is_time && a.dim == b.dim && u == v && raster::has_trend_unit(u, a.dim) {
            return Some(Chosen::Trends(cols));
        }
    }
    if is_time && (5..=MAX_RECORDS).contains(&n_rows) {
        return if cols.len() == 1 {
            Some(Chosen::Time(cols.remove(0)))
        } else {
            cols.into_iter().find(|c| is_result_header(&head[c.index])).map(Chosen::Time)
        };
    }
    let selected = if cols.iter().all(|c| c.dim == cols[0].dim) {
        cols
    } else {
        let first = cols.into_iter().next()?;
        is_result_header(&head[first.index]).then(|| vec![first])?
    };
    if selected.len() == 1 && selected[0].dim == Dim::Percent && (2..=8).contains(&n_rows) {
        let sum: f64 = selected[0].values.iter().sum();
        if selected[0].values.iter().all(|&v| v > 0.0) && (99.0..=101.0).contains(&sum) {
            return Some(Chosen::Parts(selected.into_iter().next()?));
        }
    }
    ((3..=12).contains(&n_rows) && (1..=2).contains(&selected.len())).then_some(Chosen::Compare(selected))
}

fn is_time_axis(labels: &[&str]) -> bool {
    if labels.len() < 5 { return false; }
    let inc = |f: fn(&str) -> Option<i64>| {
        labels.iter().map(|s| f(s)).collect::<Option<Vec<_>>>().is_some_and(|v| v.windows(2).all(|w| w[1] > w[0]))
    };
    if inc(parse_iso_date) || inc(parse_year) || inc(parse_quarter) || inc(parse_month_year) || inc(parse_day_name) {
        return true;
    }
    if let Some(ms) = labels.iter().map(|s| parse_month(s)).collect::<Option<Vec<_>>>() {
        let mut wraps = 0;
        if ms.len() <= 12 && ms.windows(2).all(|w| w[1] > w[0] || (w[1] < w[0] && { wraps += 1; wraps == 1 })) {
            return true;
        }
    }
    if let Some(ns) = labels.iter().map(|s| parse_numbered_time(s)).collect::<Option<Vec<_>>>() {
        if ns.iter().all(|(p, _)| *p == ns[0].0) && ns.windows(2).all(|w| w[1].1 > w[0].1) { return true; }
    }
    labels.iter().map(|s| parse_version(s)).collect::<Option<Vec<_>>>().is_some_and(|v| v.windows(2).all(|w| w[1] > w[0]))
}

fn parse_year(s: &str) -> Option<i64> {
    (s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten().filter(|y| (1900..=2100).contains(y))
}

fn parse_iso_date(s: &str) -> Option<i64> {
    let sep = if s.contains('-') { '-' } else if s.contains('/') { '/' } else { return None };
    let p: Vec<&str> = s.split(sep).collect();
    let num = |t: &str, lo: i64, hi: i64| t.parse::<i64>().ok().filter(|n| (lo..=hi).contains(n));
    match p.as_slice() {
        [y, m, d] if y.len() == 4 => Some(parse_year(y)? * 10_000 + num(m, 1, 12)? * 100 + num(d, 1, 31)?),
        [y, m] if y.len() == 4 => Some(parse_year(y)? * 100 + num(m, 1, 12)?),
        [m, d] if m.len() <= 2 && d.len() <= 2 => Some(num(m, 1, 12)? * 100 + num(d, 1, 31)?),
        _ => None,
    }
}

fn parse_quarter(s: &str) -> Option<i64> {
    let u = s.to_ascii_uppercase();
    let p: Vec<&str> = u.split(|c: char| c.is_whitespace() || c == '-').filter(|x| !x.is_empty()).collect();
    let q_of = |t: &str| t.strip_prefix('Q').and_then(|n| n.parse::<i64>().ok()).filter(|q| (1..=4).contains(q));
    let [a, b] = p.as_slice() else { return None };
    q_of(a).and_then(|q| Some(parse_year(b)? * 4 + q)).or_else(|| q_of(b).and_then(|q| Some(parse_year(a)? * 4 + q)))
}

fn parse_month(s: &str) -> Option<i64> {
    const M: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    const F: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
    let l = s.to_ascii_lowercase();
    if l == "sept" { return Some(9); }
    M.iter().position(|&x| x == l).or_else(|| F.iter().position(|&x| x == l)).map(|i| i as i64 + 1)
}

fn parse_month_year(s: &str) -> Option<i64> {
    let p: Vec<&str> = s.split(|c: char| c.is_whitespace() || c == '-').filter(|x| !x.is_empty()).collect();
    let [a, b] = p.as_slice() else { return None };
    let m = parse_month(a)?;
    parse_year(b).map(|y| y * 100 + m).or_else(|| b.parse::<i64>().ok().filter(|d| (1..=31).contains(d)).map(|d| m * 100 + d))
}

fn parse_day_name(s: &str) -> Option<i64> {
    Some(match s.to_ascii_lowercase().as_str() {
        "mon" | "monday" => 1, "tue" | "tues" | "tuesday" => 2, "wed" | "wednesday" => 3,
        "thu" | "thur" | "thurs" | "thursday" => 4, "fri" | "friday" => 5, "sat" | "saturday" => 6, "sun" | "sunday" => 7,
        _ => return None,
    })
}

fn parse_numbered_time(s: &str) -> Option<(&'static str, i64)> {
    let low = s.to_ascii_lowercase();
    [("day ", "day"), ("week ", "week"), ("wk ", "wk"), ("w", "w"), ("d", "d")].into_iter().find_map(|(pre, key)| {
        low.strip_prefix(pre).and_then(|r| r.trim().parse::<i64>().ok()).filter(|&n| n >= 0).map(|n| (key, n))
    })
}

fn parse_version(s: &str) -> Option<Vec<u64>> {
    let core = s.strip_prefix(['v', 'V']).unwrap_or(s);
    if !core.contains('.') { return None; }
    let parts: Vec<u64> = core.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (2..=4).contains(&parts.len()).then_some(parts)
}

fn render_parts(labels: &[&str], m: &MeasureCol, width: usize, paint: Paint) -> Option<Vec<String>> {
    let (n, sum, room) = (m.values.len(), m.values.iter().sum::<f64>(), width.checked_sub(m.values.len() - 1)?);
    if sum <= 0.0 || room < n { return None; }
    let (mut cells, mut rem) = (vec![0usize; n], Vec::with_capacity(n));
    for (i, &v) in m.values.iter().enumerate() {
        let exact = (v * room as f64) / sum;
        cells[i] = exact.floor() as usize;
        rem.push((i, exact - exact.floor()));
    }
    rem.sort_by(|a, b| if (a.1 - b.1).abs() < 1e-9 { a.0.cmp(&b.0) } else { b.1.total_cmp(&a.1) });
    for &(i, _) in rem.iter().take(room - cells.iter().sum::<usize>()) { cells[i] += 1; }
    if cells.contains(&0) { return None; }

    let mono = paint.depth() == Depth::None;
    let mut lines = Vec::new();
    if let Some(hi) = unique_max(&m.values) {
        let val = format!("({})", m.raw[hi]);
        let name = clip(labels[hi], width.saturating_sub(23 + text_width(&val)));
        lines.push(format!("{} has the largest share {}", paint.bold(&name), paint_series(paint, 0, &val)));
    }
    lines.push((0..n).map(|i| paint_part(paint, mono, i, cells[i], &m.raw[i])).collect::<Vec<_>>().join(" "));

    let two_col = width >= 70 && labels.iter().all(|l| text_width(l) <= 26) && m.raw.iter().all(|v| text_width(v) <= 5);
    if two_col {
        let entry = |i: usize| format!("{} {}{}", swatch(paint, mono, i), pad_r(labels[i], 26), pad_l_styled(&m.raw[i], paint.dim(&m.raw[i]), 5));
        let half = n.div_ceil(2);
        for i in 0..half {
            lines.push(if i + half < n { format!("{}    {}", entry(i), entry(i + half)) } else { entry(i) });
        }
    } else {
        let val_w = m.raw.iter().map(|v| text_width(v)).max().unwrap_or(0);
        let lab_w = labels.iter().map(|l| text_width(l)).max().unwrap_or(0).min(width.saturating_sub(val_w + 3));
        for i in 0..n {
            lines.push(format!("{} {} {}", swatch(paint, mono, i), pad_r(&clip(labels[i], lab_w), lab_w), pad_l_styled(&m.raw[i], paint.dim(&m.raw[i]), val_w)));
        }
    }
    Some(lines)
}

fn paint_part(paint: Paint, mono: bool, i: usize, len: usize, pct: &str) -> String {
    let pw = text_width(pct);
    // Rows of a window carry roles, and a role has no background: they get the signs, in colour.
    if mono || paint.is_tagged() {
        let fill = FILLS[i % FILLS.len()].to_string();
        let part = if len >= pw + 4 {
            let inner = len - pw - 2;
            format!("{} {pct} {}", fill.repeat(inner / 2), fill.repeat(inner - inner / 2))
        } else {
            fill.repeat(len)
        };
        paint_series(paint, i, &part)
    } else {
        let bg = series_bg(paint, i);
        if len >= pw + 2 {
            let left = (len - pw) / 2;
            // The colours of a light theme are dark: white letters read best on them.
            let letters = if paint.theme().dark { 16 } else { 231 };
            format!("\x1b[1;38;5;{letters};{bg}m{}{pct}{}\x1b[0m", " ".repeat(left), " ".repeat(len - pw - left))
        } else {
            format!("\x1b[{bg}m{}\x1b[0m", " ".repeat(len))
        }
    }
}

fn render_compare(labels: &[&str], series: &[MeasureCol], width: usize, paint: Paint) -> Option<Vec<String>> {
    let n = labels.len();
    let max_val = series.iter().flat_map(|s| s.values.iter().copied()).fold(0.0_f64, f64::max);
    if max_val <= 0.0 || (series.len() == 2 && 1 + n * 2 > MAX_HEIGHT) { return None; }
    let val_w = series.iter().flat_map(|s| s.raw.iter()).map(|v| text_width(v)).max().unwrap_or(0);
    let widest = labels.iter().map(|l| text_width(l)).max().unwrap_or(0);
    let label_w = if width.saturating_sub(widest + val_w + 4) >= 8 { widest } else { widest.min((width / 3).clamp(8, 22)) };
    let bar_max = width.saturating_sub(label_w + val_w + 4).min(MAX_BAR);
    if bar_max < 8 { return None; }

    let mono = paint.depth() == Depth::None;
    let mut lines = Vec::new();
    let row = |lab: &str, si: usize, val: f64, raw: &str, fill: char| {
        let b = eighth_bar(val, max_val, bar_max, fill);
        format!("{}  {}{}  {}", pad_r(&clip(lab, label_w), label_w), paint_series(paint, si, &b), " ".repeat(bar_max.saturating_sub(b.chars().count())), pad_l(raw, val_w))
    };
    if series.len() == 1 {
        for i in 0..n { lines.push(row(labels[i], 0, series[0].values[i], &series[0].raw[i], '█')); }
    } else {
        let (a, b, each, ch_b) = (&series[0], &series[1], width.saturating_sub(7) / 2, if mono { '▓' } else { '█' });
        lines.push(format!("{} {}   {} {}", swatch(paint, mono, 0), clip(&a.name, each), swatch(paint, mono, 1), clip(&b.name, each)));
        for i in 0..n {
            lines.push(row(labels[i], 0, a.values[i], &a.raw[i], '█'));
            lines.push(row("", 1, b.values[i], &b.raw[i], ch_b));
        }
    }
    Some(lines)
}

fn eighth_bar(value: f64, max_val: f64, max_cells: usize, full: char) -> String {
    if value <= 0.0 || max_val <= 0.0 || max_cells == 0 { return String::new(); }
    let total = (((value / max_val) * (max_cells * 8) as f64 + 0.5).floor() as usize).clamp(1, max_cells * 8);
    let mut s = full.to_string().repeat(total / 8);
    if total % 8 > 0 { s.push(if full == '█' { EIGHTHS[total % 8 - 1] } else { '▒' }); }
    s
}

// Aligned columns use the same zero and maximum for both trends. Eighth blocks
// keep small changes visible without relying on colour.
fn render_trends(labels: &[&str], series: &[MeasureCol], width: usize, paint: Paint) -> Option<Vec<String>> {
    let high = series.iter().flat_map(|m| &m.values).copied().fold(0.0_f64, f64::max);
    let stride = (width / labels.len()).min(6);
    let mut lines = Vec::new();
    for (i, m) in series.iter().enumerate() {
        let (first, last) = (m.raw.first()?, m.raw.last()?);
        let mut ends = format!("   {} {first} → {} {last}", labels.first()?, labels.last()?);
        if text_width(&m.name) + text_width(&ends) > width {
            ends = format!("   {first} → {last}");
        }
        lines.push(format!("{}{}", paint.bold(&m.name), paint.dim(&ends)));
        for base in [24, 16, 8, 0] {
            let mut line = String::new();
            for &value in &m.values {
                let level = ((value / high * 32.0).round() as usize).max(usize::from(value > 0.0));
                let block = match level.saturating_sub(base).min(8) {
                    0 => ' ',
                    n => SPARK[n - 1],
                };
                if stride > 1 && !line.is_empty() { line.push(' '); }
                line.extend(std::iter::repeat_n(block, stride.saturating_sub(1).max(1)));
            }
            if !line.trim_end().is_empty() {
                lines.push(paint_series(paint, i, line.trim_end()));
            }
        }
    }
    if stride >= 4 && labels.iter().all(|l| parse_month(l).is_some()) {
        let months: Vec<_> = labels.iter().map(|l| format!("{:^w$}", &l[..3], w = stride - 1)).collect();
        lines.push(paint.dim(months.join(" ").trim_end()));
    }
    Some(lines)
}

fn render_time(m: &MeasureCol, width: usize, paint: Paint) -> Option<Vec<String>> {
    let n = m.values.len();
    let (low, high) = m.values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    let span = high - low;
    if high <= 0.0 || span <= 1e-12 { return None; }

    let hi = m.values.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))?.0;
    let (f_raw, h_raw, l_raw) = (m.raw[0].as_str(), m.raw[hi].as_str(), m.raw[n - 1].as_str());
    let (f_s, h_s) = match (f_raw.rsplit_once(' '), h_raw.rsplit_once(' '), l_raw.rsplit_once(' ')) {
        (Some((fa, fu)), Some((ha, hu)), Some((_, lu))) if fu == hu && hu == lu && !lu.starts_with(|c: char| c.is_ascii_digit()) => (fa, ha),
        _ => (f_raw, h_raw),
    };
    let tail_w = 25 + text_width(f_s) + text_width(h_s) + text_width(l_raw);
    let head = if tail_w <= width {
        format!("{}{}{f_s}{}{h_s}{}{l_raw}", paint.bold(&clip(&m.name, width - tail_w)), paint.dim("   first "), paint.dim("   high "), paint.dim("   last "))
    } else {
        paint.dim(&clip(&format!("{}   first {f_s}   high {h_s}   last {l_raw}", m.name), width))
    };

    let stride = 8.min((width - 1) / (n - 1));
    if stride < 2 {
        let line: String = m.values.iter().map(|&v| SPARK[((7.0 * (v - low) / span).round_ties_even() as usize).min(7)]).collect();
        return Some(vec![head, paint_series(paint, 0, &line)]);
    }
    let mut grid = vec![vec![' '; (n - 1) * stride + 1]; 5];
    let levels: Vec<usize> = m.values.iter().map(|&v| ((4.0 * (high - v) / span).round_ties_even() as usize).min(4)).collect();
    for (i, &y) in levels.iter().enumerate() {
        let x = i * stride;
        grid[y][x] = '•';
        if i == 0 { continue; }
        let (prev, mid) = (levels[i - 1], x - stride + stride / 2);
        for j in (x - stride + 1)..x { grid[if j <= mid { prev } else { y }][j] = '─'; }
        if prev != y {
            (grid[prev][mid], grid[y][mid]) = if prev < y { ('╮', '╰') } else { ('╯', '╭') };
            for row in &mut grid[(prev.min(y) + 1)..prev.max(y)] { row[mid] = '│'; }
        }
    }
    let mut lines = vec![head];
    for row in grid {
        let s: String = row.into_iter().collect();
        lines.push(paint_series(paint, 0, s.trim_end()));
    }
    Some(lines)
}

fn unique_max(values: &[f64]) -> Option<usize> {
    let (hi, hv) = values.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))?;
    (values.iter().filter(|&&v| (v - hv).abs() <= hv * 1e-6).count() == 1).then_some(hi)
}

fn swatch(paint: Paint, mono: bool, i: usize) -> String {
    if mono { FILLS[i % FILLS.len()].to_string() } else { paint_series(paint, i, "●") }
}

fn paint_series(paint: Paint, index: usize, text: &str) -> String {
    if paint.depth() == Depth::None { text.to_string() } else { paint.role(SERIES_ROLES[index % SERIES_ROLES.len()], text) }
}

fn series_bg(paint: Paint, index: usize) -> String {
    let code = paint.code(SERIES_ROLES[index % SERIES_ROLES.len()]);
    match code.map(|code| code.trim_start_matches("1;").to_string()) {
        Some(code) if code.starts_with("38;") || (code.len() == 2 && code.starts_with('3')) => format!("4{}", &code[1..]),
        _ => "47".into(),
    }
}

fn pad_r(s: &str, w: usize) -> String { format!("{s}{}", " ".repeat(w.saturating_sub(text_width(s)))) }
fn pad_l(s: &str, w: usize) -> String { format!("{}{s}", " ".repeat(w.saturating_sub(text_width(s)))) }
fn pad_l_styled(plain: &str, styled: String, w: usize) -> String { format!("{}{styled}", " ".repeat(w.saturating_sub(text_width(plain)))) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::clean;
    use crate::theme::{Theme, THEMES};
    use std::sync::LazyLock;

    static NIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("night", true).unwrap());
    static PAPER: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("paper", false).unwrap());

    fn paint_true() -> Paint { Paint::new(&NIGHT, Depth::True, Signs::Full) }
    fn paint_light() -> Paint { Paint::new(&PAPER, Depth::True, Signs::Full) }
    fn paint_palette() -> Paint { Paint::new(&NIGHT, Depth::Palette, Signs::Full) }
    fn paint_no_color() -> Paint { Paint::new(&NIGHT, Depth::None, Signs::Full) }

    fn make(head: &[&str], rows: &[&[&str]]) -> (Vec<String>, Vec<Vec<String>>) {
        (head.iter().map(|s| (*s).into()).collect(), rows.iter().map(|r| r.iter().map(|s| (*s).into()).collect()).collect())
    }

    fn check_bounds(chart: &str, cols: usize) {
        let lines: Vec<&str> = chart.lines().collect();
        assert!(!lines.is_empty() && lines.len() <= MAX_HEIGHT, "height {}:\n{chart}", lines.len());
        let cap = cols.min(MAX_WIDTH);
        for line in &lines {
            assert!(text_width(line) <= cap, "width {} > {cap} in {line:?}", text_width(line));
        }
    }

    #[test]
    fn parses_human_numbers_and_normalises_units() {
        let p = |s| parse_measure_cell(s).unwrap();
        assert_eq!((p("35%").value, p("35%").dim), (35.0, Dim::Percent));
        assert_eq!((p("1,400").value, p("1,400").dim), (1400.0, Dim::Plain));
        assert!((p("12.5 ms").value - 0.0125).abs() < 1e-9 && p("12.5 ms").dim == Dim::Time);
        assert_eq!((p("$0.55").value, p("$0.55").dim), (0.55, Dim::Currency(b'$')));
        assert_eq!((p("34K").value, p("34K").dim), (34_000.0, Dim::Plain));
        assert_eq!((p("3 GB").value, p("3 GB").dim), (3e9, Dim::Bytes));
        assert_eq!((p("1m 54s").value, p("1m 54s").dim), (114.0, Dim::Time));
        assert_eq!((p("~20").value, p("~20").dim), (20.0, Dim::Plain));
        assert_eq!((p("**35%**").value, p("**35%**").dim), (35.0, Dim::Percent));
    }

    #[test]
    fn six_series_colours_are_distinct_in_every_built_in_theme() {
        for name in THEMES {
            for dark in [true, false] {
                let theme = Theme::built_in(name, dark).unwrap();
                let mut seen = Vec::new();
                for role in SERIES_ROLES {
                    let c = theme.colour(role);
                    assert!(!seen.contains(&c), "{name} (dark={dark}) repeats colour {c:?} for {role:?}");
                    seen.push(c);
                }
            }
        }
    }

    #[test]
    fn shares_matches_reference_at_120_and_80_dark_light_and_no_color() {
        let (h, r) = make(
            &["Stage", "Share"],
            &[
                &["Rate lookup", "35%"],
                &["Card check", "25%"],
                &["Inventory", "15%"],
                &["Cart lookup", "12%"],
                &["Tax", "8%"],
                &["Receipt", "5%"],
            ],
        );
        for cols in [120, 80] {
            for paint in [paint_true(), paint_light(), paint_palette()] {
                let out = under(&h, &r, cols, paint).expect("coloured shares");
                check_bounds(&out, cols);
                let lines: Vec<&str> = out.lines().collect();
                assert_eq!(lines.len(), 5);
                assert_eq!(clean(lines[0]), "Rate lookup has the largest share (35%)");
                assert!(lines[0].contains("\x1b[1mRate lookup\x1b[0m"));
                let letters = if paint.theme().dark { 16 } else { 231 };
                assert!(lines[1].contains(&format!("\x1b[1;38;5;{letters};48;")), "bold letters that read well on the colour: {}", lines[1]);
                assert_eq!(text_width(lines[1]), 70);
                let bar_plain = clean(lines[1]);
                let tokens: Vec<&str> = bar_plain.split_whitespace().collect();
                assert_eq!(tokens, ["35%", "25%", "15%", "12%", "8%"], "5% must be left out of 3-cell piece");
                assert_eq!(clean(lines[2]), "● Rate lookup                 35%    ● Cart lookup                 12%");
                assert_eq!(clean(lines[3]), "● Card check                  25%    ● Tax                          8%");
                assert_eq!(clean(lines[4]), "● Inventory                   15%    ● Receipt                      5%");
            }

            let mono = under(&h, &r, cols, paint_no_color()).expect("no-color shares");
            check_bounds(&mono, cols);
            assert!(!mono.contains("\x1b[38;") && !mono.contains("\x1b[48;"), "NO_COLOR must not emit colour codes");
            let lines: Vec<&str> = mono.lines().collect();
            assert_eq!(lines[1], "█████████ 35% █████████ ▓▓▓▓▓ 25% ▓▓▓▓▓▓ ▒▒ 15% ▒▒▒ ░ 12% ░░ ╳╳╳╳╳ ═══");
            assert_eq!(clean(lines[2]), "█ Rate lookup                 35%    ░ Cart lookup                 12%");
            assert_eq!(clean(lines[3]), "▓ Card check                  25%    ╳ Tax                          8%");
            assert_eq!(clean(lines[4]), "▒ Inventory                   15%    ═ Receipt                      5%");
        }
        // Narrow (60 cols) falls back to one-column legend.
        let narrow = under(&h, &r, 60, paint_true()).expect("narrow shares");
        check_bounds(&narrow, 60);
        assert_eq!(narrow.lines().count(), 8);
    }

    #[test]
    fn shares_requires_sum_99_to_101_unique_title_and_nonzero_pieces() {
        let (h, r99) = make(&["Part", "Share"], &[&["A", "60%"], &["B", "39%"]]);
        assert!(under(&h, &r99, 80, paint_true()).is_some());
        let (_, r101) = make(&["Part", "Share"], &[&["A", "60%"], &["B", "41%"]]);
        assert!(under(&h, &r101, 80, paint_true()).is_some());
        let (_, r98) = make(&["Part", "Share"], &[&["A", "60%"], &["B", "38%"]]);
        assert!(under(&h, &r98, 80, paint_true()).is_none());
        let (_, r102) = make(&["Part", "Share"], &[&["A", "60%"], &["B", "42%"]]);
        assert!(under(&h, &r102, 80, paint_true()).is_none());

        // Tied top share: no title line.
        let (_, tied) = make(&["Part", "Share"], &[&["Alpha", "40%"], &["Beta", "40%"], &["Gamma", "20%"]]);
        let out = under(&h, &tied, 80, paint_true()).expect("tied shares");
        assert!(!out.contains("largest share"), "tied shares must omit title: {out}");

        // Vanishing share (< 1 cell after largest remainder) skips the chart.
        let (_, tiny) = make(
            &["Part", "Share"],
            &[&["A", "49%"], &["B", "49.5%"], &["C", "0.5%"], &["D", "1%"]],
        );
        assert!(under(&h, &tiny, 50, paint_true()).is_none());

        // Strips Total summary row and fills exact width.
        let (_, with_total) = make(
            &["Part", "Share"],
            &[&["Alpha", "45%"], &["Beta", "35%"], &["Gamma", "20%"], &["Total", "100%"]],
        );
        let drawn = under(&h, &with_total, 60, paint_true()).expect("parts with total row");
        assert_eq!(text_width(drawn.lines().nth(1).unwrap()), 60);
        assert!(!drawn.contains("Total"));
    }

    #[test]
    fn bars_matches_reference_single_and_paired() {
        let (h1, r1) = make(
            &["Zone", "Checkout"],
            &[&["Local", "136 ms"], &["Regional", "205 ms"], &["International", "312 ms"]],
        );
        for cols in [120, 80] {
            for paint in [paint_true(), paint_light(), paint_no_color()] {
                let out = under(&h1, &r1, cols, paint).expect("single bars");
                check_bounds(&out, cols);
                assert_eq!(
                    clean(&out),
                    "Local          ██████████████████▎                         136 ms\n\
                     Regional       ███████████████████████████▋                205 ms\n\
                     International  ██████████████████████████████████████████  312 ms"
                );
            }
        }

        let (h2, r2) = make(
            &["Query", "Before", "After"],
            &[&["search", "420 ms", "85 ms"], &["index", "1.4 s", "310 ms"], &["render", "95 ms", "40 ms"]],
        );
        for cols in [120, 60] {
            for paint in [paint_true(), paint_no_color()] {
                let out = under(&h2, &r2, cols, paint).expect("paired bars");
                check_bounds(&out, cols);
                assert!(out.contains("Before") && out.contains("After"));
                assert!(out.contains("420 ms") && out.contains("85 ms"));
            }
        }
    }

    #[test]
    fn product_price_and_stock_bars_have_independent_scales() {
        let (head, rows) = make(
            &["Product", "Price (USD)", "Stock (units)"],
            &[
                &["Wireless Headphones", "129.99", "42"], &["Mechanical Keyboard", "89.99", "28"],
                &["Gaming Mouse", "49.99", "65"], &["USB-C Hub", "34.99", "120"],
            ],
        );
        for (width, paint) in [(50, paint_no_color()), (70, paint_light()), (100, paint_true())] {
            let draw = |data: &[Vec<String>]| {
                let chart = under(&head, data, width, paint).expect("two bar charts");
                check_bounds(&chart, width);
                clean(&chart)
            };
            let chart = draw(&rows);
            let (price, stock) = chart.split_once("Stock (units)").unwrap();
            assert!(price.starts_with("Price (USD)") && price.contains("129.99") && stock.contains("120"));
            for row in &rows {
                assert!(price.contains(&row[0]) && stock.contains(&row[0]));
            }
            let mut changed = rows.clone();
            changed[0][1] = "999.99".into();
            assert_eq!(draw(&changed).split_once("Stock (units)").unwrap().1, stock);
            changed[0][1] = "129.99".into();
            changed[3][2] = "890".into();
            assert_eq!(draw(&changed).split_once("Stock (units)").unwrap().0, price);
        }
    }

    #[test]
    fn over_time_matches_reference_single_result_selection_and_sparkline() {
        let (h1, r1) = make(
            &["Date", "Checkout"],
            &[
                &["Mar 1", "214 ms"], &["Mar 2", "235 ms"], &["Mar 3", "181 ms"],
                &["Mar 4", "205 ms"], &["Mar 5", "163 ms"], &["Mar 6", "159 ms"], &["Mar 7", "136 ms"],
            ],
        );
        let expected = "\
Checkout   first 214   high 235   last 136 ms
    ╭───•───╮
•───╯       │       ╭───•───╮
            ╰───•───╯       │
                            ╰───•───────•───╮
                                            ╰───•";
        for cols in [120, 80] {
            for paint in [paint_true(), paint_light(), paint_no_color()] {
                let out = under(&h1, &r1, cols, paint).expect("time line");
                check_bounds(&out, cols);
                assert_eq!(clean(&out), expected);
                assert!(!out.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)), "no braille");
            }
        }

        // Without matching unit headers, retain the named result for these duration columns.
        let (h_no, r_multi) = make(
            &["Version", "p50", "p95"],
            &[
                &["v1.0", "20 ms", "80 ms"], &["v1.1", "18 ms", "72 ms"],
                &["v1.2", "15 ms", "65 ms"], &["v1.3", "14 ms", "58 ms"], &["v1.4", "11 ms", "45 ms"],
            ],
        );
        assert!(under(&h_no, &r_multi, 100, paint_true()).is_none());
        let (h_note, _) = make(&["Version", "p50 (estimated)", "p95 (estimated)"], &[]);
        assert!(under(&h_note, &r_multi, 100, paint_true()).is_none());

        let (h_res, _) = make(&["Version", "p50", "Score"], &[]);
        let res_out = under(&h_res, &r_multi, 100, paint_true()).expect("time with result col");
        assert!(clean(&res_out).starts_with("Score   first 80   high 80   last 45 ms"));

        // 36 points: stride < 2 uses sparkline blocks.
        let head = vec!["Day".to_string(), "Load".to_string()];
        let rows36: Vec<Vec<String>> = (1..=36).map(|d| vec![format!("day {d}"), format!("{}", 10 + (d * 7) % 30)]).collect();
        let spark = under(&head, &rows36, 100, paint_true()).expect("sparkline");
        check_bounds(&spark, 100);
        let spark_lines: Vec<&str> = spark.lines().collect();
        assert_eq!(spark_lines.len(), 2);
        assert!(clean(spark_lines[1]).chars().all(|c| SPARK.contains(&c)));

        // Over 40 records: skipped.
        let rows41: Vec<Vec<String>> = (1..=41).map(|d| vec![format!("day {d}"), format!("{}", 10 + d)]).collect();
        assert!(under(&head, &rows41, 100, paint_true()).is_none());
    }

    #[test]
    fn suppresses_chart_on_narrow_ascii_plain_motion_words_or_duplicate_labels() {
        let (h, r) = make(&["Part", "Share"], &[&["A", "60%"], &["B", "40%"]]);
        assert!(under(&h, &r, 49, paint_true()).is_none());
        assert!(under(&h, &r, 80, Paint::PLAIN).is_none());
        assert!(under(&h, &r, 80, Paint::new(&NIGHT, Depth::True, Signs::Ascii)).is_none());
        assert!(under_with(&h, &r, 80, paint_true(), Motion::Words).is_none());
        let (_, dup) = make(&["Part", "Share"], &[&["A", "60%"], &["A", "40%"]]);
        assert!(under(&h, &dup, 80, paint_true()).is_none());
    }

    #[test]
    fn different_units_charts_only_when_first_measure_is_named_as_result() {
        let (h_ok, r_ok) = make(
            &["Model", "Score", "Size"],
            &[&["Small", "72%", "4 GB"], &["Medium", "84%", "16 GB"], &["Large", "91%", "64 GB"]],
        );
        assert!(under(&h_ok, &r_ok, 80, paint_true()).is_some());

        let (h_no, r_no) = make(
            &["Model", "VRAM", "Price"],
            &[&["Small", "4 GB", "$0.10"], &["Medium", "16 GB", "$0.40"], &["Large", "64 GB", "$1.50"]],
        );
        assert!(under(&h_no, &r_no, 80, paint_true()).is_none());
    }

    #[test]
    fn twenty_tables_that_must_not_get_a_chart() {
        let cases: &[(&str, &[&str], &[&[&str]])] = &[
            ("tool ticks", &["Tool", "Fast", "Local"], &[&["Eva", "✓", "Yes"], &["Other", "✗", "No"], &["Third", "✓", "Partial"]]),
            ("versions", &["Package", "Version"], &[&["tokio", "1.40.0"], &["serde", "1.0.210"], &["clap", "4.5.20"]]),
            ("ports", &["Service", "Port"], &[&["HTTP", "80"], &["HTTPS", "443"], &["Daemon", "4398"]]),
            ("two currencies", &["Plan", "Price"], &[&["Starter", "$10"], &["Team", "€25"], &["Scale", "£80"]]),
            ("ranks", &["Language", "Rank"], &[&["Rust", "1"], &["Go", "2"], &["Zig", "3"]]),
            ("phones", &["Office", "Phone"], &[&["North", "555-0101"], &["South", "555-0102"], &["West", "555-0199"]]),
            ("plan steps", &["Step", "Action"], &[&["1", "Parse config"], &["2", "Run checks"], &["3", "Print summary"]]),
            ("years", &["Event", "Year"], &[&["Alpha", "2022"], &["Beta", "2024"], &["Launch", "2026"]]),
            ("mixed targets", &["Goal", "Target"], &[&["Users", "500"], &["Uptime", "90%"], &["Deploy", "Under 3 minutes"]]),
            ("negatives", &["Region", "Delta"], &[&["East", "-12%"], &["West", "8%"], &["North", "4%"]]),
            ("outlier", &["Bucket", "Count"], &[&["A", "2"], &["B", "3"], &["C", "900"]]),
            ("mostly equal", &["Worker", "Threads"], &[&["w1", "8"], &["w2", "8"], &["w3", "8"], &["w4", "8"], &["w5", "9"]]),
            ("all equal", &["Node", "Cores"], &[&["n1", "16"], &["n2", "16"], &["n3", "16"]]),
            ("ids", &["User", "ID"], &[&["Alice", "1001"], &["Bob", "1042"], &["Cara", "1088"]]),
            ("two rows", &["Item", "Cost"], &[&["A", "$10"], &["B", "$25"]]),
            ("too many rows", &["Crate", "Files"], &[
                &["a", "10"], &["b", "12"], &["c", "15"], &["d", "18"], &["e", "20"], &["f", "22"],
                &["g", "25"], &["h", "30"], &["i", "35"], &["j", "40"], &["k", "45"], &["l", "50"], &["m", "55"],
            ]),
            ("unordered dates 3 series", &["Date", "A", "B", "C"], &[
                &["2026-01-03", "10", "20", "30"], &["2026-01-01", "12", "22", "32"], &["2026-01-05", "15", "25", "35"],
                &["2026-01-02", "18", "28", "38"], &["2026-01-04", "20", "30", "40"],
            ]),
            ("status codes", &["Route", "Code"], &[&["/ok", "200"], &["/gone", "410"], &["/err", "500"]]),
            ("multi diff units", &["Disk", "Capacity", "RPM"], &[&["d1", "500 GB", "5400"], &["d2", "2 TB", "7200"], &["d3", "4 TB", "10000"]]),
            ("single nonzero", &["Queue", "Errors"], &[&["q1", "0"], &["q2", "0"], &["q3", "14"], &["q4", "0"]]),
        ];
        assert_eq!(cases.len(), 20);
        for (name, head, rows) in cases {
            let (h, r) = make(head, rows);
            assert!(under(&h, &r, 100, paint_true()).is_none(), "case '{name}' must not get a chart");
        }
    }
}
