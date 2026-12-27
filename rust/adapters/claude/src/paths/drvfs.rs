mod policy;

use ccusage_core::bounded::read_bounded_bytes;
use policy::Device;

const MAX_MOUNTINFO_BYTES: u64 = 1024 * 1024;

#[cfg(target_os = "linux")]
pub(super) fn report_site(
    single_thread: bool,
    filtered: bool,
    roots: &[std::path::PathBuf],
) -> super::ProbeSite {
    let (roots, drives) = if single_thread || !filtered {
        (Vec::new(), Vec::new())
    } else {
        devices(roots)
    };
    if policy::use_readers(single_thread, filtered, &roots, &drives) {
        super::ProbeSite::Readers
    } else {
        super::ProbeSite::Walker
    }
}

#[cfg(target_os = "linux")]
fn devices(roots: &[std::path::PathBuf]) -> (Vec<Option<Device>>, Vec<Device>) {
    use ccusage_core::cli::environment::Environment;

    if roots.is_empty()
        || Environment::current()
            .var_os("WSL_DISTRO_NAME")
            .is_none_or(|value| value.is_empty())
    {
        return Default::default();
    }
    let Ok(file) = std::fs::File::open("/proc/self/mountinfo") else {
        return Default::default();
    };
    match_projects(roots, file)
}

#[cfg(target_os = "linux")]
fn match_projects(
    roots: &[std::path::PathBuf],
    file: impl std::io::Read,
) -> (Vec<Option<Device>>, Vec<Device>) {
    use std::os::unix::fs::MetadataExt;

    use ccusage_core::profiler::metadata;

    let mounts = drives(file);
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

fn drives(input: impl std::io::Read) -> Vec<Device> {
    let Ok(Some(table)) = read_bounded_bytes(input, MAX_MOUNTINFO_BYTES) else {
        return Vec::new();
    };
    table
        .split(|&byte| byte == b'\n')
        .filter_map(|line| windows_drive(std::str::from_utf8(line).ok()?))
        .collect()
}

// NOTE(2026-12-27, #2813): WSL2 exposes Windows drives as 9p with aname=drvfs. WSL1 uses drvfs directly, and an unrelated 9p share can also live under /mnt.
fn windows_drive(line: &str) -> Option<Device> {
    let (mount, filesystem) = line.split_once(" - ")?;
    let mut fields = filesystem.split_ascii_whitespace();
    if fields.next()? != "9p" {
        return None;
    }
    let options = fields.nth(1)?;
    if !options
        .split(',')
        .any(|option| option.split(';').next() == Some("aname=drvfs"))
    {
        return None;
    }
    let (major, minor) = mount.split_ascii_whitespace().nth(2)?.split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::{MAX_MOUNTINFO_BYTES, drives};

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

    #[cfg(target_os = "linux")]
    #[test]
    fn resolves_a_linked_projects_directory_and_keeps_unknown_roots() {
        use std::{
            fs,
            os::unix::fs::{MetadataExt, symlink},
        };

        let fixture = ccusage_test_support::Fixture::new();
        let link = fixture.root().join("projects");
        let target = fixture.root().join("drive");
        fs::create_dir(&target).unwrap();
        symlink(&target, &link).unwrap();
        let dev = fs::metadata(&target).unwrap().dev();
        let (major, minor) = (rustix::fs::major(dev), rustix::fs::minor(dev));
        let table = format!("50 3 {major}:{minor} / /custom rw - 9p D: rw,aname=drvfs\n");
        let missing = fixture.root().join("missing");
        let (roots, drives) = super::match_projects(&[link, missing], table.as_bytes());
        assert_eq!(roots, [Some((major, minor)), None]);
        assert!(super::policy::use_readers(
            false,
            true,
            &roots[..1],
            &drives
        ));
        assert!(!super::policy::use_readers(false, true, &roots, &drives));
    }

    #[test]
    fn uses_only_the_drvfs_aname_on_a_9p_mount() {
        let mounts = concat!(
            "50 3 0:52 / /mnt/c rw shared:1 - 9p C:\\ rw,noatime,aname=drvfs;path=C:\\;uid=0,trans=fd\n",
            "51 3 0:263 / /custom rw - 9p D:\\ rw,aname=drvfs,trans=fd\n",
            "52 3 8:2 / / rw - ext4 /dev/sda2 rw\n",
            "53 3 0:11 / /mnt/e rw - drvfs E:\\ rw,aname=drvfs\n",
            "54 3 0:12 / /mnt/f rw - 9p F:\\ rw,aname=drvfs-other\n",
            "55 3 0:13 / /mnt/g rw - 9p aname=drvfs rw,aname=data\n",
            "56 3 0:14 / /mnt/h rw - 9p H:\\ rw,other=aname=drvfs\n",
            "57 3 invalid / /mnt/i rw - 9p I:\\ rw,aname=drvfs\n",
            "58 3 0:15 / /mnt/j rw - nfs J:\\ rw,aname=drvfs\n",
        );
        assert_eq!(drives(mounts.as_bytes()), [(0, 52), (0, 263)]);
    }

    #[test]
    fn does_not_trust_a_partial_mount_table() {
        let mut input = b"50 3 0:52 / /mnt/c rw - 9p C:\\ rw,aname=drvfs\n".to_vec();
        input.resize(MAX_MOUNTINFO_BYTES as usize + 1, b' ');
        assert!(drives(&input[..]).is_empty());
        assert!(drives(std::io::empty()).is_empty());
    }
}
