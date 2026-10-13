//! System Monitor data for the cockpit: CPU and memory history.
//!
//! Sampling runs on its own thread (started lazily, once the cockpit is in
//! use) and publishes into a small shared ring; the UI only ever clones a
//! snapshot. Nothing here blocks the UI thread. In unit tests the sampler is
//! inert so no test touches the host.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Samples kept (one per second).
pub const HISTORY: usize = 60;

/// One reading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// Global CPU usage, 0–100.
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    /// The system volume (mounted at `/`), bytes.
    pub disk_used: u64,
    pub disk_total: u64,
    /// Network throughput over the last second, all interfaces, bytes/s.
    pub net_rx: u64,
    pub net_tx: u64,
}

impl Sample {
    pub fn mem_percent(&self) -> f32 {
        if self.mem_total == 0 {
            0.0
        } else {
            self.mem_used as f32 * 100.0 / self.mem_total as f32
        }
    }

    pub fn disk_percent(&self) -> f32 {
        if self.disk_total == 0 {
            0.0
        } else {
            self.disk_used as f32 * 100.0 / self.disk_total as f32
        }
    }
}

/// A bounded series of readings, newest last.
#[derive(Debug, Clone, Default)]
pub struct History {
    cpu: VecDeque<f32>,
    mem: VecDeque<f32>,
    /// Network throughput (rx + tx), bytes/s.
    net: VecDeque<f32>,
    last: Option<Sample>,
}

impl History {
    pub fn push(&mut self, sample: Sample) {
        for (series, value) in [
            (&mut self.cpu, sample.cpu.clamp(0.0, 100.0)),
            (&mut self.mem, sample.mem_percent().clamp(0.0, 100.0)),
            (&mut self.net, (sample.net_rx + sample.net_tx) as f32),
        ] {
            if series.len() == HISTORY {
                series.pop_front();
            }
            series.push_back(value);
        }
        self.last = Some(sample);
    }

    pub fn last(&self) -> Option<Sample> {
        self.last
    }

    /// Newest `n` CPU values, oldest first.
    pub fn cpu(&self, n: usize) -> Vec<f32> {
        tail(&self.cpu, n)
    }

    /// Newest `n` memory-percent values, oldest first.
    pub fn mem(&self, n: usize) -> Vec<f32> {
        tail(&self.mem, n)
    }

    /// Newest `n` network throughput values (bytes/s), oldest first.
    pub fn net(&self, n: usize) -> Vec<f32> {
        tail(&self.net, n)
    }
}

fn tail(series: &VecDeque<f32>, n: usize) -> Vec<f32> {
    let skip = series.len().saturating_sub(n);
    series.iter().skip(skip).copied().collect()
}

/// `width` cells of block-height bars for `values` on a 0–`max` scale, newest
/// at the right; missing history is padded with spaces on the left.
pub fn sparkline(values: &[f32], max: f32, width: usize) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let max = if max > 0.0 { max } else { 1.0 };
    let shown = &values[values.len().saturating_sub(width)..];
    let mut out = " ".repeat(width - shown.len());
    for v in shown {
        let level = ((v / max).clamp(0.0, 1.0) * 7.0).round() as usize;
        out.push(BARS[level.min(7)]);
    }
    out
}

/// Handle to the sampler thread's shared history.
#[derive(Debug, Clone)]
pub struct Monitor {
    shared: Arc<Mutex<History>>,
}

impl Monitor {
    /// Starts the sampler. Inert under `cfg(test)`.
    pub fn spawn() -> Self {
        let shared = Arc::new(Mutex::new(History::default()));
        #[cfg(not(test))]
        {
            let out = Arc::clone(&shared);
            // A failed spawn just leaves the panel reading "n/a".
            let _ = std::thread::Builder::new()
                .name("nova-sysmon".into())
                .spawn(move || sample_forever(out));
        }
        Self { shared }
    }

    /// A copy of the current history (cheap: at most 2 × 60 floats).
    pub fn snapshot(&self) -> History {
        self.shared.lock().map(|h| h.clone()).unwrap_or_default()
    }
}

#[cfg(not(test))]
fn sample_forever(out: Arc<Mutex<History>>) {
    use sysinfo::{MemoryRefreshKind, RefreshKind, System, MINIMUM_CPU_UPDATE_INTERVAL};

    // An unsupported platform ends the sampler; the panel then reads "n/a".
    let Ok(mut sys) = System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(sysinfo::CpuRefreshKind::nothing().with_usage())
            .with_memory(MemoryRefreshKind::nothing().with_ram()),
    ) else {
        return;
    };
    let mut disks = sysinfo::Disks::new_with_refreshed_list().ok();
    let mut nets = sysinfo::Networks::new_with_refreshed_list().ok();
    let disk_now = |disks: &Option<sysinfo::Disks>| {
        disks
            .as_ref()
            .and_then(|d| {
                let list: &[sysinfo::Disk] = d;
                list.iter()
                    .find(|d| d.mount_point() == std::path::Path::new("/"))
                    .or(list.first())
            })
            .map(|d| {
                (
                    d.total_space().saturating_sub(d.available_space()),
                    d.total_space(),
                )
            })
            .unwrap_or((0, 0))
    };
    let mut disk = disk_now(&disks);
    // CPU usage is a delta between two refreshes: take a baseline first.
    sys.refresh_cpu_usage();
    std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL.max(std::time::Duration::from_millis(250)));
    let mut tick: u64 = 0;
    loop {
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        // `received`/`transmitted` count since the previous refresh: one second.
        let (net_rx, net_tx) = nets.as_mut().map_or((0, 0), |n| {
            n.refresh(true);
            n.values()
                .fold((0, 0), |(r, t), d| (r + d.received(), t + d.transmitted()))
        });
        // Free space moves slowly: re-read the disk every 30 s.
        tick += 1;
        if tick.is_multiple_of(30) {
            if let Some(d) = disks.as_mut() {
                d.refresh(true);
            }
            disk = disk_now(&disks);
        }
        let sample = Sample {
            cpu: sys.global_cpu_usage(),
            mem_used: sys.used_memory(),
            mem_total: sys.total_memory(),
            disk_used: disk.0,
            disk_total: disk.1,
            net_rx,
            net_tx,
        };
        match out.lock() {
            Ok(mut h) => h.push(sample),
            Err(_) => return,
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(cpu: f32, used: u64, total: u64) -> Sample {
        Sample {
            cpu,
            mem_used: used,
            mem_total: total,
            disk_used: 1,
            disk_total: 4,
            net_rx: 100,
            net_tx: 50,
        }
    }

    #[test]
    fn history_is_bounded_clamped_and_newest_last() {
        let mut h = History::default();
        assert!(h.last().is_none() && h.cpu(5).is_empty());
        for i in 0..(HISTORY + 10) {
            h.push(sample(i as f32, 1, 2));
        }
        assert_eq!(h.cpu(1000).len(), HISTORY, "bounded to the ring size");
        assert_eq!(h.mem(1000).len(), HISTORY);
        // The newest two readings are 68 and 69, oldest first.
        assert_eq!(h.cpu(2), vec![68.0, 69.0]);
        assert_eq!(h.last().unwrap().cpu, 69.0);

        // Out-of-range readings are clamped into 0-100.
        h.push(sample(250.0, 10, 5));
        assert_eq!(h.cpu(1), vec![100.0]);
        assert_eq!(h.mem(1), vec![100.0]);
        h.push(sample(-5.0, 0, 0));
        assert_eq!(h.cpu(1), vec![0.0]);
        assert_eq!(
            h.mem(1),
            vec![0.0],
            "zero total memory reads as 0%, not NaN"
        );
    }

    #[test]
    fn memory_percent_is_used_over_total() {
        assert_eq!(sample(0.0, 2, 8).mem_percent(), 25.0);
        assert_eq!(sample(0.0, 0, 0).mem_percent(), 0.0);
        assert_eq!(sample(0.0, 0, 0).disk_percent(), 25.0);
        let mut h = History::default();
        h.push(sample(0.0, 1, 2));
        assert_eq!(h.net(5), vec![150.0], "rx + tx");
    }

    #[test]
    fn sparkline_has_fixed_width_and_scales_by_height() {
        let line = sparkline(&[0.0, 50.0, 100.0], 100.0, 6);
        assert_eq!(line.chars().count(), 6, "{line:?}");
        assert_eq!(line, "   ▁▅█");
        // More history than room: the newest values survive.
        let long: Vec<f32> = (0..20).map(|i| i as f32 * 5.0).collect();
        let line = sparkline(&long, 100.0, 4);
        assert_eq!(line.chars().count(), 4);
        assert!(line.ends_with('█'));
        // A zero or negative scale must not divide by zero.
        assert_eq!(sparkline(&[3.0], 0.0, 2).chars().count(), 2);
        assert_eq!(sparkline(&[], 100.0, 3), "   ");
    }

    #[test]
    fn monitor_is_inert_under_test() {
        let m = Monitor::spawn();
        assert!(m.snapshot().last().is_none());
    }
}
