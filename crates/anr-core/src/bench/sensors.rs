//! Reads the load, clocks, power, temperature and memory of the computer once per second.
use super::stats::Summary;
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// Reasons for a lower clock that NVIDIA reports, by bit.
const POWER_CAP: u64 = 0x4 | 0x80;
const HEAT: u64 = 0x20 | 0x40;

/// One look at the graphics card. `None`: the driver does not say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GpuSample {
    /// Percent.
    pub load: Option<f64>,
    /// MHz.
    pub clock: Option<f64>,
    /// Watt.
    pub power: Option<f64>,
    /// Degrees Celsius.
    pub temperature: Option<f64>,
    /// MiB in use by all programs.
    pub vram: Option<f64>,
    /// MiB on the card.
    pub vram_total: Option<f64>,
    /// Whether the clock is held down by the power limit.
    pub power_capped: Option<bool>,
    /// Whether the clock is held down by heat.
    pub heat_capped: Option<bool>,
}

/// Where the values of the graphics card come from.
enum GpuSource {
    /// One `nvidia-smi` that prints a line per second, and its last line.
    Nvidia(Child, Arc<Mutex<GpuSample>>),
    /// The amdgpu driver's directory of the card, and its sensors.
    Amd(PathBuf, Option<PathBuf>),
    /// Not readable.
    None,
}

/// Reads one line of `nvidia-smi` in the order of [`NVIDIA_FIELDS`].
fn nvidia_line(line: &str) -> GpuSample {
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    let number = |i: usize| fields.get(i).and_then(|f| f.parse().ok());
    let reasons = fields.get(6).and_then(|f| u64::from_str_radix(f.trim_start_matches("0x"), 16).ok());
    GpuSample {
        load: number(0),
        clock: number(1),
        power: number(2),
        temperature: number(3),
        vram: number(4),
        vram_total: number(5),
        power_capped: reasons.map(|r| r & POWER_CAP != 0),
        heat_capped: reasons.map(|r| r & HEAT != 0),
    }
}

const NVIDIA_FIELDS: &str = "utilization.gpu,clocks.gr,power.draw,temperature.gpu,memory.used,memory.total,\
                             clocks_event_reasons.active";

fn number(path: &Path) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.sort();
    found
}

impl GpuSource {
    fn open(paths: &Paths) -> Self {
        // Only started when the driver is there. It keeps running, which costs less than one start per second.
        if paths.proc.join("driver/nvidia/version").exists() {
            let child = Command::new("nvidia-smi")
                .args([&format!("--query-gpu={NVIDIA_FIELDS}"), "--format=csv,noheader,nounits", "-l", "1", "-i", "0"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            match child {
                Ok(mut child) => {
                    let last = Arc::new(Mutex::new(GpuSample::default()));
                    if let Some(out) = child.stdout.take() {
                        let last = Arc::clone(&last);
                        std::thread::spawn(move || {
                            for line in BufReader::new(out).lines().map_while(Result::ok) {
                                *last.lock().unwrap_or_else(|e| e.into_inner()) = nvidia_line(&line);
                            }
                        });
                    }
                    return Self::Nvidia(child, last);
                }
                Err(e) => tracing::warn!("nvidia-smi cannot be started: {e}"),
            }
        }
        // The card with the most memory, so that a graphics unit inside the processor is not taken for it.
        let cards = entries(&paths.sys.join("class/drm")).into_iter().map(|c| c.join("device"));
        let card = cards
            .filter_map(|c| Some((number(&c.join("mem_info_vram_total"))?, c)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, card)| card);
        match card {
            Some(card) => {
                let sensors = entries(&card.join("hwmon")).into_iter().next();
                Self::Amd(card, sensors)
            }
            None => Self::None,
        }
    }

    fn sample(&self) -> GpuSample {
        match self {
            Self::Nvidia(_, last) => *last.lock().unwrap_or_else(|e| e.into_inner()),
            Self::Amd(card, sensors) => {
                let sensor = |name: &str, unit: f64| Some(number(&sensors.as_ref()?.join(name))? / unit);
                let memory = |name: &str| Some(number(&card.join(name))? / 1_048_576.0);
                GpuSample {
                    load: number(&card.join("gpu_busy_percent")),
                    clock: sensor("freq1_input", 1e6),
                    power: sensor("power1_average", 1e6).or_else(|| sensor("power1_input", 1e6)),
                    temperature: sensor("temp1_input", 1e3),
                    vram: memory("mem_info_vram_used"),
                    vram_total: memory("mem_info_vram_total"),
                    power_capped: None,
                    heat_capped: None,
                }
            }
            Self::None => GpuSample::default(),
        }
    }
}

impl Drop for GpuSource {
    fn drop(&mut self) {
        if let Self::Nvidia(child, _) = self {
            // It may have ended by itself; there is nothing else to clean up.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Busy and total time of the whole processor and of each core since the start of the system.
fn cpu_times(paths: &Paths) -> Vec<(u64, u64)> {
    let text = fs::read_to_string(paths.proc.join("stat")).unwrap_or_default();
    text.lines()
        .take_while(|l| l.starts_with("cpu"))
        .map(|l| {
            // user nice system idle iowait irq softirq steal; the rest is already part of user and nice.
            let t: Vec<u64> = l.split_whitespace().skip(1).take(8).filter_map(|v| v.parse().ok()).collect();
            let total: u64 = t.iter().sum();
            (total - t.get(3).unwrap_or(&0) - t.get(4).unwrap_or(&0), total)
        })
        .collect()
}

/// Value of a line such as `MemTotal:  1234 kB` or `pswpin 12`.
fn field(text: &str, name: &str) -> Option<f64> {
    text.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse().ok())
}

/// What was measured in the whole time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hardware {
    /// GPU load in percent.
    pub gpu_load: Option<Summary>,
    /// GPU clock in MHz.
    pub gpu_clock: Option<Summary>,
    /// GPU power in watt.
    pub gpu_power: Option<Summary>,
    /// GPU temperature.
    pub gpu_temperature: Option<Summary>,
    /// Video memory in use by all programs, in MiB.
    pub vram: Option<Summary>,
    /// Video memory of the card in MiB.
    pub vram_total: Option<f64>,
    /// Share of the time in which the power limit held the clock down, 0 to 1.
    pub power_capped: Option<f64>,
    /// Share of the time in which heat held the clock down, 0 to 1.
    pub heat_capped: Option<f64>,
    /// Load of the whole processor in percent.
    pub cpu_load: Option<Summary>,
    /// Load of the busiest core in percent.
    pub cpu_core: Option<Summary>,
    /// Mean clock of the cores in MHz.
    pub cpu_clock: Option<Summary>,
    /// CPU temperature.
    pub cpu_temperature: Option<Summary>,
    /// Memory in use in MiB.
    pub ram: Option<Summary>,
    /// Memory of the computer in MiB.
    pub ram_total: Option<f64>,
    /// MiB read back from swap in the whole time.
    pub swapped_in: Option<f64>,
}

/// Collects samples.
pub struct Sensors {
    paths: Paths,
    gpu: GpuSource,
    cpu_sensor: Option<PathBuf>,
    last: Vec<(u64, u64)>,
    swap_start: Option<f64>,
    rows: Vec<(GpuSample, [Option<f64>; 5])>,
}

impl Sensors {
    /// Opens the sensors that this computer has.
    pub fn open(paths: &Paths) -> Self {
        let cpu_sensor = entries(&paths.sys.join("class/hwmon")).into_iter().find(|dir| {
            let name = fs::read_to_string(dir.join("name")).unwrap_or_default();
            ["coretemp", "k10temp", "zenpower"].contains(&name.trim())
        });
        Self {
            gpu: GpuSource::open(paths),
            cpu_sensor: cpu_sensor.map(|d| d.join("temp1_input")),
            last: cpu_times(paths),
            swap_start: Self::swapped(paths),
            rows: vec![],
            paths: paths.clone(),
        }
    }

    /// Pages read from swap since the start of the system.
    fn swapped(paths: &Paths) -> Option<f64> {
        field(&fs::read_to_string(paths.proc.join("vmstat")).ok()?, "pswpin ")
    }

    /// Takes one sample. The CPU load is the mean since the last call.
    pub fn sample(&mut self) {
        let now = cpu_times(&self.paths);
        let loads: Vec<f64> = now
            .iter()
            .zip(&self.last)
            .filter(|(n, l)| n.1 > l.1)
            .map(|(n, l)| 100.0 * n.0.saturating_sub(l.0) as f64 / (n.1 - l.1) as f64)
            .collect();
        self.last = now;
        let clocks: Vec<f64> = entries(&self.paths.sys.join("devices/system/cpu"))
            .iter()
            .filter_map(|c| number(&c.join("cpufreq/scaling_cur_freq")))
            .map(|khz| khz / 1000.0)
            .collect();
        let memory = fs::read_to_string(self.paths.proc.join("meminfo")).unwrap_or_default();
        let used = field(&memory, "MemTotal:").zip(field(&memory, "MemAvailable:")).map(|(t, a)| (t - a) / 1024.0);
        self.rows.push((
            self.gpu.sample(),
            [
                loads.first().copied(),
                loads.iter().skip(1).copied().max_by(f64::total_cmp),
                (!clocks.is_empty()).then(|| clocks.iter().sum::<f64>() / clocks.len() as f64),
                self.cpu_sensor.as_deref().and_then(number).map(|t| t / 1000.0),
                used,
            ],
        ));
    }

    /// Ends the measurement.
    pub fn finish(self) -> Hardware {
        let gpu = |f: fn(&GpuSample) -> Option<f64>| Summary::of(self.rows.iter().filter_map(|r| f(&r.0)));
        let cpu = |i: usize| Summary::of(self.rows.iter().filter_map(|r| r.1[i]));
        let share = |f: fn(&GpuSample) -> Option<bool>| {
            let all: Vec<bool> = self.rows.iter().filter_map(|r| f(&r.0)).collect();
            (!all.is_empty()).then(|| all.iter().filter(|c| **c).count() as f64 / all.len() as f64)
        };
        let memory = fs::read_to_string(self.paths.proc.join("meminfo")).unwrap_or_default();
        Hardware {
            gpu_load: gpu(|g| g.load),
            gpu_clock: gpu(|g| g.clock),
            gpu_power: gpu(|g| g.power),
            gpu_temperature: gpu(|g| g.temperature),
            vram: gpu(|g| g.vram),
            vram_total: self.rows.iter().rev().find_map(|r| r.0.vram_total),
            power_capped: share(|g| g.power_capped),
            heat_capped: share(|g| g.heat_capped),
            cpu_load: cpu(0),
            cpu_core: cpu(1),
            cpu_clock: cpu(2),
            cpu_temperature: cpu(3),
            ram: cpu(4),
            ram_total: field(&memory, "MemTotal:").map(|k| k / 1024.0),
            // Pages have 4 KiB on every system the app is built for (x86_64).
            swapped_in: self.swap_start.zip(Self::swapped(&self.paths)).map(|(a, b)| (b - a) / 256.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nvidia_lines() {
        let s = nvidia_line("99, 1455, 49.95, 84.10, 3337, 4096, 0x0000000000000004");
        assert_eq!((s.load, s.clock, s.vram, s.vram_total), (Some(99.0), Some(1455.0), Some(3337.0), Some(4096.0)));
        assert_eq!((s.power_capped, s.heat_capped), (Some(true), Some(false)));
        assert_eq!(nvidia_line("[N/A], 300, [N/A], 50, 1, 2, 0x20").heat_capped, Some(true));
        assert_eq!(nvidia_line("[N/A]"), GpuSample::default());
    }
}
