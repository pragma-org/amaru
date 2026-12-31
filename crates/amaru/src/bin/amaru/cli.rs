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

use std::{env, str::FromStr};

use amaru::{
    lifecycle::Runnable,
    observability::{Color, ObservabilityHints},
};
use amaru_kernel::GlobalParameters;
use amaru_node::telemetry::{OtelSignal, OtelSignals, TraceOutputSpec};
use amaru_tui as tui;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

use crate::cmd;

/// Environment names changed with their corresponding command-line options.
///
/// Values in the left column remain accepted until operators have migrated their deployment
/// configuration. A canonical variable explicitly set by the operator always wins.
const LEGACY_ENVIRONMENT_VARIABLES: &[(&str, &str)] = &[
    // (OLD, NEW)
    ("AMARU_CARDANO_NODE_CONFIG_DIR", amaru::env_vars::CARDANO_NODE_CONFIG),
    ("AMARU_CHAIN_DIR", amaru::env_vars::DB_CHAIN),
    ("AMARU_DIST_DIR", amaru::env_vars::DIST),
    ("AMARU_DOWNSTREAM_PEERS", amaru::env_vars::PEERS_MAX_DOWNSTREAM),
    ("AMARU_DUMP_TRACE_BUFFER", amaru::env_vars::TRACE_BUFFER_DUMP),
    ("AMARU_HEADERS_DIR", amaru::env_vars::HEADERS),
    ("AMARU_INGEST_MAXIMUM_BLOCKS", amaru::env_vars::MITHRIL_MAX_BLOCKS),
    ("AMARU_INGEST_UNTIL_SLOT", amaru::env_vars::MITHRIL_UNTIL_SLOT),
    ("AMARU_KES_SIGNING_KEY_FILE", amaru::env_vars::OPERATOR_KES),
    ("AMARU_LEDGER_DIR", amaru::env_vars::DB_LEDGER),
    ("AMARU_LISTEN_ADDRESS", amaru::env_vars::PEERS_LISTEN_ON),
    ("AMARU_LOG_OUTPUT", amaru::env_vars::LOG_EXPORT),
    ("AMARU_WITH_JSON_TRACES", amaru::env_vars::LOG_JSON),
    ("AMARU_WITH_OPEN_TELEMETRY", amaru::env_vars::LOG_OTLP),
    ("AMARU_MAX_EXTRA_LEDGER_SNAPSHOTS", amaru::env_vars::DB_LEDGER_MAX_EXTRA_SNAPSHOTS),
    ("AMARU_MIGRATE_CHAIN_DB", amaru::env_vars::DB_CHAIN_AUTOMATIC_MIGRATION),
    ("AMARU_MITHRIL_SNAPSHOTS_DIR", amaru::env_vars::MITHRIL_SNAPSHOTS),
    ("AMARU_OPERATIONAL_CERTIFICATE", amaru::env_vars::OPERATOR_CERT),
    ("AMARU_PEER_ADDRESS", amaru::env_vars::PEER),
    ("AMARU_PEER_MIX", amaru::env_vars::PEERS_MIX),
    ("AMARU_PEER_REMOVAL_COOLDOWN_SECS", amaru::env_vars::PEERS_REMOVAL_COOLDOWN),
    ("AMARU_PEER_SNAPSHOT", amaru::env_vars::PEERS_SNAPSHOT),
    ("AMARU_PID_FILE", amaru::env_vars::PID_EXPORT),
    ("AMARU_SNAPSHOTS_DIR", amaru::env_vars::SNAPSHOTS),
    ("AMARU_SUBMIT_API_ADDRESS", amaru::env_vars::SUBMIT_API_LISTEN_ON),
    ("AMARU_UPSTREAM_PEERS", amaru::env_vars::PEERS_MAX_UPSTREAM),
    ("AMARU_VRF_SIGNING_KEY_FILE", amaru::env_vars::OPERATOR_VRF),
];

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Manage and operate the Amaru node.
    #[command(subcommand)]
    Node(cmd::node::NodeCommand),

    /// Stake pool operator tools.
    #[command(subcommand)]
    Pool(cmd::pool::PoolCommand),

    /// Offline transaction tools.
    #[command(subcommand)]
    Transaction(cmd::transaction::TransactionCommand),

    /// Probe remote peers (handshake, tip, peer-share).
    #[command(subcommand)]
    Peer(cmd::peer::PeerCommand),

    /// Manage bootstrap snapshots.
    #[command(subcommand)]
    Snapshot(cmd::snapshot::SnapshotCommand),

    /// Synchronize Amaru using Mithril snapshots.
    #[cfg(feature = "mithril")]
    #[command(subcommand)]
    Mithril(cmd::mithril::MithrilCommand),

    /// Developer and debugging tools.
    #[command(subcommand, hide = true)]
    Dev(cmd::dev::DevCommand),

    #[command(name = "shell-completions", hide = true)]
    ShellCompletions(cmd::shell_completions::Args),
}

impl Command {
    /// Collapse the clap command tree into a single [`Runnable`] leaf.
    ///
    /// The returned value describes the runtime and work factory only; observability must be
    /// set up on that runtime before [`amaru::lifecycle::Runnable::run_on`] is called.
    pub(crate) fn into_runnable(self, color_enabled: bool) -> Runnable {
        match self {
            Command::Node(cmd) => cmd.into_runnable(color_enabled),
            Command::Pool(cmd) => cmd.into_runnable(),
            Command::Transaction(cmd) => cmd.into_runnable(),
            Command::Peer(cmd) => cmd.into_runnable(),
            Command::Snapshot(cmd) => cmd.into_runnable(),
            #[cfg(feature = "mithril")]
            Command::Mithril(cmd) => cmd.into_runnable(),
            Command::Dev(cmd) => cmd.into_runnable(),
            Command::ShellCompletions(args) => cmd::shell_completions::runnable(args),
        }
    }

    #[allow(clippy::wildcard_enum_match_arm)]
    pub(crate) fn show_alternative_help(&self) -> anyhow::Result<bool> {
        match self {
            Command::Node(cmd::node::NodeCommand::Run(args)) if args.help_global_parameters => {
                GlobalParameters::show_help()?;
                Ok(true)
            }
            Command::Node(cmd::node::NodeCommand::Bootstrap(args)) if args.help_global_parameters => {
                GlobalParameters::show_help()?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn skip_logging(&self) -> bool {
        matches!(
            self,
            Command::Peer(_)
                | Command::Dev(cmd::dev::DevCommand::Env(_))
                | Command::Snapshot(cmd::snapshot::SnapshotCommand::Epochs(_))
                | Command::Dev(cmd::dev::DevCommand::Traces(cmd::dev::traces::TracesCommand::Dump(_)))
                | Command::Dev(cmd::dev::DevCommand::Traces(cmd::dev::traces::TracesCommand::Schema(_)))
                | Command::ShellCompletions(_)
        )
    }

    #[allow(clippy::wildcard_enum_match_arm)]
    pub(crate) fn log_options(&self) -> Option<LogOptions> {
        match self {
            Command::Node(cmd) => cmd.log_options(),
            #[cfg(feature = "mithril")]
            Command::Mithril(cmd) => cmd.log_options(),
            _ => None,
        }
    }

    #[allow(clippy::wildcard_enum_match_arm)]
    pub(crate) fn tui_settings(&self) -> Option<tui::Settings> {
        match self {
            Command::Node(cmd::node::NodeCommand::Run(args)) => Some(args.tui_settings()),
            _ => None,
        }
    }
}

impl ObservabilityHints for Command {
    fn listen_address(&self) -> Option<&str> {
        #[allow(clippy::wildcard_enum_match_arm)]
        match self {
            Command::Node(cmd::node::NodeCommand::Run(args)) => Some(args.peers_listen_on()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum OpenTelemetryConfig {
    Disabled,
    Enabled(OtelSignals),
}

impl OpenTelemetryConfig {
    pub(crate) fn into_parts(self) -> (bool, OtelSignals) {
        match self {
            Self::Disabled => (false, OtelSignals::default()),
            Self::Enabled(signals) => (true, signals),
        }
    }
}

impl FromStr for OpenTelemetryConfig {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "true" | "t" | "yes" | "y" | "on" | "1" => Ok(Self::Enabled(OtelSignals::default())),
            "false" | "f" | "no" | "n" | "off" | "0" => Ok(Self::Disabled),
            _ => value
                .split(',')
                .map(OtelSignal::from_str)
                .collect::<Result<Vec<_>, _>>()
                .map(|signals| Self::Enabled(signals.into())),
        }
    }
}

#[derive(Debug, Clone, Default, clap::Args)]
pub(crate) struct LogOptions {
    /// Emit trace events as structured JSON instead of human-readable text.
    #[arg(long = "log-json", env = amaru::env_vars::LOG_JSON, action)]
    pub(crate) log_json: bool,

    /// Also write traces to a file. Repeat for one file per occurrence.
    ///
    /// The value is `PATH:FILTER`, split at the first colon so a filter may contain `::`.
    /// `FILTER` uses the same directives as `AMARU_LOG`. A path ending in `.ndjson` uses the
    /// same JSON format as `--log-json`, one object per line; any other path is text.
    /// The file is created or truncated.
    /// Span close lines include busy and idle time. This does not replace the terminal, the
    /// TUI, or OpenTelemetry.
    #[arg(
        long = "log-export",
        env = amaru::env_vars::LOG_EXPORT,
        action = clap::ArgAction::Append,
        value_name = "PATH:FILTER"
    )]
    pub(crate) log_export: Vec<TraceOutputSpec>,

    /// Export OpenTelemetry signals via OTLP; without a value, export all signals.
    #[arg(
        long = "log-otlp",
        env = amaru::env_vars::LOG_OTLP,
        num_args = 0..=1,
        default_missing_value = "true",
        value_name = amaru::value_names::OTEL_SIGNALS
    )]
    pub(crate) log_otlp: Option<OpenTelemetryConfig>,
}

#[derive(Debug, Parser)]
#[clap(name = "Amaru")]
#[clap(bin_name = "amaru")]
#[clap(author, about, long_about = None)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Command,

    /// Control color output.
    #[clap(long, env = "AMARU_COLOR", default_value = "auto")]
    pub(crate) color: Color,

    /// Write RocksDB counters to each database's LOG file every five seconds.
    ///
    /// Disabled by default. Histograms and timers remain disabled.
    #[arg(long, global = true, env = "AMARU_ROCKSDB_STATS", action)]
    pub(crate) rocksdb_stats: bool,

    // These hidden global flags preserve the pre-command-scoped interface. New deployments
    // should use the command-local options in `LogOptions` instead.
    #[arg(long = "with-json-traces", global = true, hide = true, env = "AMARU_WITH_JSON_TRACES", action)]
    legacy_log_json: bool,

    #[arg(
        long = "log-output",
        global = true,
        hide = true,
        env = "AMARU_LOG_OUTPUT",
        action = clap::ArgAction::Append,
        value_name = "PATH:FILTER"
    )]
    legacy_log_export: Vec<TraceOutputSpec>,

    #[arg(
        long = "with-open-telemetry",
        global = true,
        hide = true,
        env = "AMARU_WITH_OPEN_TELEMETRY",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        value_name = amaru::value_names::OTEL_SIGNALS
    )]
    legacy_log_otlp: Option<OpenTelemetryConfig>,
}

impl Cli {
    pub(crate) fn log_options(&self) -> LogOptions {
        if let Some(mut options) = self.command.log_options() {
            options.log_json = options.log_json || self.legacy_log_json;

            if options.log_export.is_empty() {
                options.log_export.clone_from(&self.legacy_log_export);
            }

            if options.log_otlp.is_none() {
                options.log_otlp.clone_from(&self.legacy_log_otlp);
            }

            options
        } else {
            LogOptions::default()
        }
    }
}

pub(crate) fn command(version: &'static str) -> clap::Command {
    <Cli as CommandFactory>::command().version(version)
}

pub(crate) fn parse(version: &'static str) -> Result<Cli, clap::Error> {
    remap_legacy_environment_variables();

    let matches = <Cli as CommandFactory>::command()
        // NOTE: Hiding GlobalParameters options at 'runtime'
        //
        // Those options aren't declared hidden because it makes constructing the dedicated help a
        // lot harder. So we instead declare them visible and only hide them here.
        .mut_subcommand("node", |cmd| {
            cmd.mut_subcommand("run", GlobalParameters::hide_options)
                .mut_subcommand("bootstrap", GlobalParameters::hide_options)
        })
        .version(version)
        .get_matches();

    let cli = <Cli as FromArgMatches>::from_arg_matches(&matches)?;

    Ok(cli)
}

/// Legacy switches whose `true` means the positive option is off.
///
/// Each pair is `(legacy, canonical)`. A canonical value already set by the operator wins.
/// When two legacy variables share a canonical name, the earlier one wins: `AMARU_TUI_OFF` wins
/// over `AMARU_NO_TUI`.
const LEGACY_INVERTED_BOOL_ENVIRONMENT_VARIABLES: &[(&str, &str)] = &[
    (amaru::env_vars::SOFTWARE_TAG_OFF, amaru::env_vars::SOFTWARE_TAG),
    (amaru::env_vars::TUI_OFF, amaru::env_vars::TUI),
    (amaru::env_vars::NO_TUI, amaru::env_vars::TUI),
];

pub(crate) fn remap_legacy_environment_variables() {
    for &(legacy, canonical) in LEGACY_ENVIRONMENT_VARIABLES {
        copy_env_if_canonical_unset(legacy, canonical);
    }
    for &(legacy, canonical) in LEGACY_INVERTED_BOOL_ENVIRONMENT_VARIABLES {
        invert_bool_env_if_canonical_unset(legacy, canonical);
    }
}

fn copy_env_if_canonical_unset(legacy: &str, canonical: &str) {
    if env::var_os(canonical).is_some() {
        return;
    }

    let Some(value) = env::var_os(legacy) else {
        return;
    };

    // SAFETY: command-line parsing happens in `main` before Amaru starts runtime threads.
    unsafe { env::set_var(canonical, value) };
}

fn invert_bool_env_if_canonical_unset(legacy: &str, canonical: &str) {
    if env::var_os(canonical).is_some() {
        return;
    }

    let Some(value) = env::var_os(legacy) else {
        return;
    };

    // SAFETY: command-line parsing happens in `main` before Amaru starts runtime threads.
    unsafe { env::set_var(canonical, inverted_bool_env(&value)) };
}

/// Invert a Clap boolean. Unrecognised text is left unchanged so Clap reports it.
fn inverted_bool_env(value: &std::ffi::OsStr) -> std::ffi::OsString {
    match boolish(&value.to_string_lossy()) {
        Some(true) => "false".into(),
        Some(false) => "true".into(),
        None => value.to_os_string(),
    }
}

/// Same literals as Clap's boolean parser.
fn boolish(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "y" | "yes" | "t" | "true" | "on" | "1" => Some(true),
        "n" | "no" | "f" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}
