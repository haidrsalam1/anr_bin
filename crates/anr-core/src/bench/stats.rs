//! Frame rate statistics from the times of single frames.
use serde::{Deserialize, Serialize};

/// Mean and largest value of a sensor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    /// Mean.
    pub mean: f64,
    /// Largest.
    pub max: f64,
}

impl Summary {
    /// `None` without values.
    pub fn of(values: impl Iterator<Item = f64>) -> Option<Self> {
        let all: Vec<f64> = values.collect();
        let max = all.iter().copied().max_by(f64::total_cmp)?;
        Some(Self { mean: all.iter().sum::<f64>() / all.len() as f64, max })
    }
}

/// Frame rates of one measurement.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frames {
    /// Number of frames.
    pub count: usize,
    /// Frames divided by time.
    pub average: f64,
    /// Rate during the slowest 1 % of the frames.
    pub low_1: f64,
    /// Rate during the slowest 0.1 % of the frames; `None` with fewer than 1000 frames.
    pub low_01: Option<f64>,
    /// Median time of a frame in ms.
    pub median_ms: f64,
    /// Time in ms that 99 % of the frames do not exceed.
    pub p99_ms: f64,
}

impl Frames {
    /// From the time of each frame in ms. `None` with fewer than 100 frames, which say too little.
    pub fn of(times: &[f64]) -> Option<Self> {
        let mut sorted: Vec<f64> = times.iter().copied().filter(|t| *t > 0.0).collect();
        if sorted.len() < 100 {
            return None;
        }
        sorted.sort_by(f64::total_cmp);
        let n = sorted.len();
        let slowest = |part: usize| {
            let count = (n / part).max(1);
            1000.0 * count as f64 / sorted[n - count..].iter().sum::<f64>()
        };
        Some(Self {
            count: n,
            average: 1000.0 * n as f64 / sorted.iter().sum::<f64>(),
            low_1: slowest(100),
            low_01: (n >= 1000).then(|| slowest(1000)),
            median_ms: sorted[n / 2],
            p99_ms: sorted[(n * 99 / 100).min(n - 1)],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slowest_frames_give_the_lows() {
        let mut times = vec![10.0; 990];
        times.extend([50.0; 9]);
        times.push(100.0);
        let f = Frames::of(&times).unwrap();
        assert_eq!((f.count, f.median_ms, f.p99_ms), (1000, 10.0, 50.0));
        assert!((f.average - 1000.0 * 1000.0 / 10450.0).abs() < 1e-9);
        assert!((f.low_1 - 1000.0 * 10.0 / 550.0).abs() < 1e-9);
        assert!((f.low_01.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(Frames::of(&times[..99]), None);
        assert_eq!(Frames::of(&times[..500]).unwrap().low_01, None);
    }
}
