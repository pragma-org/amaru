// Copyright 2025 PRAGMA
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

use std::{collections::BTreeSet, sync::Arc};

use amaru_kernel::{ConsensusParameters, Epoch, EraHistory, Header, PeerCandidate, Point, Slot, Transaction};
use amaru_ledger::state::volatile::VolatileFragment;
use amaru_metrics::ledger::LedgerMetrics;
use amaru_observability::{AttachedSpan, NoParent, TraceContext, amaru::consensus::block::VALIDATE};
use amaru_ouroboros_traits::{
    BlockValidationError, CanReadBlockBuilderConstraints, CanValidateBlocks, CanValidateTxs, FindCommonAncestorResult,
    ForkSwitchOutcome, HasStakePools, Nonces, TransactionValidationError, ValidationMode,
    has_stake_distribution::LatestPoolSummaries,
};
use amaru_protocols::store_effects::ResourceHeaderStore;
use amaru_pure_stage::{BoxFuture, Effects, ExternalEffectAPI, Resources, SendData, Void};
use anyhow::anyhow;
use opentelemetry::trace::FutureExt;

use crate::validate_header::ValidateHeaderError;

/// Ledger operations available to a stage.
/// This trait can have mock implementations for unit testing a stage.
pub trait LedgerOps: Send + Sync {
    fn validate_tx(
        &self,
        tx: Transaction,
        slot: Slot,
        fragments: Arc<Vec<VolatileFragment>>,
        mode: ValidationMode,
    ) -> BoxFuture<'_, Result<VolatileFragment, TransactionValidationError>>;

    /// Validate a header and return its evolved nonces, which the caller is expected to store
    /// atomically with the header itself.
    fn validate_header(&self, header: &Header) -> BoxFuture<'static, Result<Nonces, ValidateHeaderError>>;

    fn validate_block(
        &self,
        point: &Point,
    ) -> BoxFuture<'static, Result<Result<LedgerMetrics, BlockValidationError>, BlockValidationError>>;

    fn switch_to_fork(&self, tip: &Point) -> BoxFuture<'static, Result<ForkSwitchOutcome, BlockValidationError>>;

    fn immutable_tip(&self) -> BoxFuture<'static, Point>;

    fn volatile_tip(&self) -> BoxFuture<'static, Point>;

    /// Get registered relay candidates from the stable store.
    ///
    /// Entries may be socket addresses, hostnames, or SRV names; they are not
    /// necessarily dialable until resolved.
    ///
    /// **NOTE:** This operation blocks the ledger for about 4ms (mainnet late
    /// 2025), so it should be called with care. Please cache the result, it
    /// only changes meaningfully once per epoch.
    fn registered_relay_candidates(&self) -> BoxFuture<'_, Result<BTreeSet<PeerCandidate>, BlockValidationError>>;

    /// Ask the ledger to compute the pool summaries required to validate a header at `slot`.
    fn request_pool_summaries(&self, slot: Slot) -> BoxFuture<'static, ()>;
}

/// Implementation of LedgerOps using amaru_pure_stage::Effects.
///
/// `S` is the span the context was taken from. Header validation only attaches
/// that context. Block validation and fork switches record [`VALIDATE`].
#[derive(Clone, Debug)]
pub struct Ledger<S = NoParent> {
    effects: Effects<Void>,
    trace_context: TraceContext<S>,
}

impl Ledger<NoParent> {
    pub fn new<T: SendData>(effects: Effects<T>) -> Self {
        Self { effects: effects.erase(), trace_context: TraceContext::none() }
    }
}

impl<S> Ledger<S> {
    pub fn with_trace_context<P>(self, trace_context: &TraceContext<P>) -> Ledger<P> {
        Ledger { effects: self.effects, trace_context: trace_context.clone() }
    }
}

impl Ledger<VALIDATE> {
    pub fn validate_block(
        &self,
        point: &Point,
    ) -> BoxFuture<'static, Result<Result<LedgerMetrics, BlockValidationError>, BlockValidationError>> {
        self.effects.external(ValidateBlockEffect::new(point).with_trace_context(&self.trace_context))
    }

    pub fn switch_to_fork(&self, tip: &Point) -> BoxFuture<'static, Result<ForkSwitchOutcome, BlockValidationError>> {
        self.effects.external(SwitchToForkEffect::new(tip).with_trace_context(&self.trace_context))
    }
}

impl<S: Send + Sync + 'static> LedgerOps for Ledger<S> {
    fn validate_tx(
        &self,
        tx: Transaction,
        slot: Slot,
        fragments: Arc<Vec<VolatileFragment>>,
        mode: ValidationMode,
    ) -> BoxFuture<'_, Result<VolatileFragment, TransactionValidationError>> {
        self.effects.external(ValidateTxEffect::new(tx, slot, fragments, mode))
    }

    fn validate_header(&self, header: &Header) -> BoxFuture<'static, Result<Nonces, ValidateHeaderError>> {
        self.effects.external(ValidateHeaderEffect::new(header).with_trace_context(&self.trace_context.for_attach()))
    }

    fn validate_block(
        &self,
        point: &Point,
    ) -> BoxFuture<'static, Result<Result<LedgerMetrics, BlockValidationError>, BlockValidationError>> {
        // `Ledger<VALIDATE>` shadows this with an inherent method that records that span.
        // Other ledgers do not carry a block-validation context.
        self.effects.external(ValidateBlockEffect::new(point))
    }

    fn switch_to_fork(&self, tip: &Point) -> BoxFuture<'static, Result<ForkSwitchOutcome, BlockValidationError>> {
        self.effects.external(SwitchToForkEffect::new(tip))
    }

    fn immutable_tip(&self) -> BoxFuture<'static, Point> {
        self.effects.external(TipEffect)
    }

    fn volatile_tip(&self) -> BoxFuture<'static, Point> {
        self.effects.external(VolatileTipEffect)
    }

    fn registered_relay_candidates(&self) -> BoxFuture<'_, Result<BTreeSet<PeerCandidate>, BlockValidationError>> {
        self.effects.external(RegisteredRelayCandidatesEffect)
    }

    fn request_pool_summaries(&self, slot: Slot) -> BoxFuture<'static, ()> {
        self.effects.external(RequestPoolSummariesEffect::new(slot))
    }
}

// EXTERNAL EFFECTS DEFINITIONS

/// Resource types for ledger operations.
pub type ResourceBlockValidation = Arc<dyn CanValidateBlocks + Send + Sync>;
pub type ResourceBlockBuilderConstraints = Arc<dyn CanReadBlockBuilderConstraints + Send + Sync>;
pub type ResourceTxValidation = Arc<dyn CanValidateTxs<VolatileFragment> + Send + Sync>;
pub type ResourceHasStakePools = Arc<dyn HasStakePools + Send + Sync>;
pub type ResourceEraHistory = EraHistory;
pub type ResourceConsensusParameters = Arc<ConsensusParameters>;
pub type ResourcePoolSummaries = LatestPoolSummaries;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct ValidateTxEffect {
    tx: Transaction,
    slot: Slot,
    fragments: Arc<Vec<VolatileFragment>>,
    mode: ValidationMode,
}

impl ValidateTxEffect {
    pub fn new(tx: Transaction, slot: Slot, fragments: Arc<Vec<VolatileFragment>>, mode: ValidationMode) -> Self {
        Self { tx, slot, fragments, mode }
    }
}

impl PartialEq for ValidateTxEffect {
    fn eq(&self, other: &Self) -> bool {
        self.tx == other.tx && self.slot == other.slot && self.fragments == other.fragments && self.mode == other.mode
    }
}

impl ExternalEffectAPI for ValidateTxEffect {
    type Response = Result<VolatileFragment, TransactionValidationError>;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|this| async move {
            let validator = resources
                .get::<ResourceTxValidation>()
                .expect("ValidateTxEffect requires a ResourceTxValidation resource")
                .clone();
            validator.validate_tx(this.tx, this.slot, this.fragments, this.mode).await
        })
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ValidateBlockEffect {
    point: Point,
    trace_context: TraceContext<VALIDATE>,
}

impl ValidateBlockEffect {
    pub fn new(point: &Point) -> Self {
        Self { point: *point, trace_context: TraceContext::detached() }
    }

    pub fn with_trace_context(mut self, trace_context: &TraceContext<VALIDATE>) -> Self {
        self.trace_context = trace_context.clone();
        self
    }
}

impl ExternalEffectAPI for ValidateBlockEffect {
    type Response = Result<Result<LedgerMetrics, BlockValidationError>, BlockValidationError>;
    const SIMULATED_DURATION: amaru_pure_stage::DurationDist =
        crate::effect_timings::effects__ledger_effects__ValidateBlockEffect;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|this| {
            let Self { point, trace_context } = this;
            async move {
                let store = resources
                    .get::<ResourceHeaderStore>()
                    .expect("ValidateBlockEffect requires a ResourceHeaderStore resource")
                    .clone();
                let block = store
                    .load_block(&point.hash())
                    .map_err(|e| BlockValidationError::new(e.into()))?
                    .ok_or(BlockValidationError::new(anyhow::anyhow!("block not found")))?
                    .decode()
                    .map_err(|e| BlockValidationError::new(e.into()))?;
                let validator = resources
                    .get::<ResourceBlockValidation>()
                    .expect("ValidateBlockEffect requires a ResourceBlockValidation resource")
                    .clone();
                validator.roll_forward_block(block).await
            }
            .with_context(trace_context.context())
        })
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ValidateHeaderEffect {
    header: Header,
    trace_context: TraceContext<AttachedSpan>,
}

impl ValidateHeaderEffect {
    pub fn new(header: &Header) -> Self {
        Self { header: header.clone(), trace_context: TraceContext::detached() }
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Accepts the caller's span. Header checks attach that context and do not open a child of it.
    pub fn with_trace_context(mut self, trace_context: &TraceContext<AttachedSpan>) -> Self {
        self.trace_context = trace_context.clone();
        self
    }
}

impl ExternalEffectAPI for ValidateHeaderEffect {
    type Response = Result<Nonces, ValidateHeaderError>;
    const SIMULATED_DURATION: amaru_pure_stage::DurationDist =
        crate::effect_timings::effects__ledger_effects__ValidateHeaderEffect;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap_sync({
            let _guard = self.trace_context.attach();

            let consensus_parameters = resources
                .get::<ResourceConsensusParameters>()
                .expect("ValidateHeaderEffect requires a ResourceConsensusParameters resource")
                .clone();
            let store = resources
                .get::<ResourceHeaderStore>()
                .expect("ValidateHeaderEffect requires a ResourceHeaderStore resource")
                .clone();
            let pool_summaries = resources
                .get::<ResourcePoolSummaries>()
                .expect("ValidateHeaderEffect requires a ResourcePoolSummaries resource")
                .snapshot();
            let era_history = resources
                .get::<ResourceEraHistory>()
                .expect("ValidateHeaderEffect requires a ResourceEraHistory resource")
                .clone();

            crate::validate_header::validate_header(
                &self.header,
                consensus_parameters,
                store,
                pool_summaries,
                Arc::new(era_history),
            )
        })
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SwitchToForkEffect {
    tip: Point,
    trace_context: TraceContext<VALIDATE>,
}

impl SwitchToForkEffect {
    pub fn new(tip: &Point) -> Self {
        Self { tip: *tip, trace_context: TraceContext::detached() }
    }

    pub fn with_trace_context(mut self, trace_context: &TraceContext<VALIDATE>) -> Self {
        self.trace_context = trace_context.clone();
        self
    }
}

impl ExternalEffectAPI for SwitchToForkEffect {
    type Response = Result<ForkSwitchOutcome, BlockValidationError>;
    const SIMULATED_DURATION: amaru_pure_stage::DurationDist =
        crate::effect_timings::effects__ledger_effects__SwitchToForkEffect;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|this| {
            let Self { tip, trace_context } = this;
            async move {
                let store = resources
                    .get::<ResourceHeaderStore>()
                    .expect("SwitchToForkEffect requires a ResourceHeaderStore resource")
                    .clone();
                let validator = resources
                    .get::<ResourceBlockValidation>()
                    .expect("SwitchToForkEffect requires a ResourceBlockValidation resource")
                    .clone();

                // Find the intersection with the current ledger tip
                let ledger_tip = validator.tip().await;
                let tip_hash = tip.hash();

                let fork_point = match store
                    .find_common_ancestor(tip.hash(), ledger_tip.hash())
                    .map_err(|error| BlockValidationError::new(anyhow!(error)))?
                {
                    FindCommonAncestorResult::Found(point) => point,
                    FindCommonAncestorResult::HeaderNotFound(hash) => {
                        return Err(BlockValidationError::new(anyhow!("header missing for {hash}")));
                    }
                    FindCommonAncestorResult::NotFound => {
                        return Err(BlockValidationError::new(anyhow!(
                            "no common ancestor between the ledger tip {ledger_tip} and {tip_hash}"
                        )));
                    }
                };

                validator.switch_to_fork(&fork_point, &tip).await
            }
            .with_context(trace_context.context())
        })
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TipEffect;

impl ExternalEffectAPI for TipEffect {
    type Response = Point;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|_| async move {
            let ledger = resources
                .get::<ResourceBlockValidation>()
                .expect("TipEffect requires a ResourceBlockValidation resource")
                .clone();
            ledger.tip().await
        })
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VolatileTipEffect;

impl ExternalEffectAPI for VolatileTipEffect {
    type Response = Point;
    const SIMULATED_DURATION: amaru_pure_stage::DurationDist =
        crate::effect_timings::effects__ledger_effects__VolatileTipEffect;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|_| async move {
            let ledger = resources
                .get::<ResourceBlockValidation>()
                .expect("VolatileTipPointEffect requires a ResourceBlockValidation resource")
                .clone();
            match ledger.volatile_tip().await {
                Some(tip) => tip,
                None => ledger.tip().await,
            }
        })
    }
}

/// Latest epoch whose stake distribution has been published.
///
/// A read of [`ResourcePoolSummaries`]. It does not call the ledger thread: the ledger publishes
/// the stake distributions from its own threads, and stages poll this effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MaxStakeEpochEffect;

impl ExternalEffectAPI for MaxStakeEpochEffect {
    type Response = Epoch;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        let epoch = resources
            .get::<ResourcePoolSummaries>()
            .expect("MaxStakeEpochEffect requires a ResourcePoolSummaries resource")
            .max_epoch();
        self.wrap_sync(epoch)
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RequestPoolSummariesEffect {
    slot: Slot,
}

impl RequestPoolSummariesEffect {
    pub fn new(slot: Slot) -> Self {
        Self { slot }
    }
}

impl ExternalEffectAPI for RequestPoolSummariesEffect {
    type Response = ();

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|effect| async move {
            let ledger = resources
                .get::<ResourceBlockValidation>()
                .expect("RequestPoolSummariesEffect requires a ResourceBlockValidation resource")
                .clone();
            ledger.request_pool_summaries(effect.slot).await
        })
    }
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RegisteredRelayCandidatesEffect;

impl ExternalEffectAPI for RegisteredRelayCandidatesEffect {
    type Response = Result<BTreeSet<PeerCandidate>, BlockValidationError>;
    const SIMULATED_DURATION: amaru_pure_stage::DurationDist =
        crate::effect_timings::effects__ledger_effects__RegisteredRelayCandidatesEffect;

    #[expect(clippy::expect_used)]
    fn run(self: Box<Self>, resources: Resources) -> BoxFuture<'static, Box<dyn SendData>> {
        self.wrap(|_| async move {
            let stake_pools = resources
                .get::<ResourceHasStakePools>()
                .expect("RegisteredRelayCandidatesEffect requires a ResourceHasStakePools resource")
                .clone();
            stake_pools.registered_relay_candidates().await
        })
    }
}
