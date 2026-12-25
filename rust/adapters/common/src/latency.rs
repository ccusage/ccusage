use std::path::{Path, PathBuf};

use ccusage_core::cli::environment::Environment;

// NOTE(2026-12-09): Readers on 9P, SMB, NFS or FUSE mounts wait on a 0.1-1 ms round trip per file operation, so a core-count pool leaves the link idle. Native disks keep the core count because more readers there contended in the kernel (#2355).
const LATENCY_BOUND_READERS: usize = 32;

pub(crate) fn latency_bound_readers(native: usize) -> usize {
    let readers = Environment::current()
        .var("CCUSAGE_IO_THREADS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|&readers| readers > 0);
    readers.unwrap_or_else(|| native.max(LATENCY_BOUND_READERS))
}

pub fn is_latency_bound(root: &Path) -> bool {
    platform::is_latency_bound(root)
}

pub(crate) struct LatencyProbe {
    possible: bool,
    checked: Option<PathBuf>,
    found: bool,
}

impl LatencyProbe {
    pub(crate) fn new() -> Self {
        Self {
            possible: platform::may_be_latency_bound(),
            checked: None,
            found: false,
        }
    }

    pub(crate) fn first_latency_bound(&mut self, file: &Path) -> bool {
        if self.found || !self.possible {
            return false;
        }
        let Some(dir) = file.parent() else {
            return false;
        };
        if self.checked.as_deref() == Some(dir) {
            return false;
        }
        self.found = is_latency_bound(dir);
        self.checked = Some(dir.to_path_buf());
        self.found
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{fs, os::unix::fs::MetadataExt, path::Path, sync::OnceLock};

    use super::{Device, remote_devices_in};

    fn remote_devices() -> &'static [Device] {
        static DEVICES: OnceLock<Vec<Device>> = OnceLock::new();
        DEVICES.get_or_init(|| {
            fs::read_to_string("/proc/self/mountinfo")
                .map(|mountinfo| remote_devices_in(&mountinfo))
                .unwrap_or_default()
        })
    }

    pub(super) fn may_be_latency_bound() -> bool {
        !remote_devices().is_empty()
    }

    pub(super) fn is_latency_bound(root: &Path) -> bool {
        let remote = remote_devices();
        !remote.is_empty()
            && fs::metadata(root)
                .is_ok_and(|metadata| remote.contains(&Device::from_raw(metadata.dev())))
    }
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    pub(super) fn may_be_latency_bound() -> bool {
        true
    }

    pub(super) fn is_latency_bound(root: &Path) -> bool {
        super::is_network_share(root.as_os_str().as_encoded_bytes())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use std::path::Path;

    pub(super) fn may_be_latency_bound() -> bool {
        false
    }

    pub(super) fn is_latency_bound(_root: &Path) -> bool {
        false
    }
}

#[cfg(any(windows, test))]
fn is_network_share(path: &[u8]) -> bool {
    let is_separator = |byte: &u8| matches!(byte, b'\\' | b'/');
    let [first, second, rest @ ..] = path else {
        return false;
    };
    if !is_separator(first) || !is_separator(second) {
        return false;
    }
    let rest = match rest {
        [b'?' | b'.', separator, rest @ ..] if is_separator(separator) => match rest {
            [u, n, c, separator, rest @ ..]
                if is_separator(separator) && [*u, *n, *c].eq_ignore_ascii_case(b"UNC") =>
            {
                rest
            }
            _ => return false,
        },
        _ => rest,
    };
    let mut parts = rest.split(is_separator);
    parts.next().is_some_and(|server| !server.is_empty())
        && parts.next().is_some_and(|share| !share.is_empty())
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Device {
    major: u64,
    minor: u64,
}

#[cfg(any(target_os = "linux", test))]
impl Device {
    fn from_raw(dev: u64) -> Self {
        Self {
            major: ((dev >> 32) & 0xffff_f000) | ((dev >> 8) & 0x0fff),
            minor: ((dev >> 12) & 0xffff_ff00) | (dev & 0x00ff),
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn remote_devices_in(mountinfo: &str) -> Vec<Device> {
    mountinfo
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let device = fields.nth(2)?;
            fields.find(|&field| field == "-")?;
            let fstype = fields.next()?;
            // NOTE(2026-12-13): WSL1 mounts Windows drives as drvfs, which the kernel serves locally. Treating it as remote made 5,000 small files 9-19% slower there, while WSL2 mounts the same drives as 9p.
            let remote = matches!(
                fstype,
                "9p" | "virtiofs" | "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "fuse"
            ) || fstype.starts_with("fuse.");
            if !remote {
                return None;
            }
            let (major, minor) = device.split_once(':')?;
            Some(Device {
                major: major.parse().ok()?,
                minor: minor.parse().ok()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
