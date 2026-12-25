use ccusage_core::cli::environment::Environment;

use super::{Device, is_network_share, latency_bound_readers, remote_devices_in};

#[test]
fn unc_shares_are_network_paths() {
    for path in [
        r"\\wsl.localhost\Ubuntu\home\me\.claude",
        r"\\wsl.localhost\Ubuntu-24.04\home\runner\.claude\projects",
        r"\\wsl$\Ubuntu\home\me\.claude",
        r"\\WSL.LOCALHOST\Ubuntu",
        "//wsl.localhost/Ubuntu/home/me",
        r"\\?\UNC\wsl.localhost\Ubuntu\home\me\.claude",
        r"\\?\unc\wsl$\Ubuntu\home",
        r"\\.\UNC\wsl.localhost\Ubuntu",
        r"\\fileserver\team\.codex",
    ] {
        assert!(is_network_share(path.as_bytes()), "{path}");
    }
}

#[test]
fn local_and_device_paths_are_not_network_paths() {
    for path in [
        r"C:\Users\me\.claude",
        "/home/me/.claude",
        r"\Users\me",
        r"\\?\C:\Users\me\.claude",
        r"\\.\C:\Users",
        r"\\?\Volume{0b1c2d3e-0000-0000-0000-000000000000}\Users",
        r"\\wsl.localhost",
        r"\\wsl.localhost\",
        r"\\?\UNC\",
        r"\\?\UNC\server",
        "",
    ] {
        assert!(!is_network_share(path.as_bytes()), "{path}");
    }
}

const WSL2_MOUNTINFO: &str = r"64 1 8:48 / / rw,relatime - ext4 /dev/sdd rw,discard,errors=remount-ro,data=ordered
65 64 0:57 /init /init ro,relatime - 9p tools ro,dirsync,aname=tools;fmask=022,loose,access=client,trans=fd,rfd=6,wfd=6
73 64 0:5 / /dev rw,nosuid,relatime - devtmpfs none rw,size=8122480k,nr_inodes=2030620,mode=755
83 64 0:66 / /usr/lib/wsl/drivers ro,nosuid,nodev,noatime - 9p none ro,dirsync,aname=drivers;fmask=222;dmask=222,mmap,access=client,msize=65536,trans=fd,rfd=7,wfd=7
91 64 0:71 / /mnt/wslg rw,relatime shared:1 - tmpfs none rw
98 64 0:78 / /mnt/c rw,noatime - 9p C:\134 rw,dirsync,aname=drvfs;path=C:\;uid=1000;gid=1000;symlinkroot=/mnt/,mmap,access=client,msize=65536,trans=fd,rfd=5,wfd=5
99 64 0:79 / /mnt/d rw,noatime - 9p D:\134 rw,dirsync,aname=drvfs;path=D:\;uid=1001;gid=1001;symlinkroot=/mnt/,mmap,access=client,msize=65536,trans=fd,rfd=5,wfd=5
101 64 0:81 / /mnt/f rw,noatime - drvfs F:\134 rw,noatime,uid=1000,gid=1000,case=off
100 64 0:80 / /mnt/e rw,relatime - virtiofs drvfsa rw
";

#[test]
fn wsl2_drive_mounts_are_remote_but_wsl1_drvfs_is_not() {
    let devices = remote_devices_in(WSL2_MOUNTINFO);
    assert_eq!(
        devices,
        [(0, 57), (0, 66), (0, 78), (0, 79), (0, 80)].map(|(major, minor)| Device { major, minor })
    );
}

#[test]
fn network_and_fuse_mounts_are_remote_but_local_ones_are_not() {
    let mountinfo = "\
30 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
31 30 0:26 / /proc rw,nosuid,nodev,noexec,relatime shared:5 - proc proc rw
40 30 0:40 / /srv/nfs rw,relatime shared:20 master:3 - nfs4 host:/export rw,vers=4.2
41 30 0:41 / /srv/old rw,relatime - nfs host:/old rw
42 30 0:42 / /srv/smb rw,relatime - cifs //host/share rw
43 30 0:43 / /srv/smb3 rw,relatime - smb3 //host/share3 rw
44 30 0:44 / /home/me/remote rw,nosuid,nodev,relatime - fuse.sshfs me@host: rw
45 30 0:45 / /run/user/1000/doc rw,nosuid,nodev,relatime - fuse.portal portal rw
46 30 0:46 / /home/me/.local/share/x rw,relatime - fuseblk /dev/sdb1 rw
47 30 0:47 / /tmp rw,nosuid,nodev - tmpfs tmpfs rw
48 30 0:48 / /var/lib/docker/overlay2/x/merged rw,relatime - overlay overlay rw
";
    let devices = remote_devices_in(mountinfo)
        .into_iter()
        .map(|device| device.minor)
        .collect::<Vec<_>>();
    assert_eq!(devices, [40, 41, 42, 43, 44, 45]);
}

#[test]
fn malformed_mountinfo_lines_are_skipped() {
    let mountinfo = "\n\
garbage\n\
1 0 x:y / /mnt/x rw - 9p x rw\n\
1 0 0:9 / /mnt/y rw 9p y rw\n\
1 0 0:10 / /mnt/z rw - 9p z rw";
    assert_eq!(
        remote_devices_in(mountinfo),
        [Device {
            major: 0,
            minor: 10
        }]
    );
}

#[test]
fn raw_device_numbers_split_like_glibc() {
    assert_eq!(
        Device::from_raw(0x0000_0000_0000_0034),
        Device {
            major: 0,
            minor: 52
        }
    );
    assert_eq!(
        Device::from_raw(0x0000_0000_0000_0830),
        Device {
            major: 8,
            minor: 48
        }
    );
    assert_eq!(
        Device::from_raw(0x0000_0000_0011_0302),
        Device {
            major: 259,
            minor: 258
        }
    );
}

#[test]
fn readers_default_to_at_least_thirty_two_unless_overridden() {
    Environment::with_vars([("CCUSAGE_IO_THREADS", None)]).run(|| {
        assert_eq!(latency_bound_readers(4), 32);
        assert_eq!(latency_bound_readers(48), 48);
    });
    Environment::with_var("CCUSAGE_IO_THREADS", " 64 ").run(|| {
        assert_eq!(latency_bound_readers(4), 64);
    });
    for invalid in ["0", "-1", "many", ""] {
        Environment::with_var("CCUSAGE_IO_THREADS", invalid).run(|| {
            assert_eq!(latency_bound_readers(4), 32, "{invalid}");
        });
    }
}
