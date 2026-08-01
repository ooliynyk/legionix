//! Mechanical facts about processes holding the discrete GPU open.
//!
//! This module only reads `/proc` and DRM device identity. It neither infers
//! application ownership nor performs process control.

use std::collections::HashSet;
use std::io;
use std::path::Path;

const MAX_ANCESTORS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProcessFacts {
    pub pid: u32,
    pub ppid: Option<u32>,
    pub start_time_ticks: Option<u64>,
    pub uid: Option<u32>,
    pub comm: String,
    pub exe: Option<String>,
    pub cmdline: Option<Vec<String>>,
    pub cgroup: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DGpuOpenNode {
    pub fd: u32,
    pub target: String,
}

/// One exact process with one or more dGPU device nodes open.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DGpuConsumer {
    pub process: ProcessFacts,
    pub open_nodes: Vec<DGpuOpenNode>,
    /// Mechanical parent records, nearest parent first.
    pub ancestors: Vec<ProcessFacts>,
    /// False when a parent vanished, was unreadable, or the bound was reached.
    pub ancestor_chain_complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DGpuConsumerScan {
    pub consumers: Vec<DGpuConsumer>,
    /// False when at least one `/proc/<pid>/fd` directory could not be read.
    pub scan_complete: bool,
}

fn parse_stat(raw: &str) -> Option<(u32, u64)> {
    let rparen = raw.rfind(')')?;
    let parts: Vec<_> = raw[rparen + 1..].split_whitespace().collect();
    // parts[0] is state (field 3), ppid is field 4 and starttime field 22.
    Some((parts.get(1)?.parse().ok()?, parts.get(19)?.parse().ok()?))
}

fn uid_from_status(raw: &str) -> Option<u32> {
    raw.lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn nul_fields(raw: Vec<u8>) -> Vec<String> {
    raw.split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .map(|field| String::from_utf8_lossy(field).into_owned())
        .collect()
}

fn process_facts(proc_root: &Path, pid: u32) -> ProcessFacts {
    let root = proc_root.join(pid.to_string());
    let stat = std::fs::read_to_string(root.join("stat"))
        .ok()
        .and_then(|raw| parse_stat(&raw));
    ProcessFacts {
        pid,
        ppid: stat.map(|value| value.0),
        start_time_ticks: stat.map(|value| value.1),
        uid: std::fs::read_to_string(root.join("status"))
            .ok()
            .and_then(|raw| uid_from_status(&raw)),
        comm: std::fs::read_to_string(root.join("comm"))
            .ok()
            .map(|value| value.trim().to_owned())
            .unwrap_or_default(),
        exe: std::fs::read_link(root.join("exe"))
            .ok()
            .map(|path| path.to_string_lossy().into_owned()),
        cmdline: std::fs::read(root.join("cmdline")).ok().map(nul_fields),
        cgroup: std::fs::read_to_string(root.join("cgroup"))
            .ok()
            .map(|raw| {
                raw.lines()
                    .filter_map(|line| line.rsplit_once(':').map(|(_, path)| path.to_owned()))
                    .collect()
            }),
    }
}

fn ancestor_facts(proc_root: &Path, process: &ProcessFacts) -> (Vec<ProcessFacts>, bool) {
    let mut ancestors = Vec::new();
    let Some(mut parent_pid) = process.ppid else {
        return (ancestors, false);
    };
    for _ in 0..MAX_ANCESTORS {
        if parent_pid == 0 {
            return (ancestors, true);
        }
        let parent = process_facts(proc_root, parent_pid);
        if parent.start_time_ticks.is_none() || parent.uid.is_none() || parent.comm.is_empty() {
            return (ancestors, false);
        }
        let next = parent.ppid;
        ancestors.push(parent);
        match next {
            Some(pid) if pid != parent_pid => parent_pid = pid,
            Some(_) | None => return (ancestors, false),
        }
    }
    (ancestors, false)
}

fn is_nvidia_character_node(target: &str) -> bool {
    matches!(
        target,
        "/dev/nvidiactl" | "/dev/nvidia-modeset" | "/dev/nvidia-uvm" | "/dev/nvidia-uvm-tools"
    ) || target
        .strip_prefix("/dev/nvidia")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
        || target
            .strip_prefix("/dev/nvidia-caps/")
            .is_some_and(|suffix| !suffix.is_empty() && !suffix.contains('/'))
}

fn nvidia_drm_device_nodes() -> io::Result<HashSet<String>> {
    let mut nodes = HashSet::new();
    for entry in std::fs::read_dir("/sys/class/drm")? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_node = name
            .strip_prefix("card")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
            || name.strip_prefix("renderD").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
            });
        if !is_node {
            continue;
        }
        let device_path = entry.path().join("device");
        let nvidia = match std::fs::read_to_string(device_path.join("vendor")) {
            Ok(value) => value.trim().eq_ignore_ascii_case("0x10de"),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !device_path.exists() => false,
            Err(error) => return Err(error),
        };
        if nvidia {
            nodes.insert(format!("/dev/dri/{name}"));
        }
    }
    Ok(nodes)
}

fn scan_proc(proc_root: &Path, drm_nodes: &HashSet<String>) -> io::Result<DGpuConsumerScan> {
    let mut consumers = Vec::new();
    let mut scan_complete = true;
    for entry in std::fs::read_dir(proc_root)? {
        let entry = entry?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let fds = match std::fs::read_dir(entry.path().join("fd")) {
            Ok(fds) => fds,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                scan_complete = false;
                continue;
            }
        };
        let mut open_nodes = Vec::new();
        for fd in fds {
            let fd = match fd {
                Ok(fd) => fd,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    scan_complete = false;
                    continue;
                }
            };
            let target = match std::fs::read_link(fd.path()) {
                Ok(target) => target.to_string_lossy().into_owned(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    scan_complete = false;
                    continue;
                }
            };
            if is_nvidia_character_node(&target) || drm_nodes.contains(&target) {
                let fd = fd.file_name().to_string_lossy().parse().unwrap_or(u32::MAX);
                open_nodes.push(DGpuOpenNode { fd, target });
            }
        }
        if open_nodes.is_empty() {
            continue;
        }
        open_nodes
            .sort_by(|left, right| left.target.cmp(&right.target).then(left.fd.cmp(&right.fd)));
        let process = process_facts(proc_root, pid);
        let (ancestors, ancestor_chain_complete) = ancestor_facts(proc_root, &process);
        consumers.push(DGpuConsumer {
            process,
            open_nodes,
            ancestors,
            ancestor_chain_complete,
        });
    }
    consumers.sort_by_key(|consumer| consumer.process.pid);
    Ok(DGpuConsumerScan {
        consumers,
        scan_complete,
    })
}

/// Enumerate exact dGPU node holders and their bounded mechanical ancestry.
pub fn dgpu_consumers_checked() -> io::Result<DGpuConsumerScan> {
    scan_proc(Path::new("/proc"), &nvidia_drm_device_nodes()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_parser_ignores_spaces_and_parentheses_in_comm() {
        let mut fields = vec!["S", "7"];
        fields.extend(std::iter::repeat_n("0", 17));
        fields.push("12345");
        let raw = format!("42 (worker (gpu)) {}", fields.join(" "));
        assert_eq!(parse_stat(&raw), Some((7, 12345)));
    }

    #[test]
    fn node_match_is_exact_not_an_arbitrary_nvidia_prefix() {
        assert!(is_nvidia_character_node("/dev/nvidia0"));
        assert!(is_nvidia_character_node("/dev/nvidiactl"));
        assert!(!is_nvidia_character_node("/dev/nvidia-not-a-device"));
        assert!(!is_nvidia_character_node("/tmp/dev/nvidia0"));
    }

    #[test]
    fn uid_parser_uses_real_uid() {
        assert_eq!(
            uid_from_status("Name:\tx\nUid:\t1000\t1001\t1001\t1001\n"),
            Some(1000)
        );
    }
}
