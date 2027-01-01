mod policy;

#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use ccusage_adapter_common::{Device, windows_drives};

#[cfg(target_os = "linux")]
pub(super) fn report_site(
    single_thread: bool,
    threshold: Option<ccusage_core::PruneBefore>,
    roots: &[PathBuf],
    mountinfo: &Path,
) -> super::ProbeSite {
    let filtered = threshold.is_some();
    let (roots, drives) = if single_thread || !filtered {
        (Vec::new(), Vec::new())
    } else {
        devices(roots, mountinfo)
    };
    if policy::use_readers(single_thread, filtered, &roots, &drives) {
        super::ProbeSite::Readers
    } else {
        super::ProbeSite::Walker
    }
}

#[cfg(target_os = "linux")]
fn devices(roots: &[PathBuf], mountinfo: &Path) -> (Vec<Option<Device>>, Vec<Device>) {
    use std::os::unix::fs::MetadataExt;

    use ccusage_core::{cli::environment::Environment, profiler::metadata};

    if roots.is_empty()
        || Environment::current()
            .var_os("WSL_DISTRO_NAME")
            .is_none_or(|value| value.is_empty())
    {
        return Default::default();
    }
    let Ok(file) = std::fs::File::open(mountinfo) else {
        return Default::default();
    };
    let mounts = windows_drives(file);
    if mounts.is_empty() {
        return Default::default();
    }
    let roots = roots
        .iter()
        .map(|path| {
            let dev = metadata(path).ok()?.dev();
            Some((rustix::fs::major(dev), rustix::fs::minor(dev)))
        })
        .collect();
    (roots, mounts)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_date_filtered_parallel_scans_wholly_on_windows_drives_use_readers() {
        let c = (0, 52);
        let d = (0, 263);
        let native = (8, 2);
        let choose = |serial, filtered, roots: &[Option<(u32, u32)>]| {
            super::policy::use_readers(serial, filtered, roots, &[c, d])
        };
        assert!(choose(false, true, &[Some(c), Some(d)]));
        for roots in [
            &[][..],
            &[None],
            &[Some(native)],
            &[Some(c), Some(native)],
            &[Some(c), None],
        ] {
            assert!(!choose(false, true, roots));
        }
        assert!(!choose(true, true, &[Some(c)]));
        assert!(!choose(false, false, &[Some(c)]));
        assert!(!super::policy::use_readers(false, true, &[Some(c)], &[]));
    }
}
