//! Ligne « Memoire » du journal : une fuite ou un retard du rendu s'y voit sur la duree.

use std::time::{Duration, Instant};

use super::hosted::Hosted;
use crate::options::Options;

const FIRST: Duration = Duration::from_secs(2 * 60);
const EVERY: Duration = Duration::from_secs(5 * 60);

pub struct MemoryLine {
    next: Instant,
    every: Duration,
}

impl MemoryLine {
    /// `--gc-minutes` garde son nom : il ne regle plus que l'intervalle, faute de ramasse-miettes.
    pub fn new(options: &Options) -> Self {
        let minutes = options.opt_int("gc-minutes").map(|minutes| u64::try_from(minutes).unwrap_or(0));
        MemoryLine {
            next: Instant::now() + FIRST,
            every: minutes.map_or(EVERY, |minutes| Duration::from_secs(minutes * 60)),
        }
    }

    pub fn write_when_due(&mut self, now: Instant, hosted: &Hosted) {
        if now < self.next {
            return;
        }
        self.next = now + self.every;
        let stats: Vec<_> = hosted.buses().iter().map(|bus| bus.stats().snapshot()).collect();
        let worst = |value: fn(&radio_audio::mixing::RenderStatsSnapshot) -> f64| stats.iter().map(value).fold(0.0, f64::max);
        let process = ProcessUsage::read();
        tracing::info!(
            "Memoire : working set {} Mo | threads {} | handles {} | audio : {} overrun(s), rendu max {:.2} ms, trou max {:.1} ms",
            process.resident_mb,
            process.threads,
            process.handles,
            stats.iter().map(|s| s.overruns).sum::<i64>(),
            worst(|s| s.max_render_ms),
            worst(|s| s.max_callback_gap_ms),
        );
    }
}

#[derive(Default)]
struct ProcessUsage {
    resident_mb: u64,
    threads: u64,
    handles: usize,
}

impl ProcessUsage {
    /// Lu dans /proc ; zero ailleurs que sous Linux.
    fn read() -> Self {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let field = |name: &str| {
            let value = status.lines().find_map(|line| line.strip_prefix(name))?;
            value.split_whitespace().next()?.parse::<u64>().ok()
        };
        ProcessUsage {
            resident_mb: field("VmRSS:").unwrap_or(0) / 1024,
            threads: field("Threads:").unwrap_or(0),
            handles: std::fs::read_dir("/proc/self/fd").map_or(0, Iterator::count),
        }
    }
}
