//! Turns measurements into text.
use super::stats::Summary;
use super::{Run, advice};
use std::fmt::Write;

/// Name and value of every row of the table.
fn rows(run: &Run) -> Vec<(&'static str, Option<String>)> {
    let h = &run.hardware;
    let shown = run.displayed;
    let range = |s: Option<Summary>, unit: &str| s.map(|s| format!("{:.0} (max {:.0}) {unit}", s.mean, s.max));
    let of = |s: Option<Summary>, total: Option<f64>| {
        s.map(|s| format!("{:.0} (max {:.0}) of {:.0} MiB", s.mean, s.max, total.unwrap_or(0.0)))
    };
    let share = |s: Option<f64>| s.map(|s| format!("{:.0} % of the time", s * 100.0));
    vec![
        ("Real FPS (rendered)", run.real().map(|f| format!("{f:.1}"))),
        ("Generated FPS (ANR)", run.anr.as_ref().map(|a| format!("{:.1}", a.generated))),
        ("Displayed FPS", shown.map(|f| format!("{:.1}", f.average))),
        ("Displayed, 1 % low", shown.map(|f| format!("{:.1}", f.low_1))),
        ("Displayed, 0.1 % low", shown.and_then(|f| f.low_01).map(|f| format!("{f:.1}"))),
        ("Frame time", shown.map(|f| format!("{:.1} ms, 99 %: {:.1} ms", f.median_ms, f.p99_ms))),
        ("GPU load", range(h.gpu_load, "%")),
        ("GPU clock", range(h.gpu_clock, "MHz")),
        ("GPU power", range(h.gpu_power, "W")),
        ("GPU temperature", range(h.gpu_temperature, "°C")),
        ("At power limit", share(h.power_capped)),
        ("Slowed by heat", share(h.heat_capped)),
        ("VRAM, all programs", of(h.vram, h.vram_total)),
        ("CPU load", range(h.cpu_load, "%")),
        ("Busiest core", range(h.cpu_core, "%")),
        ("CPU clock", range(h.cpu_clock, "MHz")),
        ("CPU temperature", range(h.cpu_temperature, "°C")),
        ("RAM", of(h.ram, h.ram_total)),
        ("Read from swap", h.swapped_in.map(|m| format!("{m:.0} MiB"))),
        ("Proton", Some(run.proton.clone())),
        ("Direct3D through", (!run.layers.is_empty()).then(|| run.layers.join(", "))),
        ("Graphics card", Some(run.gpu.clone())),
        ("Length", Some(format!("{:.0} s", run.seconds))),
    ]
}

/// One measurement as text.
pub fn describe(run: &Run) -> String {
    let mut out = format!("{} - {}\n", run.game, run.label);
    for (name, value) in rows(run) {
        let _ = writeln!(out, "  {name:<22}{}", value.as_deref().unwrap_or("not known"));
    }
    out
}

/// The newest measurement of each label side by side, and what follows from them. The first one is the base.
pub fn comparison(runs: &[Run]) -> String {
    let mut newest: Vec<&Run> = vec![];
    for run in runs {
        match newest.iter_mut().find(|r| r.label == run.label) {
            Some(old) => *old = run,
            None => newest.push(run),
        }
    }
    // The measurement without ANR is what the others are compared with, whenever it was made.
    newest.sort_by_key(|r| r.anr.is_some() || r.optiscaler);
    let Some(base) = newest.first().copied() else { return "There are no measurements yet.\n".into() };

    let tables: Vec<_> = newest.iter().map(|r| rows(r)).collect();
    let cell = |column: usize, row: usize| tables[column][row].1.clone().unwrap_or_else(|| "not known".into());
    let width: Vec<usize> = (0..newest.len())
        .map(|c| {
            let longest = (0..tables[c].len()).map(|r| cell(c, r).chars().count()).max().unwrap_or(0);
            longest.max(newest[c].label.chars().count()) + 2
        })
        .collect();
    let mut out = format!("{}\n\n{:<22}", base.game, "");
    for (run, width) in newest.iter().zip(&width) {
        let _ = write!(out, "{:<width$}", run.label.to_uppercase());
    }
    out.push('\n');
    for (row, (name, _)) in tables[0].iter().enumerate() {
        let _ = write!(out, "{name:<22}");
        for (column, width) in width.iter().enumerate() {
            let _ = write!(out, "{:<width$}", cell(column, row));
        }
        out.push('\n');
    }
    for (i, run) in newest.iter().enumerate() {
        let notes = advice(run, (i > 0).then_some(base));
        if !notes.is_empty() {
            let _ = writeln!(out, "\n{}:", run.label);
            for note in notes {
                let _ = writeln!(out, "  - {note}");
            }
        }
    }
    out.lines().map(|l| format!("{}\n", l.trim_end())).collect()
}
