//! What measuring takes on Windows, where PowerShell says what the machine is
//! and what its processes hold.

use std::{collections::BTreeMap, ffi::OsStr, process::Stdio};

use tokio::process::{Child, Command};

/// Has the daemon that `command` starts stop when it is asked to: Windows has
/// no signal for it, so it stops once its input closes.
pub(crate) fn can_be_stopped(command: &mut Command) {
    command.arg("--until-stdin-closes").stdin(Stdio::piped());
}

pub(crate) fn ask_to_stop(daemon: &mut Child, _pid: u32) {
    drop(daemon.stdin.take());
}

/// What the browser at `binary` says its version is. Asked for it on Windows,
/// Chrome opens a window and says nothing.
pub(crate) async fn version_of(binary: &OsStr) -> Result<String, String> {
    let script = "(Get-Item -LiteralPath $env:GIVEN).VersionInfo.ProductVersion";
    powershell(script, &binary.to_string_lossy())
}

/// The processor, the memory in bytes and the system.
pub(crate) fn describe() -> Result<(String, u64, String), String> {
    described(&powershell(DESCRIBE, "")?)
}

/// The memory of process `root` and its descendants.
pub(crate) fn memory_of(root: u32) -> Result<u64, String> {
    held(&powershell(PROCESSES, "")?, root)
        .ok_or_else(|| format!("Windows does not list process {root}"))
}

/// Has Windows say its processor, its memory in bytes and its name, a line each.
const DESCRIBE: &str = "(Get-CimInstance Win32_Processor | Select-Object -First 1).Name
(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory
$os = Get-CimInstance Win32_OperatingSystem
\"$($os.Caption) $($os.Version)\"";

fn described(said: &str) -> Result<(String, u64, String), String> {
    let lines: Vec<&str> = said.lines().map(str::trim).collect();
    let [processor, memory, os] = lines[..] else {
        return Err(format!("Windows described itself as {said:?}"));
    };
    let memory = memory
        .parse()
        .map_err(|e| format!("cannot read the memory {memory:?}: {e}"))?;
    Ok((processor.to_owned(), memory, os.to_owned()))
}

/// What a PowerShell script prints, which finds `given` in $env:GIVEN: what
/// Windows says of itself, it says there.
fn powershell(script: &str, given: &str) -> Result<String, String> {
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("GIVEN", given)
        // Started from PowerShell 7, this one would look for its modules there.
        .env_remove("PSModulePath")
        .output()
        .map_err(|e| format!("cannot run powershell: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("powershell: {}", said.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Has Windows list its processes, a line each: the process, its parent, for
/// how many seconds it has run, and the memory in use that it shares with none.
const PROCESSES: &str =
    "Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | ForEach-Object {
\"$($_.IDProcess) $($_.CreatingProcessID) $($_.ElapsedTime) $($_.WorkingSetPrivate)\" }";

/// The memory in `listed`, what `PROCESSES` prints, of `root` and its
/// descendants.
fn held(listed: &str, root: u32) -> Option<u64> {
    let processes: BTreeMap<u32, [u64; 3]> = listed
        .lines()
        .filter_map(|line| {
            let all: Result<Vec<u64>, _> = line.split_whitespace().map(str::parse).collect();
            let [pid, rest @ ..] = <[u64; 4]>::try_from(all.ok()?).ok()?;
            Some((pid as u32, rest))
        })
        .collect();
    let mut ours = BTreeMap::from([(root, processes.get(&root)?)]);
    let mut todo = vec![root];
    while let Some(parent) = todo.pop() {
        let [_, age, _] = ours[&parent];
        for (pid, process) in &processes {
            // Windows gives an ended process's number to a new one, which is
            // then younger than those the ended one started.
            if process[0] == u64::from(parent) && process[1] <= *age && !ours.contains_key(pid) {
                ours.insert(*pid, process);
                todo.push(*pid);
            }
        }
    }
    Some(ours.values().map(|[_, _, bytes]| bytes).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_names_its_processor_memory_and_system() {
        let said = "AMD EPYC 7763 64-Core Processor                \r\n17175511040\r\n\
                    Microsoft Windows Server 2025 Datacenter 10.0.26100\r\n";
        let (processor, memory, os) = described(said).unwrap();
        assert_eq!(processor, "AMD EPYC 7763 64-Core Processor");
        assert_eq!(memory, 17_175_511_040);
        assert_eq!(os, "Microsoft Windows Server 2025 Datacenter 10.0.26100");
        assert!(described("").is_err());
    }

    #[test]
    fn on_windows_memory_is_that_of_a_process_and_those_it_started() {
        // 7 is ours, with a child and a grandchild. 9 names 7 as its parent and
        // is older, so its parent was another 7. 1 and 2 are each other's.
        let listed = "0 0 900 5\r\n7 1 50 100\r\n8 7 40 20\r\n10 8 40 3\r\n\
                      9 7 60 1000\r\n1 2 90 1000\r\n2 1 90 1000\r\n";
        assert_eq!(held(listed, 7), Some(123));
        assert_eq!(held(listed, 1), Some(2123));
        assert_eq!(held(listed, 11), None);
    }

    #[test]
    fn a_process_holds_memory() {
        assert!(memory_of(std::process::id()).unwrap() > 100_000);
    }
}
