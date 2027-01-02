use std::path::{Path, PathBuf};

use ccusage_core::cli::environment::Environment;

// NOTE(2026-12-09): A reader on a WSL2 Windows drive waits on a host round trip per file operation, so a core-count pool leaves the link idle. Native disks keep the core count because more readers there contended in the kernel (#2355). CCUSAGE_IO_THREADS overrides the count.
const WINDOWS_DRIVE_READERS: usize = 64;

// NOTE(2027-01-02): Up to this many files the extra readers save nothing on WSL2 and cost memory. From 512 files they cut report time.
pub(crate) const FILES_BEFORE_DRIVE_READERS: usize = 256;

pub(crate) fn windows_drive_readers(native: usize) -> usize {
    Environment::current()
        .var("CCUSAGE_IO_THREADS")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .filter(|&readers| readers > 0)
        .unwrap_or_else(|| native.max(WINDOWS_DRIVE_READERS))
}

pub(crate) struct DriveProbe {
    detect: Option<fn(&Path) -> bool>,
    checked: Option<PathBuf>,
}

impl DriveProbe {
    pub(crate) fn new() -> Self {
        Self::with_detector(platform::has_windows_drives().then_some(platform::is_on_windows_drive))
    }

    pub(crate) fn with_detector(detect: Option<fn(&Path) -> bool>) -> Self {
        Self {
            detect,
            checked: None,
        }
    }

    pub(crate) fn is_possible(&self) -> bool {
        self.detect.is_some()
    }

    pub(crate) fn first_on_windows_drive(&mut self, file: &Path) -> bool {
        let (Some(detect), Some(dir)) = (self.detect, file.parent()) else {
            return false;
        };
        // NOTE(2027-01-02): A directory's verdict covers its regular files only. A file symlink can point onto a Windows drive.
        ccusage_core::profiler::count("io.metadata.path", 1);
        let is_symlink = file.is_symlink();
        if !is_symlink && self.checked.as_deref() == Some(dir) {
            return false;
        }
        if detect(file) {
            self.detect = None;
            return true;
        }
        if !is_symlink {
            self.checked = Some(dir.to_path_buf());
        }
        false
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{fs::File, os::unix::fs::MetadataExt, path::Path, sync::OnceLock};

    use ccusage_core::cli::environment::Environment;

    use crate::{Device, windows_drives};

    fn drives() -> &'static [Device] {
        static DRIVES: OnceLock<Vec<Device>> = OnceLock::new();
        DRIVES.get_or_init(|| {
            if Environment::current()
                .var_os("WSL_DISTRO_NAME")
                .is_none_or(|value| value.is_empty())
            {
                return Vec::new();
            }
            File::open("/proc/self/mountinfo")
                .map(windows_drives)
                .unwrap_or_default()
        })
    }

    pub(super) fn has_windows_drives() -> bool {
        !drives().is_empty()
    }

    pub(super) fn is_on_windows_drive(path: &Path) -> bool {
        ccusage_core::profiler::metadata(path).is_ok_and(|metadata| {
            let dev = metadata.dev();
            drives().contains(&(rustix::fs::major(dev), rustix::fs::minor(dev)))
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::path::Path;

    pub(super) fn has_windows_drives() -> bool {
        false
    }

    pub(super) fn is_on_windows_drive(_path: &Path) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ccusage_core::cli::environment::Environment;

    use super::{DriveProbe, windows_drive_readers};

    #[test]
    fn readers_default_to_at_least_sixty_four_unless_overridden() {
        Environment::with_vars([("CCUSAGE_IO_THREADS", None)]).run(|| {
            assert_eq!(windows_drive_readers(4), 64);
            assert_eq!(windows_drive_readers(96), 96);
        });
        Environment::with_var("CCUSAGE_IO_THREADS", " 8 ").run(|| {
            assert_eq!(windows_drive_readers(96), 8);
        });
        for invalid in ["0", "-1", "many", ""] {
            Environment::with_var("CCUSAGE_IO_THREADS", invalid).run(|| {
                assert_eq!(windows_drive_readers(4), 64, "{invalid}");
            });
        }
    }

    #[test]
    fn asks_about_the_file_so_that_file_symlinks_are_followed() {
        let mut probe = DriveProbe::with_detector(Some(|path| path.ends_with("linked.jsonl")));

        assert!(probe.first_on_windows_drive(Path::new("disk/linked.jsonl")));
    }

    #[cfg(unix)]
    #[test]
    fn a_checked_directory_says_nothing_about_its_file_symlinks() {
        let fixture = ccusage_test_support::Fixture::new();
        let native = fixture.write_file("logs/native.jsonl", "");
        let linked = native.with_file_name("linked.jsonl");
        std::os::unix::fs::symlink(&native, &linked).unwrap();
        let mut probe = DriveProbe::with_detector(Some(|path| path.ends_with("linked.jsonl")));

        assert!(!probe.first_on_windows_drive(&native));
        assert!(probe.first_on_windows_drive(&linked));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_symlink_does_not_answer_for_its_directory() {
        let fixture = ccusage_test_support::Fixture::new();
        let native = fixture.write_file("logs/native.jsonl", "");
        let linked = native.with_file_name("linked.jsonl");
        std::os::unix::fs::symlink(&native, &linked).unwrap();
        let mut probe = DriveProbe::with_detector(Some(|path| path.ends_with("native.jsonl")));

        assert!(!probe.first_on_windows_drive(&linked));
        assert!(probe.first_on_windows_drive(&native));
    }

    #[test]
    fn reports_only_the_first_directory_on_a_windows_drive() {
        let mut probe = DriveProbe::with_detector(Some(|dir| dir.starts_with("drive")));

        let found = ["disk/a", "disk/b", "drive/c", "drive/d"]
            .map(|file| probe.first_on_windows_drive(Path::new(file)));

        assert_eq!(found, [false, false, true, false]);
        assert!(!probe.is_possible());
    }
}
