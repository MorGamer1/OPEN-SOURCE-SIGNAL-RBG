use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use lumen_daemon::app::{Daemon, StartOptions};
use lumen_daemon::config::{default_config_path, BackendConfig, Config};
use lumen_daemon::persist::Persist;
use lumen_daemon::probe::ProbeOptions;

/// OpenLumen: an open-source RGB lighting engine with a web UI.
#[derive(Parser)]
#[command(name = "openlumen", version)]
struct Args {
    /// Settings file (default: <your config folder>/openlumen/config.json)
    #[arg(long)]
    config: Option<PathBuf>,
    /// Address to listen on as IP:PORT (default 127.0.0.1:7878). Anything other than a
    /// loopback address exposes the API to your network; there is no login.
    #[arg(long)]
    listen: Option<String>,
    /// Folder with the built web UI (default: looked up next to the program, then web/dist)
    #[arg(long)]
    web_dir: Option<PathBuf>,
    /// Also run a set of virtual demo devices (not saved)
    #[arg(long)]
    sim: bool,
    /// Do not write the settings file
    #[arg(long)]
    no_save: bool,
    /// When OpenLumen stops, leave the lights as they are instead of putting each device back in
    /// the mode it was in before
    #[arg(long)]
    keep_lights: bool,
    /// Check what an OpenRGB server lists, print a report and exit. Nothing is sent to any
    /// device. Without a value it looks at 127.0.0.1:6742.
    #[arg(long, value_name = "HOST:PORT", num_args = 0..=1, default_missing_value = lumen_daemon::probe::DEFAULT_ADDRESS)]
    probe: Option<String>,
    /// Where --probe saves its full report (default: openlumen-probe.json in this folder)
    #[arg(long, value_name = "FILE", requires = "probe")]
    probe_out: Option<PathBuf>,
    /// Let --probe also save each device's raw bytes (they may contain serial numbers)
    #[arg(long, requires = "probe")]
    probe_raw: bool,
    /// More logging (-v debug, -vv trace)
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
}

fn find_web_dir(explicit: Option<PathBuf>) -> Option<PathBuf> {
    let has_index = |dir: &PathBuf| dir.join("index.html").is_file();
    if let Some(dir) = explicit {
        if !has_index(&dir) {
            tracing::warn!("{} has no index.html; serving the API only", dir.display());
            return None;
        }
        return Some(dir);
    }
    let mut candidates = Vec::new();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        candidates.push(exe_dir.join("web"));
        candidates.push(exe_dir.join("../../web/dist")); // target/release/openlumen inside the repository
    }
    candidates.push(PathBuf::from("web/dist"));
    candidates.into_iter().find(has_index)
}

async fn wait_for_stop() {
    #[cfg(windows)]
    {
        // Closing the console window, logging off and shutting down are not Ctrl+C: ask for them too,
        // so the lights are put back in those cases as well.
        use tokio::signal::windows;
        match (windows::ctrl_break(), windows::ctrl_close(), windows::ctrl_shutdown(), windows::ctrl_logoff()) {
            (Ok(mut brk), Ok(mut close), Ok(mut shutdown), Ok(mut logoff)) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = brk.recv() => {}
                    _ = close.recv() => {}
                    _ = shutdown.recv() => {}
                    _ = logoff.recv() => {}
                }
                return;
            }
            _ => tracing::warn!("cannot listen for the window being closed; only Ctrl+C is handled"),
        }
    }
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
                return;
            }
            Err(e) => tracing::warn!("cannot listen for SIGTERM: {e}"),
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    let level = match args.verbose {
        0 => "info",
        1 => "info,lumen_daemon=debug,lumen_openrgb=debug",
        _ => "debug,lumen_daemon=trace,lumen_openrgb=trace",
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).init();

    if let Some(address) = args.probe {
        let options = ProbeOptions {
            address,
            out: args.probe_out.unwrap_or_else(|| PathBuf::from(lumen_daemon::probe::DEFAULT_REPORT_FILE)),
            raw: args.probe_raw,
        };
        let readable = lumen_daemon::probe::run(options).await?;
        std::process::exit(if readable { 0 } else { 1 });
    }

    let config_path = args.config.unwrap_or_else(default_config_path);
    let mut config = Config::load(&config_path).context("loading settings")?;
    if let Some(listen) = args.listen {
        config.listen = listen;
    }
    let persist = Persist::new((!args.no_save).then(|| config_path.clone()), config);

    let web_dir = find_web_dir(args.web_dir);
    let extra_backends = if args.sim { vec![BackendConfig::Sim { id: "sim".into() }] } else { Vec::new() };
    let daemon = Daemon::start(persist, StartOptions { web_dir: web_dir.clone(), extra_backends, keep_lights: args.keep_lights }).await?;

    tracing::info!("OpenLumen {} is running", env!("CARGO_PKG_VERSION"));
    tracing::info!("  open http://{} in your browser", daemon.addr);
    match &web_dir {
        Some(dir) => tracing::info!("  web UI from {}", dir.display()),
        None => tracing::warn!("  web UI not found: build it with `npm run build` in web/ (the API works without it)"),
    }
    if args.no_save {
        tracing::info!("  settings are not saved (--no-save)");
    } else {
        tracing::info!("  settings in {}", config_path.display());
    }

    wait_for_stop().await;
    tracing::info!("shutting down");
    daemon.shutdown().await;
    Ok(())
}
