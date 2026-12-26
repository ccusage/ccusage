use crate::environment::Environment;
use jiff::tz::TimeZone;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::Path;

pub(crate) fn local() -> Option<TimeZone> {
    if let Some(tz) = Environment::current().var_os("TZ") {
        return match tz.to_str()? {
            "" | "UTC" => Some(TimeZone::UTC),
            name => location(name),
        };
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        system_zone(Path::new("/etc/localtime"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn system_zone(path: &Path) -> Option<TimeZone> {
    let target = std::fs::read_link(path).ok()?;
    let name = system_location(target.to_str()?)?;
    read_zone(name, path)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn system_location(target: &str) -> Option<&str> {
    target
        .strip_prefix("/usr/share/zoneinfo/")
        .or_else(|| target.strip_prefix("../usr/share/zoneinfo/"))
}

// NOTE(2026-12-26): Jiff 1.1.1 indexes zoneinfo on first lookup. Reading one TZif file avoids a directory walk on every statusline cache hit.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn location(name: &str) -> Option<TimeZone> {
    read_zone(name, &Path::new("/usr/share/zoneinfo").join(name))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn read_zone(name: &str, path: &Path) -> Option<TimeZone> {
    if !is_location(name) || Environment::current().var_os("TZDIR").is_some() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    TimeZone::tzif(name, &bytes).ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn location(_: &str) -> Option<TimeZone> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_location(name: &str) -> bool {
    let Some((area, location)) = name.split_once('/') else {
        return false;
    };
    !area.is_empty()
        && area.bytes().all(|b| b.is_ascii_alphabetic())
        && !matches!(area, "posix" | "right")
        && !name.contains("zoneinfo/")
        && name != "Etc/Unknown"
        && location.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
        })
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn relative_localtime_links_follow_the_directory_containing_the_link() {
        use std::os::unix::fs::symlink;

        let fixture = ccusage_test_support::Fixture::new();
        let etc = fixture.create_dir_all("private/etc");
        symlink(&etc, fixture.path("etc")).unwrap();
        let zones = fixture.create_dir_all("private/usr/share/zoneinfo/Etc");
        let mut utc = b"TZif".to_vec();
        utc.resize(36, 0);
        utc.extend_from_slice(&1_u32.to_be_bytes());
        utc.extend_from_slice(&4_u32.to_be_bytes());
        utc.extend_from_slice(b"\0\0\0\0\0\0UTC\0");
        std::fs::write(zones.join("GMT+9"), utc).unwrap();
        let file = fixture.path("etc/localtime");
        symlink("../usr/share/zoneinfo/Etc/GMT+9", &file).unwrap();

        let zone = Environment::with_vars([("TZDIR", None)])
            .run(|| system_zone(&file))
            .unwrap();
        assert_eq!(
            zone.to_offset(jiff::Timestamp::UNIX_EPOCH),
            jiff::tz::Offset::UTC
        );
        assert!(
            Environment::with_var("TZDIR", &zones)
                .run(|| system_zone(&file))
                .is_none()
        );
    }

    #[test]
    fn only_localtime_links_into_the_default_database_use_the_shortcut() {
        for target in [
            "/usr/share/zoneinfo/Europe/London",
            "../usr/share/zoneinfo/Europe/London",
        ] {
            assert_eq!(system_location(target), Some("Europe/London"));
        }
        for target in [
            "/var/db/timezone/zoneinfo/Europe/London",
            "/nix/store/tzdata/share/zoneinfo/Europe/London",
            "../custom/zoneinfo/Europe/London",
            "usr/share/zoneinfo/Europe/London",
            "/tmp/notzoneinfo/Europe/London",
        ] {
            assert_eq!(system_location(target), None, "{target}");
        }
    }

    #[test]
    fn only_zone_locations_can_select_a_file() {
        for name in [
            "Europe/London",
            "America/Argentina/Buenos_Aires",
            "Etc/GMT+5",
        ] {
            assert!(is_location(name), "{name}");
        }
        for name in [
            "",
            "Europe/",
            "/etc/localtime",
            "Europe//London",
            "America/../UTC",
            "posix/Europe/London",
            "right/UTC",
            "zoneinfo/Europe/London",
            "Etc/Unknown",
            ":Europe/London",
            "EST5EDT,M3.2.0/2,M11.1.0/2",
        ] {
            assert!(!is_location(name), "{name}");
        }
    }
}
