//! Explains a measurement, with the values that each statement rests on.
use super::Run;

/// Findings for one measurement, compared with an earlier one if there is one. States only what the values show.
pub fn advice(run: &Run, base: Option<&Run>) -> Vec<String> {
    let h = &run.hardware;
    let mut found = vec![];
    if let (Some(now), Some(before)) = (run.real(), base.and_then(Run::real))
        && now < before * 0.9
    {
        found.push(format!(
            "The game renders {:.0} % fewer frames itself than in \"{}\" ({now:.1} instead of {before:.1} per second).",
            100.0 * (1.0 - now / before),
            base.map_or("", |b| b.label.as_str()),
        ));
    }
    if let (Some(anr), Some(real)) = (&run.anr, run.real())
        && anr.generated > 0.0
        && real < 40.0
    {
        found.push(format!(
            "Only {real:.0} frames per second are rendered by the game. Generated frames make the picture smoother, \
             but the game reacts as slowly as at {real:.0} FPS. Lower the graphics settings until about 40 are reached."
        ));
    }
    if let Some((vram, total)) = h.vram.zip(h.vram_total)
        && vram.max > total * 0.93
    {
        let users: Vec<String> = run.vram_users.iter().take(4).map(|(n, m)| format!("{n} {m:.0} MiB")).collect();
        found.push(format!(
            "Video memory is almost full ({:.0} of {total:.0} MiB). Data then moves to the slower main memory. Lower \
             the texture quality or close other programs{}.",
            vram.max,
            if users.is_empty() { String::new() } else { format!(". Most is used by: {}", users.join(", ")) },
        ));
    }
    if let Some(share) = h.heat_capped.filter(|s| *s > 0.1) {
        found.push(format!("Heat held the graphics card's clock down {:.0} % of the time.", share * 100.0));
    }
    if let Some(share) = h.power_capped.filter(|s| *s > 0.3) {
        found.push(format!(
            "The graphics card was at its power limit {:.0} % of the time. Anything more it has to do, such as \
             generating frames, costs rendered frames.",
            share * 100.0
        ));
    }
    if let (Some(gpu), Some(core)) = (h.gpu_load, h.cpu_core) {
        if gpu.mean >= 95.0 {
            found.push(format!("The graphics card is the limit (load {:.0} %).", gpu.mean));
        } else if gpu.mean < 85.0 && core.mean > 90.0 {
            found.push(format!(
                "The processor is the limit: its busiest core has {:.0} % load, the graphics card {:.0} %.",
                core.mean, gpu.mean
            ));
        }
    }
    if let Some(mib) = h.swapped_in.filter(|m| *m > 50.0) {
        found.push(format!("{mib:.0} MiB were read back from swap, which causes stutter. Close other programs."));
    }
    if run.optiscaler && run.anr.as_ref().is_none_or(|a| a.generated == 0.0) {
        found.push(
            "ANR is loaded, but it generated no frames. Turn on DLSS frame generation in the game, not FSR or XeSS."
                .into(),
        );
    }
    if run.own_generation.is_none() && run.anr.is_none() && run.displayed.is_some() {
        found.push(
            "If the game's own frame generation is on, only a part of these frames is rendered. Say so with \
             --generation 2 (or 3, 4) to make the comparison fair."
                .into(),
        );
    }
    for line in run.anr.iter().flat_map(|a| &a.problems) {
        found.push(format!("ANR's log says: {line}"));
    }
    found
}
