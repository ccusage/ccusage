use ccusage_core::bounded::read_bounded_bytes;

const MAX_MOUNTINFO_BYTES: u64 = 1024 * 1024;

/// Major and minor numbers of a mounted filesystem.
pub type Device = (u32, u32);

/// Lists the Windows drives in a WSL2 mount table.
pub fn windows_drives(input: impl std::io::Read) -> Vec<Device> {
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
    use super::{MAX_MOUNTINFO_BYTES, windows_drives};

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
        assert_eq!(windows_drives(mounts.as_bytes()), [(0, 52), (0, 263)]);
    }

    #[test]
    fn does_not_trust_a_partial_mount_table() {
        let mut input = b"50 3 0:52 / /mnt/c rw - 9p C:\\ rw,aname=drvfs\n".to_vec();
        input.resize(MAX_MOUNTINFO_BYTES as usize + 1, b' ');
        assert!(windows_drives(&input[..]).is_empty());
        assert!(windows_drives(std::io::empty()).is_empty());
    }
}
