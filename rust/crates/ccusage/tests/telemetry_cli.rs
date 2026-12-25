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
fn a_disabled_sender_ignores_input_without_creating_state() {
    let fixture = Fixture::new();
    for flag in [
        "CCUSAGE_TELEMETRY_DISABLED",
        "DO_NOT_TRACK",
        "CI",
        "CCUSAGE_TELEMETRY_DEBUG",
    ] {
        let output = support::hermetic_command(fixture.root())
            .env("XDG_CONFIG_HOME", fixture.root())
            .env("CCUSAGE_TELEMETRY_SENDER", "1")
            .env(flag, "1")
            .arg("--ccusage-telemetry-sender")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
        assert!(!fixture.path("ccusage").exists());
    }
}
