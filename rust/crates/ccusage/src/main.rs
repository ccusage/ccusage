mod adapter;
#[cfg(feature = "allocation-profile")]
mod allocation_profile;
mod cli;
mod http;
mod telemetry;

use std::process::ExitCode;

use ccusage_cli::Command;
use ccusage_core::{Result, pricing};

#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "musl")))]
#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

// NOTE(2026-12-03): All-features enables both experiments; allocation-profile still selects System.
#[cfg(all(
    target_os = "windows",
    feature = "windows-mimalloc-profile",
    feature = "allocation-profile"
))]
const _: Option<mimalloc::MiMalloc> = None;

#[cfg(all(
    target_os = "windows",
    feature = "windows-mimalloc-profile",
    not(feature = "allocation-profile")
))]
#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(all(feature = "allocation-profile", target_os = "windows"))]
#[global_allocator]
static GLOBAL_ALLOCATOR: &stats_alloc::StatsAlloc<std::alloc::System> =
    &stats_alloc::INSTRUMENTED_SYSTEM;

fn install_embedded_snapshots() {
    pricing::set_embedded_snapshots(pricing::EmbeddedSnapshots {
        litellm_sources: ccusage_pricing_snapshots::LITELLM_SOURCES,
        models_dev_catalog_rules: ccusage_pricing_snapshots::MODELS_DEV_CATALOG_RULES,
        pricing_table: ccusage_pricing_snapshots::PRICING_TABLE,
        models_dev_table: ccusage_pricing_snapshots::MODELS_DEV_TABLE,
    });
}

fn main() -> Result<ExitCode> {
    if telemetry::run_sender() {
        return Ok(ExitCode::SUCCESS);
    }
    install_embedded_snapshots();
    pricing::set_json_fetcher(http::fetch_json);
    let command = match cli::parse() {
        Ok(Some(command)) => command,
        Ok(None) => return Ok(ExitCode::SUCCESS),
        Err(status) => return Ok(status),
    };
    telemetry::start(Some(&command));
    #[cfg(feature = "allocation-profile")]
    let allocation_start = allocation_profile::snapshot();
    let result = match command {
        Command::All(args) => adapter::all::run(args),
        Command::Claude { report, project } => {
            adapter::claude::run_report(report, project.as_deref())
        }
        Command::Statusline(args) => adapter::claude::run_statusline(args),
        Command::Agent(agent, args) => adapter::all::runner(agent, args),
        Command::Telemetry(action) => telemetry::run(action),
    };
    #[cfg(feature = "allocation-profile")]
    allocation_profile::write_delta(allocation_start);
    result?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    #[test]
    fn compiled_version_matches_release_package() {
        let package =
            serde_json::from_str::<serde_json::Value>(include_str!("../../../../package.json"))
                .unwrap();

        assert_eq!(
            env!("CCUSAGE_VERSION"),
            package["version"].as_str().unwrap()
        );
    }
}
