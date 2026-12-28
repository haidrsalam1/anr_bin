//! Measures a running game and compares measurements: `anr_bin --benchmark`.
//!
//! The displayed frame rate comes from MangoHud, which counts every frame that reaches the screen, generated ones
//! included. The rate of the frames that the game itself renders comes from ANR's own log.
pub mod sensors;
pub mod stats;

mod advice;
mod report;

pub use advice::advice;
pub use report::{comparison, describe};

use crate::error::{Error, IoContext, Result};
use crate::fsutil;
use crate::gpu;
use crate::model::Game;
use crate::optiscaler::{self, Detected};
use crate::paths::Paths;
use crate::process::{self, Process};
use regex::Regex;
use sensors::{Hardware, Sensors};
use serde::{Deserialize, Serialize};
use stats::Frames;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// What ANR's log says about the measured time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnrFrames {
    /// Frames per second that the game rendered.
    pub real: f64,
    /// Generated frames per second.
    pub generated: f64,
    /// Lines of the log that report a problem, at most five.
    pub problems: Vec<String>,
}

/// One measurement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// When.
    pub time: chrono::DateTime<chrono::Local>,
    /// Game id, as in [`Game::id`].
    pub game_id: String,
    /// Game name.
    pub game: String,
    /// What is compared, such as "without ANR".
    pub label: String,
    /// Measured seconds.
    pub seconds: f64,
    /// Every frame on the screen, generated ones included. `None` without MangoHud.
    pub displayed: Option<Frames>,
    /// `None` if ANR generated no frames.
    pub anr: Option<AnrFrames>,
    /// Whether the game has loaded OptiScaler.
    pub optiscaler: bool,
    /// Frames on the screen for each rendered frame, by the game's own frame generation, if the user said so.
    pub own_generation: Option<u32>,
    /// Graphics card and driver.
    pub gpu: String,
    /// Proton version.
    pub proton: String,
    /// Direct3D translation layers that the game has loaded.
    pub layers: Vec<String>,
    /// Sensors.
    pub hardware: Hardware,
    /// Programs with the most video memory at the end, in MiB. Only with NVIDIA.
    pub vram_users: Vec<(String, f64)>,
}

impl Run {
    /// Frames per second that the game renders itself, if that is known.
    pub fn real(&self) -> Option<f64> {
        match (&self.anr, self.displayed) {
            (Some(anr), _) => Some(anr.real),
            (None, Some(shown)) => Some(shown.average / f64::from(self.own_generation.unwrap_or(1).max(1))),
            (None, None) => None,
        }
    }
}

/// How to measure.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Length.
    pub time: Duration,
    /// Name of the measurement; by default whether ANR is active.
    pub label: Option<String>,
    /// See [`Run::own_generation`].
    pub own_generation: Option<u32>,
}

/// Directory of the measurements.
fn dir(paths: &Paths) -> PathBuf {
    paths.app_data().join("benchmarks")
}

/// Steam launch option that lets MangoHud count frames for a measurement. MangoHud shows nothing on the screen.
///
/// It logs from the start of the game, because its control socket does not answer in games that create more
/// than one Vulkan instance, such as Dying Light 2.
pub fn launch_option(paths: &Paths) -> Result<String> {
    let dir = dir(paths);
    let text = dir.to_str().filter(|d| !d.contains([',', '"', '$', '`', '\\']));
    let text = text.ok_or_else(|| Error::Refused(format!("MangoHud cannot write to {}", dir.display())))?;
    Ok(format!("MANGOHUD_CONFIG=\"no_display,autostart_log=1,log_interval=0,output_folder={text}\" mangohud %command%"))
}

/// Frame times in ms from the part of a MangoHud log after `start`.
fn frame_times(log: &[u8], start: usize) -> Vec<f64> {
    let text = String::from_utf8_lossy(log);
    let column = text.lines().find(|l| l.starts_with("fps,"));
    let Some(column) = column.and_then(|h| h.split(',').position(|c| c == "frametime")) else { return vec![] };
    let part = String::from_utf8_lossy(log.get(start..).unwrap_or_default());
    // The first and the last line can be incomplete.
    let part = part.split_once('\n').map_or("", |p| p.1);
    let part = part.rsplit_once('\n').map_or("", |p| p.0);
    part.lines()
        .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
        .filter_map(|l| l.split(',').nth(column)?.parse().ok())
        .collect()
}

/// The log that MangoHud writes at this moment, and its length. Deletes the logs of games that have ended.
fn active_log(folder: &Path) -> Option<(PathBuf, usize)> {
    let length = |f: &Path| std::fs::metadata(f).map_or(0, |m| m.len());
    let before: Vec<(PathBuf, u64)> = csv_files(folder).into_iter().map(|f| (f.clone(), length(&f))).collect();
    std::thread::sleep(Duration::from_secs(1));
    let (active, ended): (Vec<_>, Vec<_>) = before.into_iter().partition(|(f, old)| length(f) > *old);
    for (file, _) in ended {
        let age = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > Duration::from_secs(600))
            && let Err(e) = fsutil::remove_file(&file)
        {
            tracing::warn!("{e}");
        }
    }
    let file = active.into_iter().next()?.0;
    let start = usize::try_from(length(&file)).ok()?;
    Some((file, start))
}

fn csv_files(dir: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|e| e == "csv")).collect()
}

static PACING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"pacing: (\d+) real frames in ([\d.]+) s,.* evaluates ours (\d+)").expect("the pattern is constant")
});

/// Reads the part of ANR's log that was written during a measurement.
fn anr_frames(text: &str) -> Option<AnrFrames> {
    let problems: Vec<String> = text
        .lines()
        .filter(|l| l.contains("[error]") || l.contains("[warning]") || l.contains("[critical]"))
        .map(str::to_owned)
        .take(5)
        .collect();
    let lines: Vec<(f64, f64, f64)> = PACING
        .captures_iter(text)
        .filter_map(|c| Some((c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?)))
        .collect();
    // The first line also counts frames from before the measurement.
    let lines = if lines.len() > 1 { &lines[1..] } else { &lines[..] };
    let sum = |f: fn(&(f64, f64, f64)) -> f64| lines.iter().map(f).sum::<f64>();
    let (frames, seconds, generated) = (sum(|l| l.0), sum(|l| l.1), sum(|l| l.2));
    if generated > 0.0 && seconds > 0.0 {
        return Some(AnrFrames { real: frames / seconds, generated: generated / seconds, problems });
    }
    (!problems.is_empty()).then(|| AnrFrames { problems, ..Default::default() })
}

/// The newest log of ANR and its length.
fn anr_log(provider: &Path) -> Option<(PathBuf, u64)> {
    let files = std::fs::read_dir(provider).ok()?.flatten().filter(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.starts_with("nr_fg-") && name.ends_with(".log")
    });
    let newest = files.max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
    Some((newest.path(), newest.metadata().ok()?.len()))
}

fn read_from(file: &Path, start: u64) -> Result<String> {
    let mut bytes = vec![];
    let mut open = std::fs::File::open(file).ctx("cannot open", file)?;
    open.seek(SeekFrom::Start(start)).ctx("cannot read", file)?;
    open.read_to_end(&mut bytes).ctx("cannot read", file)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Names of the loaded files that translate Direct3D, and whether OptiScaler is among the files.
fn loaded(paths: &Paths, process: &Process, dir: &Path, proxy: Option<&str>) -> (Vec<String>, bool) {
    let maps = std::fs::read(paths.proc.join(format!("{}/maps", process.pid))).unwrap_or_default();
    let maps = String::from_utf8_lossy(&maps).to_lowercase();
    let known = [("d3d12core.dll", "VKD3D-Proton"), ("d3d11.dll", "DXVK"), ("d3d9.dll", "DXVK (Direct3D 9)")];
    let layers = known.iter().filter(|(f, _)| maps.contains(&format!("/{f}"))).map(|(_, n)| (*n).to_owned()).collect();
    let folder = dir.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    (layers, proxy.is_some_and(|p| maps.contains(&format!("/{folder}/{}", p.to_lowercase()))))
}

/// Video memory per program from `nvidia-smi pmon`, the largest first.
fn vram_users(paths: &Paths) -> Vec<(String, f64)> {
    if !paths.proc.join("driver/nvidia/version").exists() {
        return vec![];
    }
    let output = std::process::Command::new("nvidia-smi").args(["pmon", "-c", "1", "-s", "m"]).output();
    let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    parse_pmon(&text)
}

fn parse_pmon(text: &str) -> Vec<(String, f64)> {
    let columns: Vec<&str> = text.lines().next().unwrap_or("").trim_start_matches('#').split_whitespace().collect();
    let place = |name: &str| columns.iter().position(|c| *c == name);
    let (Some(memory), Some(command)) = (place("fb"), place("command")) else { return vec![] };
    let mut sums = std::collections::BTreeMap::<String, f64>::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let (Some(Ok(mib)), Some(name)) = (words.get(memory).map(|m| m.parse::<f64>()), words.get(command..)) {
            *sums.entry(name.join(" ")).or_default() += mib;
        }
    }
    let mut users: Vec<_> = sums.into_iter().filter(|u| u.1 >= 10.0).collect();
    users.sort_by(|a, b| b.1.total_cmp(&a.1));
    users.truncate(8);
    users
}

/// Measures a running game. Reads only; neither the game nor its settings are changed.
pub fn measure(paths: &Paths, game: &Game, plan: &Plan, tick: &mut dyn FnMut(Duration)) -> Result<Run> {
    let dir_game = game.exe_dir().ok_or_else(|| Error::Refused("the game's executable is not known".into()))?;
    let find = || process::game_process(&process::list(&paths.proc), &dir_game).cloned();
    let process = find().ok_or_else(|| {
        Error::Refused(format!("{} does not run. Start it, load the scene to measure, and try again", game.name))
    })?;
    let install = match optiscaler::detect(&dir_game)? {
        Detected::Anr(install) => Some(install),
        _ => None,
    };
    let proxy =
        install.as_ref().and_then(|i| i.proxy.clone()).or_else(|| optiscaler::active(&dir_game).map(Into::into));
    let log = install.as_ref().and_then(|i| anr_log(&i.provider));
    let folder = dir(paths);
    fsutil::create_dir(&folder)?;
    let counting = active_log(&folder);
    let mut sensors = Sensors::open(paths);
    let clock = Instant::now();
    while clock.elapsed() < plan.time {
        std::thread::sleep(Duration::from_secs(1).min(plan.time - clock.elapsed().min(plan.time)));
        if !paths.proc.join(process.pid.to_string()).exists() {
            return Err(Error::GameEnded("the game ended during the measurement; nothing was saved".into()));
        }
        sensors.sample();
        tick(clock.elapsed());
    }
    let seconds = clock.elapsed().as_secs_f64();
    let hardware = sensors.finish();
    let (layers, optiscaler) = loaded(paths, &process, &dir_game, proxy.as_deref());
    let displayed = match counting {
        Some((file, start)) => Frames::of(&frame_times(&std::fs::read(&file).ctx("cannot read", &file)?, start)),
        None => None,
    };
    let anr = match &log {
        Some((file, start)) => anr_frames(&read_from(file, *start)?),
        None => None,
    };
    let generating = anr.as_ref().is_some_and(|a| a.generated > 0.0);
    let default_label = match (generating, optiscaler) {
        (true, _) => "with ANR",
        (false, true) => "ANR loaded, no frames generated",
        (false, false) => "without ANR",
    };
    let gpu = gpu::detect(paths).into_iter().next();
    Ok(Run {
        time: chrono::Local::now(),
        game_id: game.id.clone(),
        game: game.name.clone(),
        label: plan.label.clone().unwrap_or_else(|| default_label.into()),
        seconds,
        displayed,
        anr,
        optiscaler,
        own_generation: plan.own_generation,
        gpu: gpu.map_or_else(|| "unknown".into(), |g| format!("{} {} ({})", g.vendor, g.model, g.driver)),
        proton: game.launchers.iter().find_map(|l| l.tool.as_ref()).map_or("unknown".into(), |t| t.name.clone()),
        layers,
        hardware,
        vram_users: vram_users(paths),
    })
}

fn runs_file(paths: &Paths) -> PathBuf {
    dir(paths).join("runs.jsonl")
}

/// Adds a measurement to the saved ones.
pub fn save(paths: &Paths, run: &Run) -> Result<()> {
    let file = runs_file(paths);
    fsutil::create_dir(&dir(paths))?;
    let mut line = serde_json::to_string(run).map_err(|e| Error::format(&file, e))?;
    line.push('\n');
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&file).ctx("cannot open", &file)?;
    out.write_all(line.as_bytes()).ctx("cannot write", &file)
}

/// Saved measurements of a game, oldest first.
pub fn load(paths: &Paths, game_id: &str) -> Result<Vec<Run>> {
    let file = runs_file(paths);
    if !file.exists() {
        return Ok(vec![]);
    }
    let text = fsutil::read_text(&file)?;
    let runs = text.lines().filter_map(|l| {
        serde_json::from_str::<Run>(l).inspect_err(|e| tracing::warn!("a measurement is not readable: {e}")).ok()
    });
    Ok(runs.filter(|r| r.game_id == game_id).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_mangohud_log() {
        let head = "os,cpu\nX,Y\nfps,frametime,cpu_load\n";
        let log = format!("{head}122.6,8.15484,13.9\n119.1,8.38994,13.9\nbroken\n119.1,8.5,13.9\n119.1,8.");
        assert_eq!(frame_times(log.as_bytes(), 0), [8.15484, 8.38994, 8.5]);
        // From the middle of the first frame's line on.
        assert_eq!(frame_times(log.as_bytes(), head.len() + 3), [8.38994, 8.5]);
        assert!(frame_times(log.as_bytes(), log.len() + 9).is_empty());
        assert!(frame_times(b"", 0).is_empty());
    }

    #[test]
    fn only_a_log_that_grows_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("a.csv"), dir.path().join("b.csv"));
        std::fs::write(&old, "fps,frametime\n1,1\n").unwrap();
        std::fs::write(&new, "fps,frametime\n").unwrap();
        assert!(active_log(dir.path()).is_none());
        let writer = std::thread::spawn({
            let new = new.clone();
            move || {
                for _ in 0..30 {
                    std::thread::sleep(Duration::from_millis(50));
                    let mut file = std::fs::OpenOptions::new().append(true).open(&new).unwrap();
                    file.write_all(b"100,10\n").unwrap();
                }
            }
        });
        assert_eq!(active_log(dir.path()).unwrap().0, new);
        writer.join().unwrap();
        // The log of a game that ended a moment ago stays.
        assert!(old.exists());
    }

    #[test]
    fn real_and_generated_frames_come_from_the_log_of_anr() {
        let line = |frames, secs, ours| {
            format!(
                "[22:31:28.572] [info] pacing: {frames} real frames in {secs} s, interval median 59.46 p99 70.54 max 74.37 ms, 0 spikes (0.0/min); evaluates ours {ours} NVIDIA's 0; our evaluate CPU p99 0.583\n"
            )
        };
        let text = line(5, "102.9", 13) + &line(167, "10.0", 491) + &line(160, "10.0", 468);
        let frames = anr_frames(&text).unwrap();
        assert!((frames.real - 16.35).abs() < 1e-9 && (frames.generated - 47.95).abs() < 1e-9, "{frames:?}");
        assert_eq!(anr_frames(&line(300, "10.0", 0)), None);
        assert_eq!(anr_frames("[1] [error] no device\n").unwrap().problems.len(), 1);
    }

    #[test]
    fn sums_the_video_memory_of_each_program() {
        let text = "# gpu         pid   type     fb   ccpm    command \n# Idx           #    C/G     MB     MB    name \n    0       1735     G    135      0    Hyprland\n    0    13042   C+G     83      0    renderD128 --cr\n    0    13043   C+G     20      0    renderD128 --cr\n    0  7  G  2  0  small\n    0  8  G  -  -  -\n";
        let want = vec![("Hyprland".to_owned(), 135.0), ("renderD128 --cr".to_owned(), 103.0)];
        assert_eq!(parse_pmon(text), want);
    }
}
