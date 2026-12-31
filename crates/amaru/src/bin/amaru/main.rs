// Copyright 2024 PRAGMA
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::{process::ExitCode, time::Duration};

use amaru::{
    exit::install_termination_signals,
    lifecycle::{RUNTIME_SHUTDOWN_TIMEOUT, set_signal_stderr_enabled},
    observability::{Color, ObservabilityHints},
    panic::panic_handler,
    version,
};
use amaru_node::telemetry::{LocalTelemetry, TelemetryGuard, TelemetryHandle};
use amaru_observability::{Level, error, event_enabled};
use amaru_tui as tui;
use anyhow::{Context, anyhow};

mod cli;
mod cmd;
mod pid;

#[cfg(not(target_family = "windows"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() -> ExitCode {
    panic_handler();

    match try_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if event_enabled!(amaru_observability::amaru::cli::ERROR::TARGET, Level::ERROR) {
                error!(
                    cli::ERROR,
                    description = format!("{err:#}"),
                    cause = @err.source().as_ref().map(|e| tracing::field::display(e.to_string())),
                );
            } else {
                eprintln!("error: {err:#}");
            }
            ExitCode::FAILURE
        }
    }
}

fn try_main() -> anyhow::Result<()> {
    let cli = cli::parse(version::display_version())?;
    if cli.command.show_alternative_help()? {
        return Ok(());
    }

    if cli.rocksdb_stats {
        amaru_stores::rocksdb::enable_statistics();
    }

    let signals = install_termination_signals().context("failed to install signal handlers")?;

    let color_enabled = Color::is_enabled(cli.color);
    let report_setup_logs = cli.command.log_options().is_some();
    let cli::LogOptions { log_json: with_json_traces, log_export, log_otlp } = cli.log_options();
    let (with_open_telemetry, open_telemetry_signals) =
        log_otlp.unwrap_or(cli::OpenTelemetryConfig::Disabled).into_parts();
    let skip_logging = cli.command.skip_logging();
    let tui_settings = cli.command.tui_settings();
    // Capture observability hints before the command is consumed into a Runnable.
    let listen_address = cli.command.listen_address().map(str::to_owned);

    // Resolve the subcommand into a Runnable so we know which Tokio runtime to build.
    // Work is not started yet: the future is only created inside `run_on` after observability
    // is set up on that same runtime.
    let runnable = cli.command.into_runnable(color_enabled);
    let rt = runnable.build_runtime().context("failed to build Tokio runtime")?;

    let with_tui = if !skip_logging
        && let Some(settings) = tui_settings.filter(|settings| tui::should_enable(settings.no_tui, with_json_traces))
    {
        let (_, config, startup) = settings.into_parts();
        set_signal_stderr_enabled(false);
        Some(tui::Session::spawn(config, startup, signals.shared_count())?)
    } else {
        set_signal_stderr_enabled(true);
        None
    };

    let TelemetryHandle { meter, teardown } = if skip_logging {
        TelemetryHandle::default()
    } else {
        // OpenTelemetry batch exporters require a current Tokio runtime.
        let _enter = rt.enter();
        let local = with_tui.as_ref().map(|tui| LocalTelemetry {
            metrics_observer: Some(tui.metrics_observer()),
            capture_layer: Some(tui.tracing_layer()),
        });
        let handle = amaru::observability::try_setup_observability_reporting(
            with_open_telemetry,
            open_telemetry_signals,
            with_json_traces,
            local,
            color_enabled,
            &ListenAddressHint(listen_address.as_deref()),
            &log_export,
            report_setup_logs,
        )
        .context("failed to configure observability")?;
        // Record precise binary identity in operator logs as soon as tracing is live.
        if report_setup_logs {
            version::log_build_version();
        }
        handle
    };

    let result = runnable.run_on(&rt, &signals, meter);

    // Keep the runtime alive while OTEL providers flush (their batch tasks were spawned on it).
    if let Err(err) = run_teardown_with_timeout(teardown, Duration::from_secs(10)) {
        eprintln!("amaru: failed to teardown tracing: {err}");
    }

    if let Some(tui) = with_tui {
        if let Err(err) = tui.shutdown() {
            eprintln!("amaru: failed to shutdown terminal dashboard cleanly: {err}");
        }

        if let Err(ref err) = result {
            eprintln!("amaru: {err:#}");
        }
    }

    rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);

    result
}

/// Thin adapter so we can pass a captured listen address after the clap command is consumed.
struct ListenAddressHint<'a>(Option<&'a str>);

impl ObservabilityHints for ListenAddressHint<'_> {
    fn listen_address(&self) -> Option<&str> {
        self.0
    }
}

fn run_teardown_with_timeout(teardown: TelemetryGuard, timeout: Duration) -> anyhow::Result<()> {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("amaru-otel-teardown".into())
        .spawn(move || {
            let result = teardown.shutdown();
            let _ = done_tx.send(result);
        })
        .context("failed to spawn observability teardown thread")?;

    match done_rx.recv_timeout(timeout) {
        Ok(result) => {
            let _ = handle.join();
            result
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            eprintln!("amaru: observability teardown timed out after {timeout:?}; continuing exit");
            Ok(())
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => match handle.join() {
            Ok(()) => Err(anyhow!("observability teardown ended without a result"))?,
            Err(_) => Err(anyhow!("observability teardown thread panicked"))?,
        },
    }
}
