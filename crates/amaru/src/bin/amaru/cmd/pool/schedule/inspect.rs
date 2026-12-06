// Copyright 2026 PRAGMA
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

use std::path::PathBuf;

use amaru::lifecycle::{Runnable, RuntimeKind};
use amaru_kernel::{Epoch, Lovelace, NetworkName, Nonce};
use amaru_observability::warn;
use amaru_stores::rocksdb::{RocksDBHistoricalStores, RocksDbConfig, consensus::RocksDBStore};
use anyhow::Context;
use serde::Serialize;

use crate::cmd::pool::leadership::epoch_leadership;

/// Export the slots led by a pool in one epoch. By default, this can only go back up to the
/// available ledger snapshots. Run amaru with a higher `--ledger-max-extra-snapshots` if you need
/// access to earlier schedules.
#[derive(Debug, clap::Args)]
pub struct InspectArgs {
    /// Network whose chain and ledger databases should be read.
    #[command(flatten)]
    network: amaru::args::Network,

    /// Epoch for which to export the schedule. Defaults to the epoch containing the current time.
    #[arg(long, value_name = amaru::value_names::UINT)]
    epoch: Option<Epoch>,

    /// VRF signing key, as raw bytes or an unencrypted cardano-cli envelope.
    #[arg(
        long,
        value_name = amaru::value_names::FILEPATH,
        env = amaru::env_vars::OPERATOR_VRF,
    )]
    operator_vrf: PathBuf,

    /// Emit UTC timestamps instead of timestamps in the configured local timezone.
    #[arg(long, action)]
    time_utc: bool,

    /// Chain database containing the epoch nonce and best chain.
    #[command(flatten, next_help_heading = "Storage options")]
    db_chain: amaru::args::DbChain,

    /// Ledger database containing pool registrations and delegated stake.
    #[command(flatten, next_help_heading = "Storage options")]
    db_ledger: amaru::args::DbLedger,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct ScheduleEntry {
    slot: u64,
    relative_slot: u64,
    time: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
struct ScheduleReport {
    epoch: Epoch,
    pool_id: String,
    nonce: Nonce,
    active_stake: Lovelace,
    pool_stake: Lovelace,
    share: String,
    schedule: Vec<ScheduleEntry>,
}

impl InspectArgs {
    pub fn into_runnable(self) -> Runnable {
        Runnable::exit_on_signal(RuntimeKind::Simple, move || async move { self.run() })
    }

    #[expect(clippy::print_stdout)]
    pub fn run(self) -> anyhow::Result<()> {
        let network = NetworkName::from(self.network);

        let global_parameters = network
            .as_global_parameters()
            .context("leader schedules require a built-in network with known global parameters")?;

        let era_history =
            network.as_era_history().context("leader schedules require a built-in network with known era history")?;

        let db_chain = self.db_chain.into_path_buf(network);
        let db_ledger = self.db_ledger.into_path_buf(network);

        let chain = RocksDBStore::open_for_readonly(&RocksDbConfig::new(db_chain.clone()))
            .with_context(|| format!("failed to open chain database at {}", db_chain.display()))?;

        let ledger_config = RocksDbConfig::new(db_ledger.clone());
        let ledger = RocksDBHistoricalStores::new(&ledger_config, 0);

        let leadership =
            epoch_leadership(&chain, &ledger, &self.operator_vrf, self.epoch, network, global_parameters, era_history)?;

        if leadership.speculative_nonce {
            let epoch = leadership.epoch;
            warn!(cli::pool::schedule::SPECULATIVE_NONCE, epoch);
        }

        let system_start = global_parameters.system_start();
        let schedule = leadership
            .led_slots
            .iter()
            .map(|slot| {
                Ok(ScheduleEntry {
                    slot: slot.as_u64(),
                    relative_slot: slot.elapsed_from(leadership.epoch_start)?,
                    time: era_history.format_time(*slot, system_start, self.time_utc)?,
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        println!(
            "{}",
            serde_json::to_string_pretty(&ScheduleReport {
                epoch: leadership.epoch,
                pool_id: leadership.pool_id.to_string(),
                nonce: leadership.nonce,
                active_stake: leadership.pool_summary.active_stake,
                pool_stake: leadership.pool_summary.stake,
                share: amaru_kernel::utils::string::format_share(
                    leadership.pool_summary.stake,
                    leadership.pool_summary.active_stake
                ),
                schedule,
            },)?
        );

        Ok(())
    }
}
