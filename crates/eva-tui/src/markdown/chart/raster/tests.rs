use super::*;
use crate::text::clean;
use crate::theme::Theme;
use std::sync::LazyLock;

static NIGHT: LazyLock<Theme> = LazyLock::new(|| Theme::built_in("night", true).unwrap());

fn paint_true() -> Paint {
    Paint::new(&NIGHT, Depth::True, Signs::Full)
}

fn make(head: &[&str], rows: &[&[&str]]) -> (Vec<String>, Vec<Vec<String>>) {
    (
        head.iter().map(|s| (*s).into()).collect(),
        rows.iter()
            .map(|r| r.iter().map(|s| (*s).into()).collect())
            .collect(),
    )
}

fn count_near(rgb: &[u8], target: [u8; 3], tol: i16) -> usize {
    rgb.chunks_exact(3)
        .filter(|px| {
            (i16::from(px[0]) - i16::from(target[0])).abs() <= tol
                && (i16::from(px[1]) - i16::from(target[1])).abs() <= tol
                && (i16::from(px[2]) - i16::from(target[2])).abs() <= tol
        })
        .count()
}

#[test]
fn two_series_time_table_draws_both_series_in_rgb_with_clean_legend() {
    let (h, r) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "12,000", "8,200"],
            &["Feb", "13,500", "8,600"],
            &["Mar", "15,100", "9,100"],
            &["Apr", "14,800", "9,400"],
            &["May", "17,200", "10,000"],
            &["Jun", "19,000", "10,800"],
            &["Total", "91,600", "56,100"],
        ],
    );

    let (w, ht, rgb, legend) =
        render_rgb_with(&h, &r, 90, paint_true(), Motion::Full).expect("two-series chart");
    assert_eq!((w, ht), (IMG_W, IMG_H));
    assert_eq!(rgb.len(), (IMG_W as usize) * (IMG_H as usize) * 3);

    // Background, cyan series 0, and gold series 1 must all be visibly rendered.
    assert!(
        count_near(&rgb, BG_OUTER, 2) > 10_000,
        "dark navy background"
    );
    assert!(
        count_near(&rgb, SERIES_RGB[0], 12) > 1_000,
        "cyan series 0 pixels"
    );
    assert!(
        count_near(&rgb, SERIES_RGB[1], 12) > 1_000,
        "gold series 1 pixels"
    );

    // Legend has no surrounding blank lines, respects width, and strips Total row.
    assert!(!legend.starts_with('\n') && !legend.ends_with('\n'));
    for line in legend.lines() {
        assert!(
            text_width(line) <= MAX_WIDTH,
            "legend line too wide: {line:?}"
        );
    }
    let plain = clean(&legend);
    assert!(plain.contains("● Revenue (USD)"), "{plain}");
    assert!(plain.contains("◆ Expenses (USD)"), "{plain}");
    assert!(plain.contains("Jan–Jun"), "{plain}");
    assert!(
        !plain.contains("Total") && !plain.contains("91,600"),
        "{plain}"
    );

    // Public API wraps Picture::from_rgb cleanly.
    let pic_res = picture_with(&h, &r, 90, paint_true(), Motion::Full);
    assert!(pic_res.is_some());
}

#[test]
fn single_series_time_table_draws_cyan_series_and_legend() {
    let (h, r) = make(
        &["Date", "Checkout"],
        &[
            &["Mar 1", "214 ms"],
            &["Mar 2", "235 ms"],
            &["Mar 3", "181 ms"],
            &["Mar 4", "205 ms"],
            &["Mar 5", "163 ms"],
        ],
    );
    let (_, _, rgb, legend) =
        render_rgb_with(&h, &r, 80, paint_true(), Motion::Full).expect("single time chart");
    assert!(count_near(&rgb, SERIES_RGB[0], 12) > 800);
    assert_eq!(
        count_near(&rgb, SERIES_RGB[1], 12),
        0,
        "no second series drawn"
    );
    let plain = clean(&legend);
    assert!(
        plain.contains("● Checkout") && plain.contains("Mar 1–Mar 5"),
        "{plain}"
    );
    assert!(plain.contains("Zero-based scale"), "{plain}");
}

#[test]
fn rejects_mixed_units_implicit_plain_pairs_and_mixed_quantities() {
    // Explicit mismatched units: USD vs %
    let (h1, r1) = make(
        &["Month", "Revenue (USD)", "Margin (%)"],
        &[
            &["Jan", "12,000", "31"],
            &["Feb", "13,500", "36"],
            &["Mar", "15,100", "40"],
            &["Apr", "14,800", "36"],
            &["May", "17,200", "42"],
        ],
    );
    assert!(render_rgb_with(&h1, &r1, 90, paint_true(), Motion::Full).is_none());

    // Mixed quantities: currency vs bare stock count
    let (h2, r2) = make(
        &["Month", "Price", "Stock"],
        &[
            &["Jan", "$12", "400"],
            &["Feb", "$14", "380"],
            &["Mar", "$15", "410"],
            &["Apr", "$16", "390"],
            &["May", "$18", "360"],
        ],
    );
    assert!(render_rgb_with(&h2, &r2, 90, paint_true(), Motion::Full).is_none());

    // Two plain columns without explicit units: never guess they share a unit.
    let (h3, r3) = make(
        &["Month", "Orders", "Returns"],
        &[
            &["Jan", "120", "14"],
            &["Feb", "140", "18"],
            &["Mar", "160", "16"],
            &["Apr", "155", "20"],
            &["May", "180", "22"],
        ],
    );
    assert!(render_rgb_with(&h3, &r3, 90, paint_true(), Motion::Full).is_none());

    // Conflicting header unit vs cell unit (EUR cells under USD header).
    let (h4, r4) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "€120", "€80"],
            &["Feb", "€130", "€85"],
            &["Mar", "€140", "€90"],
            &["Apr", "€150", "€95"],
            &["May", "€160", "€100"],
        ],
    );
    assert!(render_rgb_with(&h4, &r4, 90, paint_true(), Motion::Full).is_none());
}

#[test]
fn rejects_malformed_rows_rollups_extremes_and_non_time_tables() {
    // Interleaved rollup inside months breaks the time axis.
    let (h_roll, r_roll) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "100", "80"],
            &["Feb", "110", "82"],
            &["Mar", "120", "85"],
            &["Q1", "330", "247"],
            &["Apr", "130", "90"],
            &["May", "140", "95"],
        ],
    );
    assert!(render_rgb_with(&h_roll, &r_roll, 90, paint_true(), Motion::Full).is_none());

    // Malformed cell inside numeric column.
    let (h_bad, r_bad) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "100", "80"],
            &["Feb", "110", "N/A"],
            &["Mar", "120", "85"],
            &["Apr", "130", "90"],
            &["May", "140", "95"],
        ],
    );
    assert!(render_rgb_with(&h_bad, &r_bad, 90, paint_true(), Motion::Full).is_none());

    // Extreme / out-of-range values: both malformed scientific notation and huge finite values.
    let (h_ext, r_ext) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "1e300", "10"],
            &["Feb", "1e300", "12"],
            &["Mar", "1e300", "14"],
            &["Apr", "1e300", "16"],
            &["May", "1e300", "18"],
        ],
    );
    assert!(render_rgb_with(&h_ext, &r_ext, 90, paint_true(), Motion::Full).is_none());

    let (h_huge, r_huge) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "500,000T", "400,000T"],
            &["Feb", "520,000T", "410,000T"],
            &["Mar", "540,000T", "420,000T"],
            &["Apr", "560,000T", "430,000T"],
            &["May", "580,000T", "440,000T"],
        ],
    );
    assert!(render_rgb_with(&h_huge, &r_huge, 90, paint_true(), Motion::Full).is_none());

    // Huge scale ratio (> 25x) between matching-unit series would crush the smaller series.
    let (h_ratio, r_ratio) = make(
        &["Month", "Revenue (USD)", "Fees (USD)"],
        &[
            &["Jan", "100,000", "120"],
            &["Feb", "110,000", "130"],
            &["Mar", "120,000", "140"],
            &["Apr", "130,000", "150"],
            &["May", "140,000", "160"],
        ],
    );
    assert!(render_rgb_with(&h_ratio, &r_ratio, 90, paint_true(), Motion::Full).is_none());

    // Negative values rejected.
    let (h_neg, r_neg) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "100", "-20"],
            &["Feb", "110", "80"],
            &["Mar", "120", "85"],
            &["Apr", "130", "90"],
            &["May", "140", "95"],
        ],
    );
    assert!(render_rgb_with(&h_neg, &r_neg, 90, paint_true(), Motion::Full).is_none());

    // Non-time categories rejected.
    let (h_cat, r_cat) = make(
        &["Region", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["North", "100", "80"],
            &["South", "110", "82"],
            &["East", "120", "85"],
            &["West", "130", "90"],
            &["Central", "140", "95"],
        ],
    );
    assert!(render_rgb_with(&h_cat, &r_cat, 90, paint_true(), Motion::Full).is_none());
}

#[test]
fn honors_width_color_ascii_tagged_and_screen_reader_fallbacks() {
    let (h, r) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "12,000", "8,200"],
            &["Feb", "13,500", "8,600"],
            &["Mar", "15,100", "9,100"],
            &["Apr", "14,800", "9,400"],
            &["May", "17,200", "10,000"],
            &["Jun", "19,000", "10,800"],
        ],
    );
    assert!(render_rgb_with(&h, &r, 49, paint_true(), Motion::Full).is_none());
    assert!(render_rgb_with(&h, &r, 90, Paint::PLAIN, Motion::Full).is_none());
    assert!(render_rgb_with(
        &h,
        &r,
        90,
        Paint::new(&NIGHT, Depth::None, Signs::Full),
        Motion::Full
    )
    .is_none());
    assert!(render_rgb_with(
        &h,
        &r,
        90,
        Paint::new(&NIGHT, Depth::True, Signs::Ascii),
        Motion::Full
    )
    .is_none());
    assert!(render_rgb_with(&h, &r, 90, Paint::tagged(), Motion::Full).is_none());
    assert!(render_rgb_with(&h, &r, 90, paint_true(), Motion::Words).is_none());
    // Minimum width 50 succeeds and stays within bounds.
    let (_, _, _, legend) =
        render_rgb_with(&h, &r, MIN_WIDTH, paint_true(), Motion::Full).expect("min width");
    for line in legend.lines() {
        assert!(
            text_width(line) <= MIN_WIDTH,
            "line exceeded 50 cols: {line:?}"
        );
    }
}

#[test]
fn non_pixel_trends_keep_both_currency_series() {
    let (h, r) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "12,000", "8,200"],
            &["Feb", "13,500", "8,600"],
            &["Mar", "15,100", "9,100"],
            &["Apr", "14,800", "9,400"],
            &["May", "17,200", "10,000"],
            &["Jun", "19,000", "10,800"],
        ],
    );
    for paint in [paint_true(), Paint::new(&NIGHT, Depth::None, Signs::Full)] {
        let chart = super::super::under(&h, &r, MIN_WIDTH, paint).expect("text chart");
        let text = clean(&chart);
        let (a, b) = text.split_once("Expenses (USD)").unwrap();
        assert!(a.starts_with("Revenue (USD)   Jan 12,000 → Jun 19,000"));
        assert!(b.starts_with("   Jan 8,200 → Jun 10,800"));
        for part in [a, b] {
            assert!(part.chars().any(|c| super::super::SPARK.contains(&c)));
        }
        // The smaller series uses the revenue maximum, so its June bar stays shorter.
        assert!(a.lines().nth(1).unwrap().ends_with('█'));
        assert!(!b.lines().nth(1).unwrap().ends_with('█'));
        assert!(chart.lines().all(|l| text_width(l) <= MIN_WIDTH));
    }
}

fn count_in_rect(
    rgb: &[u8],
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    target: [u8; 3],
    tol: i16,
) -> usize {
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y as usize) * (IMG_W as usize) + (x as usize)) * 3;
            if (i16::from(rgb[idx]) - i16::from(target[0])).abs() <= tol
                && (i16::from(rgb[idx + 1]) - i16::from(target[1])).abs() <= tol
                && (i16::from(rgb[idx + 2]) - i16::from(target[2])).abs() <= tol
            {
                count += 1;
            }
        }
    }
    count
}

fn parse_tick_base_value(tick: &str, unit: Option<ExplicitUnit>) -> f64 {
    let s = tick.trim_start_matches(['$', '€', '£', '¥']);
    let b_mult = if unit == Some(ExplicitUnit::Bytes) {
        1.0
    } else {
        1e9
    };
    let (num_str, mult) = [
        ("PB/s", 1e15),
        ("TB/s", 1e12),
        ("GB/s", 1e9),
        ("MB/s", 1e6),
        ("KB/s", 1e3),
        ("B/s", 1.0),
        ("PiB", 1024.0_f64.powi(5)),
        ("TiB", 1024.0_f64.powi(4)),
        ("GiB", 1024.0_f64.powi(3)),
        ("MiB", 1024.0_f64.powi(2)),
        ("KiB", 1024.0),
        ("THz", 1e12),
        ("GHz", 1e9),
        ("MHz", 1e6),
        ("kHz", 1e3),
        ("Hz", 1.0),
        ("GWh", 1e9),
        ("MWh", 1e6),
        ("kWh", 1e3),
        ("Wh", 1.0),
        ("GW", 1e9),
        ("MW", 1e6),
        ("kW", 1e3),
        ("W", 1.0),
        ("min", 60.0),
        ("ms", 1e-3),
        ("us", 1e-6),
        ("ns", 1e-9),
        ("PB", 1e15),
        ("TB", 1e12),
        ("GB", 1e9),
        ("MB", 1e6),
        ("KB", 1e3),
        ("B", b_mult),
        ("%", 1.0),
        ("h", 3600.0),
        ("s", 1.0),
        ("T", 1e12),
        ("M", 1e6),
        ("k", 1e3),
    ]
    .into_iter()
    .find_map(|(suf, m)| s.strip_suffix(suf).map(|head| (head, m)))
    .unwrap_or((s, 1.0));
    num_str
        .parse::<f64>()
        .unwrap_or_else(|e| panic!("unparseable tick {tick:?}: {e}"))
        * mult
}

fn make_series(unit: Option<ExplicitUnit>, binary_bytes: bool, max_val: f64) -> Series {
    Series {
        name: "Metric".into(),
        unit,
        binary_bytes,
        values: vec![
            max_val * 0.2,
            max_val * 0.5,
            max_val * 0.7,
            max_val * 0.9,
            max_val,
        ],
        raw: vec!["a".into(); 5],
    }
}

#[test]
fn y_axis_ticks_are_exact_honest_and_cover_units_and_tiny_values() {
    let cases: &[(Option<ExplicitUnit>, bool, f64, &[&str])] = &[
        (
            Some(ExplicitUnit::Currency(b'$')),
            false,
            19_000.0,
            &["$0", "$5k", "$10k", "$15k", "$20k"],
        ),
        (
            Some(ExplicitUnit::Currency(b'E')),
            false,
            7_500.0,
            &["€0", "€2000", "€4000", "€6000", "€8000"],
        ),
        (
            Some(ExplicitUnit::Percent),
            false,
            42.0,
            &["0%", "20%", "40%", "60%", "80%"],
        ),
        (
            Some(ExplicitUnit::Currency(b'$')),
            false,
            1.8e9,
            &["$0", "$0.5B", "$1B", "$1.5B", "$2B"],
        ),
        (
            Some(ExplicitUnit::Time),
            false,
            0.235,
            &["0", "75ms", "150ms", "225ms", "300ms"],
        ),
        (
            Some(ExplicitUnit::Time),
            false,
            3e-8,
            &["0", "10ns", "20ns", "30ns", "40ns"],
        ),
        (
            Some(ExplicitUnit::Bytes),
            true,
            512.0 * 1_048_576.0,
            &["0", "200MiB", "400MiB", "600MiB", "800MiB"],
        ),
        (
            Some(ExplicitUnit::Bytes),
            false,
            8e8,
            &["0", "250MB", "500MB", "750MB", "1000MB"],
        ),
        (
            Some(ExplicitUnit::Throughput),
            false,
            5e7,
            &["0", "20MB/s", "40MB/s", "60MB/s", "80MB/s"],
        ),
        (
            Some(ExplicitUnit::Frequency),
            false,
            3.2e9,
            &["0", "1GHz", "2GHz", "3GHz", "4GHz"],
        ),
        (
            Some(ExplicitUnit::Power),
            false,
            4_500.0,
            &["0", "2kW", "4kW", "6kW", "8kW"],
        ),
        (
            Some(ExplicitUnit::Energy),
            false,
            12_000.0,
            &["0", "5kWh", "10kWh", "15kWh", "20kWh"],
        ),
        // Very small values never collapse to false zeros or rounded duplicates.
        (
            Some(ExplicitUnit::Currency(b'$')),
            false,
            0.0005,
            &["$0", "$0.0002", "$0.0004", "$0.0006", "$0.0008"],
        ),
        (
            None,
            false,
            0.00008,
            &["0", "2.5e-5", "5e-5", "7.5e-5", "1e-4"],
        ),
        (None, false, 3e-7, &["0", "1e-7", "2e-7", "3e-7", "4e-7"]),
        (
            Some(ExplicitUnit::Percent),
            false,
            0.002,
            &["0%", "7.5e-4%", "1.5e-3%", "2.25e-3%", "3e-3%"],
        ),
        (None, false, 1e15, &["0", "500T", "1000T", "1500T", "2000T"]),
    ];

    for &(unit, binary_bytes, max_val, expected) in cases {
        let s = make_series(unit, binary_bytes, max_val);
        let axis = compute_y_axis(&[s]).expect("valid y axis");
        let actual: Vec<&str> = axis.ticks.iter().map(String::as_str).collect();
        assert_eq!(actual, expected, "unit={unit:?}, max_val={max_val}");
        assert!(axis.ceiling >= max_val);

        // Every tick parses back to the exact grid value and uses valid bitmap glyphs.
        for (step, tick) in axis.ticks.iter().enumerate() {
            for ch in tick.chars() {
                assert_ne!(glyph(ch), [0; 7], "missing glyph for {ch:?} in {tick:?}");
            }
            let parsed = parse_tick_base_value(tick, unit);
            let expected_val = axis.ceiling * (step as f64 / 4.0);
            if step == 0 {
                assert_eq!(parsed, 0.0, "zero tick {tick:?}");
            } else {
                assert!(parsed > 0.0, "nonzero tick collapsed to zero: {tick:?}");
                let rel = (parsed - expected_val).abs() / expected_val;
                assert!(
                    rel < 1e-12,
                    "tick {tick:?} ({parsed}) != grid {expected_val} (rel={rel})"
                );
            }
        }
        for w in axis.ticks.windows(2) {
            assert_ne!(w[0], w[1], "duplicate adjacent ticks: {:?}", axis.ticks);
        }
    }
}

#[test]
fn x_labels_use_simple_calendar_names_when_meaningful_and_indices_otherwise() {
    assert_eq!(
        format_x_labels(&["January", "February", "March", "April", "May"]),
        ["Jan", "Feb", "Mar", "Apr", "May"]
    );
    assert_eq!(
        format_x_labels(&["2026-01", "2026-02", "2026-03", "2026-04", "2026-05"]),
        ["Jan", "Feb", "Mar", "Apr", "May"]
    );
    assert_eq!(
        format_x_labels(&["Jan 2026", "Feb 2026", "Mar 2026", "Apr 2026", "May 2026"]),
        ["Jan", "Feb", "Mar", "Apr", "May"]
    );
    // Multi-year monthly series with repeated month names falls back to indices.
    let months_18: Vec<String> = (0..18)
        .map(|i| format!("{}-{:02}", 2025 + i / 12, i % 12 + 1))
        .collect();
    let m18_refs: Vec<&str> = months_18.iter().map(String::as_str).collect();
    assert_eq!(
        format_x_labels(&m18_refs),
        (1..=18).map(|i| i.to_string()).collect::<Vec<_>>()
    );
    assert_eq!(
        format_x_labels(&["2021", "2022", "2023", "2024", "2025"]),
        ["2021", "2022", "2023", "2024", "2025"]
    );
    assert_eq!(
        format_x_labels(&["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"]),
        ["Mon", "Tue", "Wed", "Thu", "Fri"]
    );
    // Day-of-month, ISO full date, quarter, and version labels fall back to indices.
    assert_eq!(
        format_x_labels(&["Mar 1", "Mar 2", "Mar 3", "Mar 4", "Mar 5"]),
        ["1", "2", "3", "4", "5"]
    );
    assert_eq!(
        format_x_labels(&[
            "2026-01-01",
            "2026-01-02",
            "2026-01-03",
            "2026-01-04",
            "2026-01-05"
        ]),
        ["1", "2", "3", "4", "5"]
    );
    assert_eq!(
        format_x_labels(&["Q1 2025", "Q2 2025", "Q3 2025", "Q4 2025", "Q1 2026"]),
        ["1", "2", "3", "4", "5"]
    );
}

#[test]
fn sparse_x_labels_avoid_overlap_and_keep_endpoints() {
    let s = make_series(None, false, 1_000.0);
    let y_axis = compute_y_axis(&[s]).expect("axis");

    // 12 months all fit cleanly without overlap.
    let m12 = format_x_labels(&[
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]);
    let lay12 = compute_layout(m12.len(), &y_axis);
    let picked12 = pick_x_label_indices(&m12, &lay12);
    assert_eq!(picked12.len(), 12);

    // 25 years and 40 indexed points thin out sparsely without overlapping or clipping.
    let years25: Vec<String> = (2001..=2025).map(|y| y.to_string()).collect();
    let idx40: Vec<String> = (1..=40).map(|i| i.to_string()).collect();
    for labels in [&years25, &idx40] {
        let n = labels.len();
        let layout = compute_layout(n, &y_axis);
        let picked = pick_x_label_indices(labels, &layout);
        assert!(
            picked.len() < n,
            "expected sparse labels for n={n}, got {picked:?}"
        );
        assert_eq!(picked.first(), Some(&0));
        assert_eq!(picked.last(), Some(&(n - 1)));

        let mut prev_right = 0i32;
        for &i in &picked {
            let tw = text_px_width(&labels[i], LABEL_SCALE);
            let left_px =
                (layout.x_at(i, n).round() as i32 - tw / 2).clamp(4, IMG_W as i32 - tw - 4);
            let right_px = left_px + tw;
            assert!(left_px >= 4 && right_px <= IMG_W as i32 - 4);
            if prev_right > 0 {
                assert!(
                    left_px >= prev_right + 16,
                    "X labels collided at i={i}: prev_right={prev_right}, left={left_px}"
                );
            }
            prev_right = right_px;
        }
    }
}

#[test]
fn renders_legible_y_and_x_axis_labels_without_border_clipping() {
    let (h, r) = make(
        &["Month", "Revenue (USD)", "Expenses (USD)"],
        &[
            &["Jan", "12,000", "8,200"],
            &["Feb", "13,500", "8,600"],
            &["Mar", "15,100", "9,100"],
            &["Apr", "14,800", "9,400"],
            &["May", "17,200", "10,000"],
            &["Jun", "19,000", "10,800"],
        ],
    );
    let (_, _, rgb, _) = render_rgb_with(&h, &r, 90, paint_true(), Motion::Full).expect("chart");

    // Left Y-axis gutter contains crisp label pixels.
    let y_gutter = count_in_rect(&rgb, 4, 10, 76, 300, LABEL_TEXT, 4);
    assert!(
        y_gutter > 400,
        "expected Y-axis tick pixels, got {y_gutter}"
    );

    // Bottom X-axis gutter contains month label pixels.
    let x_gutter = count_in_rect(&rgb, 60, 294, IMG_W - 4, IMG_H - 4, LABEL_TEXT, 4);
    assert!(
        x_gutter > 500,
        "expected X-axis month label pixels, got {x_gutter}"
    );

    // Outer 3px border around the entire image remains free of clipped label text.
    assert_eq!(
        count_in_rect(&rgb, 0, 0, IMG_W, 3, LABEL_TEXT, 4),
        0,
        "top border clip"
    );
    assert_eq!(
        count_in_rect(&rgb, 0, IMG_H - 3, IMG_W, IMG_H, LABEL_TEXT, 4),
        0,
        "bottom border clip"
    );
    assert_eq!(
        count_in_rect(&rgb, 0, 0, 3, IMG_H, LABEL_TEXT, 4),
        0,
        "left border clip"
    );
    assert_eq!(
        count_in_rect(&rgb, IMG_W - 3, 0, IMG_W, IMG_H, LABEL_TEXT, 4),
        0,
        "right border clip"
    );
}
