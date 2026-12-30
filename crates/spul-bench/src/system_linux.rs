//! The machine and its processes, as Linux lists them in `/proc`.

use std::collections::BTreeMap;

use crate::machine::{linux, read};

/// The processor, the memory in bytes and the system.
pub(crate) fn describe() -> Result<(String, u64, String), String> {
    linux(
        &read("/proc/cpuinfo")?,
        &read("/proc/meminfo")?,
        &read("/etc/os-release")?,
    )
}

/// The memory of process `root` and its descendants: their
/// proportional shares.
pub(crate) fn memory_of(root: u32) -> Result<u64, String> {
    let entries = std::fs::read_dir("/proc").map_err(|_| {
        "memory can be measured only where there is a /proc (Linux) or on Windows".to_owned()
    })?;
    let parents: BTreeMap<u32, u32> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter_map(|pid: u32| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            Some((pid, parent(&stat)?))
        })
        .collect();
    let ours = |pid: u32| {
        std::iter::successors(Some(pid), |pid| parents.get(pid).copied()).any(|pid| pid == root)
    };
    let mut bytes = 0;
    for pid in parents.keys().copied().filter(|pid| ours(*pid)) {
        let path = format!("/proc/{pid}/smaps_rollup");
        match std::fs::read_to_string(&path) {
            Ok(rollup) => bytes += proportional(&rollup).unwrap_or(0),
            // It ended meanwhile.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if e.raw_os_error() == Some(3) => {}
            Err(e) => return Err(format!("cannot read {path}: {e}")),
        }
    }
    Ok(bytes)
}

/// The parent in a `/proc/<pid>/stat`, whose second field is a name in
/// brackets that can hold anything.
fn parent(stat: &str) -> Option<u32> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The `Pss` of a `smaps_rollup`, in bytes.
fn proportional(rollup: &str) -> Option<u64> {
    let line = rollup.lines().find_map(|line| line.strip_prefix("Pss:"))?;
    let kb: u64 = line.trim().trim_end_matches(" kB").parse().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_read_from_what_linux_says_of_a_process() {
        assert_eq!(parent("41 (a) b) S 7 41 41 0"), Some(7));
        assert_eq!(
            proportional("55d0-7ffd ---p [rollup]\nRss: 9 kB\nPss:     120 kB\nPss_Dirty: 4 kB\n"),
            Some(120 * 1024)
        );
    }

    #[test]
    fn a_process_holds_memory() {
        assert!(memory_of(std::process::id()).unwrap() > 100_000);
    }
}
