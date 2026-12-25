//! Le processus vu par Linux (`System.Diagnostics.Process` dans la version C#).

use std::fs::read_to_string;

/// Unite des temps de /proc (USER_HZ) : 100 sur toutes les architectures servies.
const TICKS_PER_SECOND: f64 = 100.0;

#[derive(Debug, PartialEq)]
pub(super) struct ProcessStats {
    /// Secondes depuis l'epoque Unix.
    pub start_time_seconds: f64,
    pub cpu_seconds: f64,
    pub resident_bytes: u64,
    pub threads: u64,
}

impl ProcessStats {
    /// `None` hors de Linux.
    pub fn read() -> Option<Self> {
        let file = |path| read_to_string(path).ok();
        Self::parse(&file("/proc/self/stat")?, &file("/proc/self/status")?, &file("/proc/stat")?)
    }

    fn parse(stat: &str, status: &str, system: &str) -> Option<Self> {
        // Le nom du programme, entre parentheses, peut contenir des espaces et des parentheses : les champs se comptent apres la derniere, a partir du 3e.
        let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_ascii_whitespace().collect();
        let field = |number: usize| fields.get(number - 3)?.parse::<u64>().ok();
        let line = |text: &str, name: &str| {
            let line = text.lines().find_map(|line| line.strip_prefix(name))?;
            line.split_ascii_whitespace().next()?.parse::<u64>().ok()
        };
        Some(Self {
            start_time_seconds: line(system, "btime ")? as f64 + field(22)? as f64 / TICKS_PER_SECOND,
            cpu_seconds: (field(14)? + field(15)?) as f64 / TICKS_PER_SECOND,
            resident_bytes: line(status, "VmRSS:")? * 1024,
            threads: line(status, "Threads:")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_fields_after_the_program_name() {
        let stat = "42 (radio) (x y) S 1 42 42 0 -1 4194560 100 0 0 0 1234 66 0 0 20 0 17 0 5050 1000 200 18446744073709551615";
        let status = "Name:\tradio) (x y\nVmRSS:\t    2048 kB\nThreads:\t17\n";
        let stats = ProcessStats::parse(stat, status, "cpu  1 2 3\nbtime 1700000000\nprocesses 5\n");
        let expected = ProcessStats {
            start_time_seconds: 1_700_000_050.5,
            cpu_seconds: 13.0,
            resident_bytes: 2048 * 1024,
            threads: 17,
        };
        assert_eq!(stats, Some(expected));
        assert_eq!(ProcessStats::parse("", status, ""), None);
    }
}
