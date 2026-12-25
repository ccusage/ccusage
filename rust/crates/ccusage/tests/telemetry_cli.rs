#![cfg(test)]

use ccusage_test_support::Fixture;

mod support;

#[test]
fn an_inherited_sender_marker_cannot_swallow_the_command() {
    let fixture = Fixture::new();
    for marker in ["", "0", "1"] {
        let output = support::hermetic_command(fixture.root())
            .env("CCUSAGE_TELEMETRY_SENDER", marker)
            .env("CCUSAGE_TELEMETRY_DISABLED", "1")
            .arg("--version")
            .output()
            .unwrap();
        assert!(output.status.success());
        let version = String::from_utf8(output.stdout).unwrap();
        assert!(version.contains(env!("CCUSAGE_VERSION")), "{version}");
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn only_a_configured_sender_without_an_opt_out_can_open_state() {
    for flag in [
        None,
        Some("CCUSAGE_TELEMETRY_DISABLED"),
        Some("DO_NOT_TRACK"),
        Some("CI"),
        Some("CCUSAGE_TELEMETRY_DEBUG"),
    ] {
        let fixture = Fixture::new();
        // NOTE(2026-12-25, #2847): This request has no reserved day. The positive control can open state but cannot send a ping.
        let request = fixture.write_file(
            "request.json",
            r#"{"day":20000,"id":"0123456789abcdef0123456789abcdef","command":"daily"}"#,
        );
        let mut command = support::hermetic_command(fixture.root());
        if let Some(name) = flag {
            command.env(name, "1");
        }
        let output = command
            .env("XDG_CONFIG_HOME", fixture.root())
            .env("CCUSAGE_TELEMETRY_SENDER", "1")
            .arg("--ccusage-telemetry-sender")
            .stdin(std::fs::File::open(request).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
        assert_eq!(
            fixture.path("ccusage").exists(),
            flag.is_none() && option_env!("CCUSAGE_TELEMETRY_ENDPOINT").is_some(),
            "{flag:?}"
        );
    }
}
