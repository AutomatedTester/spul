//! The machine, as macOS describes it.

use std::process::Command;

/// The processor, the memory in bytes and the system.
pub(crate) fn describe() -> Result<(String, u64, String), String> {
    let sysctl = |name| said("sysctl", &["-n", name]);
    Ok((
        sysctl("machdep.cpu.brand_string")?,
        sysctl("hw.memsize")?
            .parse()
            .map_err(|e| format!("cannot read hw.memsize: {e}"))?,
        format!("macOS {}", said("sw_vers", &["-productVersion"])?),
    ))
}

fn said(command: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(command)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {command}: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The memory of a process and its descendants, which is not measured here.
pub(crate) fn memory_of(_root: u32) -> Result<u64, String> {
    Err("memory can be measured only where there is a /proc (Linux) or on Windows".to_owned())
}
