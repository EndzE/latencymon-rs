#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use anyhow::Result;
use latencymon_core::{AppConfig, PortablePaths};
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        latencymon_etw::stop_stale_session();
        prev_hook(info);
    }));

    let paths = PortablePaths::discover()?;

    // Write diagnostic logs to portable `./data/logs/latencymon-rs.log` only when RUST_LOG is set
    // (keeps `./data/logs/` lazy and avoids spawning any console window).
    if let Ok(env_log) = std::env::var("RUST_LOG") {
        if !env_log.trim().is_empty() {
            if let Ok(logs_dir) = paths.ensure_logs_dir() {
                if let Ok(file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(logs_dir.join("latencymon-rs.log"))
                {
                    let filter = EnvFilter::new(env_log);
                    let _ = tracing_subscriber::fmt()
                        .with_env_filter(filter)
                        .with_ansi(false)
                        .with_writer(std::sync::Mutex::new(file))
                        .try_init();
                }
            }
        }
    }

    let config = AppConfig::load_or_default(&paths).unwrap_or_else(|err| {
        tracing::warn!("Failed to load portable config, falling back to defaults: {err}");
        AppConfig::default()
    });

    tracing::info!(
        "Launching LatencyMon-RS (portable data dir: {}, theme: {:?})",
        paths.data_dir().display(),
        config.appearance.theme
    );

    latencymon_ui::run_app(paths, config);
    Ok(())
}
