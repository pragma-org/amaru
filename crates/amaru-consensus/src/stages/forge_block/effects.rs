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

//! External effects the `forge_block` stage calls.
//!
//! Leader schedules are computed here from the credentials resource and
//! [`EpochSchedule::compute`](super::schedule::EpochSchedule::compute). The body effect resolves
//! the current ledger parameters and revalidates transactions from the registered mempool in
//! insertion order before selecting them for the block.

use std::sync::Arc;

use amaru_kernel::{
    BlockBodyBuilder, BlockBodyParts, Epoch, HeaderHash, KesPeriod, KesSignature, Nonce, Point, PoolId, Slot,
    Transaction, maths::FixedDecimal,
};
use amaru_ledger::state::volatile::VolatileFragment;
use amaru_observability::{Instrument, info, info_span};
use amaru_ouroboros::{ResourceMempool, vrf};
use amaru_ouroboros_traits::{
    BlockBuilderConstraintsResponse, ForgingCredentials, ForgingCredentialsError, PoolSummary, ValidationMode,
};
use amaru_pure_stage::{BoxFuture, DurationDist, ExternalEffectAPI, Resources, SendData};

use super::schedule::EpochSchedule;
use crate::effects::{
    ResourceBlockBuilderConstraints, ResourceConsensusParameters, ResourcePoolSummaries, ResourceTxValidation,
};

/// `None` in the product binary. Tests (and, later, a configured pool) install `Some`.
pub type ResourceForgingCredentials = Option<Arc<dyn ForgingCredentials>>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
pub enum SignHeaderError {
    #[error("forging credentials resource is missing")]
    CredentialsMissing,
    #[error(transparent)]
    Credentials(#[from] ForgingCredentialsError),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
pub enum TakeForForgeError {
    #[error("unable to construct block body: {0}")]
    Body(#[from] amaru_kernel::BlockBodyBuilderError),
    #[error("ledger worker terminated while reading block-builder constraints")]
    LedgerThreadTerminated,
    #[error("ledger or mempool tip does not match forge parent {parent} at slot {slot} (ledger tip: {ledger_tip})")]
    TipsChanged { ledger_tip: Point, parent: HeaderHash, slot: Slot },
}

/// Wait for the exact stake-distribution epoch needed to schedule a pool.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GetStakeDistributionEffect {
    pub epoch: Epoch,
    pub pool: PoolId,
}

impl GetStakeDistributionEffect {
    pub fn new(epoch: Epoch, pool: PoolId) -> Self {
        Self { epoch, pool }
    }
}

impl ExternalEffectAPI for GetStakeDistributionEffect {
    type Response = Option<PoolSummary>;
    const SIMULATED_DURATION: DurationDist = DurationDist::UntilResolved;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        let source = resources
            .get::<ResourcePoolSummaries>()
            .expect("GetStakeDistributionEffect requires a ResourcePoolSummaries resource")
            .clone();
        self.wrap(move |effect| async move { source.wait_for_epoch(effect.epoch, effect.pool).await })
    }
}

/// Detached leader-schedule computation for one epoch.
///
/// 432,000 VRF evaluations on mainnet; the stage must not occupy the airlock
/// until it finishes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LeaderScheduleEffect {
    pub epoch: Epoch,
    pub nonce: Nonce,
    pub pool_summary: Option<PoolSummary>,
    pub from: Slot,
    /// Exclusive upper bound: the first slot of the next epoch.
    pub until: Slot,
}

impl LeaderScheduleEffect {
    pub fn new(epoch: Epoch, nonce: Nonce, pool_summary: Option<PoolSummary>, from: Slot, until: Slot) -> Self {
        Self { epoch, nonce, pool_summary, from, until }
    }
}

impl ExternalEffectAPI for LeaderScheduleEffect {
    type Response = EpochSchedule;
    const SIMULATED_DURATION: DurationDist = DurationDist::UntilResolved;

    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        let schedule = schedule_for(&self, &resources);
        self.wrap_sync(schedule)
    }
}

fn schedule_for(effect: &LeaderScheduleEffect, resources: &Resources) -> EpochSchedule {
    let Some(schedule) = (|| -> Option<EpochSchedule> {
        let credentials = resources.get::<ResourceForgingCredentials>().ok()?.clone()?;
        let parameters = resources.get::<ResourceConsensusParameters>().ok()?.clone();
        let summary = effect.pool_summary?;
        if summary.active_stake == 0 {
            return None;
        }
        let relative = &FixedDecimal::from(summary.stake) / &FixedDecimal::from(summary.active_stake);
        let vrf = vrf::SecretKey::from(&credentials.vrf_secret_bytes());
        Some(EpochSchedule::compute(
            effect.epoch,
            effect.nonce,
            effect.from..effect.until,
            &relative,
            parameters.active_slot_coeff_ln_complement(),
            &vrf,
        ))
    })() else {
        return EpochSchedule::empty(effect.epoch, effect.nonce);
    };
    schedule
}

/// Sign `message` with the KES key evolved to `kes_period`.
///
/// `message` is the header-body CBOR from [`kes_message`](amaru_ouroboros_traits::kes_message).
/// The stage builds the header around the returned signature. Signing is the
/// effect because it talks to the credentials resource; assembling the header is not.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SignHeaderEffect {
    pub kes_period: KesPeriod,
    pub message: Vec<u8>,
}

impl SignHeaderEffect {
    pub fn new(kes_period: KesPeriod, message: Vec<u8>) -> Self {
        Self { kes_period, message }
    }
}

impl ExternalEffectAPI for SignHeaderEffect {
    type Response = Result<KesSignature, SignHeaderError>;

    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        let signature = match resources.get::<ResourceForgingCredentials>().as_deref().cloned() {
            Ok(Some(credentials)) => credentials.sign(self.kes_period, &self.message).map_err(Into::into),
            Ok(None) | Err(_) => Err(SignHeaderError::CredentialsMissing),
        };
        self.wrap_sync(signature)
    }
}

/// Select a body only when the ledger and mempool views still match `parent` at `slot`.
///
/// The consistency check prevents transactions validated against a different ledger tip from
/// being removed and included in a block on a stale fork.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TakeForForgeEffect {
    pub parent: HeaderHash,
    pub slot: Slot,
}

impl TakeForForgeEffect {
    pub fn new(parent: HeaderHash, slot: Slot) -> Self {
        Self { parent, slot }
    }
}

impl ExternalEffectAPI for TakeForForgeEffect {
    type Response = Result<BlockBodyParts, TakeForForgeError>;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        let mempool = resources
            .get::<ResourceMempool<Transaction, VolatileFragment>>()
            .expect("ResourceMempool must be registered before the forge stage is started")
            .clone();

        let block_builder = resources
            .get::<ResourceBlockBuilderConstraints>()
            .expect("ResourceBlockBuilderConstraints must be registered before the forge stage is started")
            .clone();

        let validator = resources
            .get::<ResourceTxValidation>()
            .expect("ResourceTxValidation must be registered before the forge stage is started")
            .clone();

        self.wrap(|this| async move {
            let BlockBuilderConstraintsResponse { tip: ledger_tip, constraints } = block_builder
                .block_builder_constraints()
                .await
                .map_err(|_| TakeForForgeError::LedgerThreadTerminated)?;

            if ledger_tip.hash() != this.parent || ledger_tip.slot() > this.slot {
                return Err(TakeForForgeError::TipsChanged { ledger_tip, parent: this.parent, slot: this.slot });
            }

            let Some(mempool_view) = mempool.read_at(ledger_tip) else {
                return Err(TakeForForgeError::TipsChanged { ledger_tip, parent: this.parent, slot: this.slot });
            };

            let entries = mempool_view.iter().collect::<Vec<_>>();

            drop(mempool_view);

            let body = async {
                let mut builder = BlockBodyBuilder::new(constraints.protocol_version);
                let mut state = Arc::new(Vec::new());

                for entry in &entries {
                    let transaction = &entry.tx;

                    if let Some(sizes) = builder.try_fit(transaction, &constraints)? {
                        let Ok(fragment) = validator
                            .validate_tx(
                                (**transaction).clone(),
                                this.slot,
                                Arc::clone(&state),
                                ValidationMode::Revalidation,
                            )
                            .await
                        else {
                            continue;
                        };

                        builder.push(transaction, sizes);
                        Arc::make_mut(&mut state).push(fragment);
                    }
                }

                info!(
                    consensus::forge::BLOCK_BODY,
                    slot = this.slot,
                    tx_count = builder.len() as u64,
                    size_bytes = builder.serialization_size(),
                    ex_units = builder.ex_units(),
                    ref_scripts_size = builder.ref_scripts_size(),
                );

                // Validation awaits the ledger worker for every transaction. Re-read the tip
                // before committing the selected entries to ensure these computations weren't
                // affected by a concurrent chain update. This should not happen since we are
                // technically producing the next block, but it can happen in practice due to
                // slot battles or deferred block arrivals.
                //
                // Yet if it happens, then we block we have just constructed is potentially invalid
                // and it's best to error and retry if possible.
                let latest_tip = block_builder
                    .block_builder_constraints()
                    .await
                    .map_err(|_| TakeForForgeError::LedgerThreadTerminated)?
                    .tip;

                if latest_tip.hash() != this.parent || latest_tip.slot() > this.slot {
                    return Err(TakeForForgeError::TipsChanged {
                        ledger_tip: latest_tip,
                        parent: this.parent,
                        slot: this.slot,
                    });
                }

                // Taking a transaction out of the mempool can temporarily leave its dependants
                // without their predecessor until the forged block is applied:
                //
                //     mempool before:  A -> B -> C
                //     forge:           [A]
                //     mempool after:   B -> C
                //
                // B and C are still worth retaining. If A is applied, they become valid again; if it
                // is not, revalidation at the next ledger tip will evict them. New transactions may
                // even be admitted after them using the cached fragments.
                //
                // This is safe because cached admission state is not used to forge directly.
                //
                // Forge-time validation rebuilds the sequence from the canonical ledger tip and the
                // transactions selected for this block, so B, C, and D are skipped until A is present
                // in the ledger.
                let (body, selected) = builder.finalize()?;
                mempool.remove(&selected);

                Ok::<_, TakeForForgeError>(body)
            }
            .instrument(info_span!(consensus::forge::BUILD_BLOCK, slot = this.slot).into())
            .await?;

            Ok(body)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use amaru_kernel::{ConsensusParameters, Epoch, Hash, Nonce, PREPROD_ERA_HISTORY, Slot};
    use amaru_ouroboros::{praos::header::AssertVrfProofError, vrf};
    use amaru_ouroboros_traits::PoolSummary;
    use amaru_pure_stage::Resources;

    use super::*;
    use crate::stages::forge_block::{TestCredentials, test_vrf_key};

    fn resources_with(credentials: Option<Arc<dyn ForgingCredentials>>, parameters: ConsensusParameters) -> Resources {
        let resources = Resources::default();
        resources.put::<ResourceForgingCredentials>(credentials);
        resources.put::<ResourceConsensusParameters>(Arc::new(parameters));
        resources
    }

    #[test]
    fn missing_credentials_schedule_no_slots() {
        let effect = LeaderScheduleEffect::new(
            Epoch::from(2),
            Nonce::from([1u8; 32]),
            Some(PoolSummary { vrf: Hash::new([0u8; 32]), active_stake: 1, stake: 1 }),
            Slot::from(0),
            Slot::from(10),
        );
        let resources = Resources::default();
        resources.put::<ResourceForgingCredentials>(None);
        let schedule = schedule_for(&effect, &resources);
        assert_eq!(schedule.epoch(), effect.epoch);
        assert!(schedule_is_empty(&schedule));
    }

    #[test]
    fn full_stake_and_coefficient_lead_every_slot_in_range() {
        let credentials = TestCredentials::for_test_keys(amaru_kernel::KesPeriod::from(0), 62);
        // First Conway slot on preprod is epoch 163, so leadership reads the epoch 161 snapshot.
        let from = Slot::from(68_774_400);
        let until = Slot::from(u64::from(from) + 4);
        let nonce = Nonce::from([1u8; 32]);
        let parameters = ConsensusParameters::create(1, 129_600, 62, 1, &PREPROD_ERA_HISTORY);
        let resources = resources_with(Some(Arc::new(credentials)), parameters);
        let effect = LeaderScheduleEffect::new(
            Epoch::from(163),
            nonce,
            Some(PoolSummary { vrf: Hash::new([0u8; 32]), stake: 1, active_stake: 1 }),
            from,
            until,
        );
        let schedule = schedule_for(&effect, &resources);

        let led: Vec<u64> = schedule.slots().keys().map(|slot| u64::from(*slot)).collect();
        let expected: Vec<u64> = (u64::from(from)..u64::from(until)).collect();
        assert_eq!(led, expected);

        let cert = schedule.slots().get(&from).expect("first slot");
        AssertVrfProofError::new(from, &nonce, &vrf::PublicKey::from(&test_vrf_key()), cert).unwrap();
    }

    fn schedule_is_empty(schedule: &EpochSchedule) -> bool {
        schedule.slots().is_empty()
    }
}
