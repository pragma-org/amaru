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

use std::{path::Path, time::SystemTime};

use amaru_kernel::{
    ConsensusParameters, Epoch, EraHistory, GlobalParameters, Hasher, NetworkName, Nonce, PoolId, Slot,
    maths::FixedDecimal, num::CheckedSub,
};
use amaru_ledger::{StakeSummary, store::HistoricalStores, summary::governance::GovernanceSummary};
use amaru_ouroboros::{
    NonceForEpoch, PoolSummary,
    credentials::load_vrf_signing_key,
    nonce_for_epoch,
    praos::leader::{LeaderParams, lead_slots},
    vrf,
};
use amaru_stores::rocksdb::{RocksDBHistoricalStores, consensus::RocksDBStore};
use anyhow::{Context, anyhow};

/// Leader schedule of one pool for one epoch, resolved from the chain and ledger databases.
pub struct EpochLeadership {
    pub epoch: Epoch,
    pub epoch_start: Slot,
    pub epoch_end: Slot,
    pub nonce: Nonce,
    /// The nonce was derived for the next epoch before that epoch was observed on-chain.
    pub speculative_nonce: bool,
    pub pool_id: PoolId,
    pub pool_summary: PoolSummary,
    pub led_slots: Vec<Slot>,
}

/// Resolve the slots led in an epoch by the pool holding the given VRF signing key.
///
/// The nonce comes from the chain database and the stake distribution from the ledger snapshot
/// taken two epochs before the requested one, so the result is limited by the snapshots the
/// ledger database retains.
pub fn epoch_leadership(
    chain: &RocksDBStore,
    ledger: &RocksDBHistoricalStores,
    operator_vrf: &Path,
    epoch: Option<Epoch>,
    network: NetworkName,
    global_parameters: &GlobalParameters,
    era_history: &EraHistory,
) -> anyhow::Result<EpochLeadership> {
    let vrf = load_vrf_signing_key(operator_vrf)
        .with_context(|| format!("failed to load VRF signing key: {}", operator_vrf.display()))?;
    let vrf_hash = Hasher::<256>::hash(vrf::PublicKey::from(&vrf).as_ref());

    let current_slot = era_history.posix_time_to_slot(SystemTime::now(), global_parameters.system_start())?;
    let epoch = match epoch {
        Some(epoch) => epoch,
        None => era_history.slot_to_epoch_unchecked_horizon(current_slot)?,
    };

    let (nonce, speculative_nonce) = match nonce_for_epoch(chain, epoch) {
        NonceForEpoch::None => anyhow::bail!("the chain database has no nonce for the requested epoch"),
        NonceForEpoch::Some(nonce) => (nonce, false),
        NonceForEpoch::Speculative(nonce) => (nonce, true),
    };

    let stake_epoch = epoch.checked_sub(Epoch::TWO).context("the requested epoch has no leader stake snapshot")?;

    let snapshot = ledger
        .for_epoch(stake_epoch)
        .map_err(|_| anyhow!("no snapshot for epoch={stake_epoch}").context("failed to open ledger snapshot"))?;

    let stake_summary = StakeSummary::new(&snapshot, GovernanceSummary::new(&snapshot, era_history)?, network, |_| {})?;

    // TODO: replace this scan with a VRF -> pool ID lookup once VRF uniqueness validation
    // introduces the corresponding index.
    let (pool_id, pool) = stake_summary
        .pools
        .iter()
        .find(|(_, pool)| pool.parameters.vrf == vrf_hash)
        .context("the ledger snapshot has no pool matching the VRF verification key")?;

    let pool_summary = PoolSummary { vrf: vrf_hash, active_stake: stake_summary.active_stake, stake: pool.stake };

    let bounds = era_history.epoch_bounds(epoch).context("epoch is not covered by the era history")?;
    let epoch_end = match bounds.end {
        Some(end) => end,
        None => era_history
            .next_epoch_first_slot(epoch, &bounds.start)
            .context("could not determine the end of the requested epoch")?,
    };

    let consensus = ConsensusParameters::new(global_parameters.clone(), era_history);
    let relative_stake = FixedDecimal::from(pool_summary.stake) / FixedDecimal::from(pool_summary.active_stake);

    let led_slots = lead_slots(
        bounds.start..epoch_end,
        &LeaderParams {
            nonce: &nonce,
            relative_stake: &relative_stake,
            active_slot_coeff_ln_complement: consensus.active_slot_coeff_ln_complement(),
        },
        &vrf,
    )
    .into_keys()
    .collect();

    Ok(EpochLeadership {
        epoch,
        epoch_start: bounds.start,
        epoch_end,
        nonce,
        speculative_nonce,
        pool_id: *pool_id,
        pool_summary,
        led_slots,
    })
}
