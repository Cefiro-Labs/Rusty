//! The guest's load for the host's Monitoring charts (`stats`): cumulative
//! CPU time from `/proc/stat` and memory from `/proc/meminfo`. The counters
//! are cumulative, so the host turns two samples into a CPU percentage.
//!
//! Plain `std`, so its parsing is tested on any system.

/// One sample of the guest's load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// CPU time of every core since boot, in clock ticks.
    pub cpu_total: u64,
    /// The part of `cpu_total` spent idle or waiting for I/O.
    pub cpu_idle: u64,
    pub mem_total_kib: u64,
    /// Memory that can be used without swapping (`MemAvailable`).
    pub mem_available_kib: u64,
}

pub fn read() -> Result<Stats, String> {
    let stat = std::fs::read_to_string("/proc/stat").map_err(|e| format!("/proc/stat: {e}"))?;
    let mem = std::fs::read_to_string("/proc/meminfo").map_err(|e| format!("/proc/meminfo: {e}"))?;
    let (cpu_total, cpu_idle) = parse_cpu(&stat).ok_or_else(|| msg!("{}: unexpected format", "/proc/stat"))?;
    let (mem_total_kib, mem_available_kib) =
        parse_mem(&mem).ok_or_else(|| msg!("{}: unexpected format", "/proc/meminfo"))?;
    Ok(Stats {
        cpu_total,
        cpu_idle,
        mem_total_kib,
        mem_available_kib,
    })
}

/// `(total, idle)` from the aggregate `cpu` line: user, nice, system, idle,
/// iowait, irq, softirq, steal. The guest columns that may follow are already
/// counted in user and nice.
fn parse_cpu(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    if v.len() < 4 {
        return None;
    }
    let total = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

/// `(MemTotal, MemAvailable)` in KiB.
fn parse_mem(meminfo: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        meminfo.lines().find_map(|l| {
            l.strip_prefix(name)?
                .strip_prefix(':')?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
    };
    Some((field("MemTotal")?, field("MemAvailable")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_line() {
        let stat = "cpu  10 2 30 400 5 6 7 8 90 1\ncpu0 1 1 1 1 1 1 1 1 0 0\nintr 1\n";
        // The guest columns (90, 1) are left out.
        assert_eq!(parse_cpu(stat), Some((468, 405)));
        // Old kernels: only user, nice, system, idle.
        assert_eq!(parse_cpu("cpu 1 2 3 4\n"), Some((10, 4)));
        assert_eq!(parse_cpu("cpu 1 2 3\n"), None);
        assert_eq!(parse_cpu("cpu0 1 2 3 4\n"), None, "only the aggregate line");
        assert_eq!(parse_cpu("cpu 1 x 3 4\n"), None);
    }

    #[test]
    fn memory() {
        let meminfo = "MemTotal:         503452 kB\nMemFree:          401234 kB\nMemAvailable:     452100 kB\n";
        assert_eq!(parse_mem(meminfo), Some((503452, 452100)));
        assert_eq!(parse_mem("MemTotal: 1 kB\n"), None);
        assert_eq!(parse_mem("MemTotalX: 1 kB\nMemAvailable: 1 kB\n"), None);
    }
}
