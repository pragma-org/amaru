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

use std::{
    fmt::{Debug, Display},
    time::{Duration, Instant},
};

use amaru_kernel::{
    Block, BlockHeight, Epoch, EraHistory, Hash, Header, HeaderHash, PREPROD_ERA_HISTORY, Point, PoolId, Slot,
    cardano::network_block::make_block, cbor, make_header, to_cbor,
};
use amaru_ledger::{
    rules::block::BlockValidation,
    state::{State, volatile::VolatileFragment},
    store::{HistoricalStores, Store},
};
use amaru_ouroboros_traits::{ForkSwitchOutcome, LatestPoolSummaries};
use amaru_stores::rocksdb::RocksDBHistoricalStores;
use amaru_uplc::arena_pool::ArenaPool;
use anyhow::anyhow;

use crate::MockStore;

#[expect(clippy::wildcard_enum_match_arm)]
#[expect(clippy::panic)]
pub fn roll_forward(state: &mut State<MockStore, RocksDBHistoricalStores>, block: &Block) {
    match state.roll_forward(block, &ArenaPool::new(1024, 0)) {
        BlockValidation::Valid(_) => (),
        other => panic!("block was not applied: {other:?}"),
    }
}

pub fn rollback_to<S, HS>(state: &mut State<S, HS>, point: &Point) -> Result<(), anyhow::Error>
where
    S: Store,
    HS: HistoricalStores + Send + Sync + 'static,
{
    match state.switch_to_fork(point, std::iter::once(empty_block_at(0)), &ArenaPool::new(1024, 0))? {
        ForkSwitchOutcome::Completed { .. } => Ok(()),
        outcome @ ForkSwitchOutcome::Partial { .. } | outcome @ ForkSwitchOutcome::Failed { .. } => {
            Err(anyhow!("unexpected fork switch outcome: {outcome:?}"))
        }
    }
}

#[allow(clippy::panic)]
pub fn assert_no_rollback_to<S, HS, E>(state: &mut State<S, HS>, point: &Point, assert: impl FnOnce(&E))
where
    S: Store,
    HS: HistoricalStores + Send + Sync + 'static,
    E: Display + Debug + Send + Sync + 'static,
{
    assert_invalid_switch_to_fork_from(state, point, std::iter::once(invalid_block_at(0)), assert)
}

#[allow(clippy::panic)]
pub fn assert_invalid_switch_to_fork_from<I, S, HS, E>(
    state: &mut State<S, HS>,
    fork_point: &Point,
    blocks: I,
    assert: impl FnOnce(&E),
) where
    S: Store,
    HS: HistoricalStores + Send + Sync + 'static,
    E: Display + Debug + Send + Sync + 'static,
    I: IntoIterator<Item = Block>,
    I::IntoIter: ExactSizeIterator,
{
    let err = match state.switch_to_fork(fork_point, blocks, &ArenaPool::new(1024, 0)) {
        Ok(outcome) => panic!("expected switching to fork at {fork_point:?} to fail but got: {outcome:?}"),
        Err(err) => err,
    };

    assert(
        err.downcast_ref::<E>()
            .unwrap_or_else(|| panic!("switch failed but returned a different error than expected: {err:#}")),
    );
}

/// Create a ledger state with a stable tip at `tip_slot` and an empty volatile state. The
/// snapshots of the three epochs before the epoch of the tip exist.
pub fn make_state_with_tip(tip_slot: u64) -> State<MockStore, RocksDBHistoricalStores> {
    MockStore::new().make_state_with_tip(tip_slot)
}

/// Create a ledger state whose tip has just crossed an epoch boundary
#[expect(clippy::expect_used)]
pub fn make_state_across_epoch_boundary() -> StateAcrossEpochBoundary {
    let (_, boundary_slot) = epoch_and_boundary();

    // The transition from e to e + 1 needs two ledger snapshots:
    //  - The rewards stake distribution comes from e−3
    //  - The block issuers and pots from e−1
    //
    // (note that epoch - 2 is not strictly necessary for the transition. It's included here for
    // completeness).
    let initial_tip = boundary_slot - 3;
    let mock_store = MockStore::new();
    let mut state = mock_store.make_state_with_tip(initial_tip);
    // Start the computations for epoch e. They will be waited on when we cross e -> e+1.
    state.start_computations().expect("the computation starts");

    //             epoch e            ╎         epoch e+1
    //     -------------------------- ╎ --------------------------
    //    initial tip ── block1       ╎ block2
    //     b−3           b−2          ╎ b
    let block1 = empty_block_at(boundary_slot - 2);
    let block2 = empty_block_at(boundary_slot);
    roll_forward(&mut state, &block1);
    roll_forward(&mut state, &block2);
    assert_eq!(*state.tip(), block2.point());

    StateAcrossEpochBoundary { state, mock_store, boundary_slot, block_before: block1, block_after: block2 }
}

pub struct StateAcrossEpochBoundary {
    // The ledger state
    pub state: State<MockStore, RocksDBHistoricalStores>,
    // The store of the ledger state. Its stable points are the stable writes that were persisted
    // after flushing the volatile window
    pub mock_store: MockStore,
    // The slot at which the epoch boundary was crossed
    pub boundary_slot: u64,
    // The block right below the boundary
    pub block_before: Block,
    // The block at the boundary
    pub block_after: Block,
}

/// An empty block carrying the given header. It has no transactions but is a valid block for the
/// ledger
#[expect(clippy::expect_used)]
pub fn empty_block(header: Header) -> Block {
    let mut block = make_block();
    block.header = header;
    block.transaction_bodies.clear();
    block.transaction_witnesses.clear();
    block.auxiliary_data.clear();

    block.invalid_transactions.clear();

    // The size and hash caches are `#[cbor(skip)]` and only populated on decode, so round-trip once
    // to recompute them over the stripped body, announce them in the header, then round-trip again
    // so the header hash follows.
    let mut block: Block = cbor::decode(to_cbor(&block).as_slice()).expect("stripped block should round-trip");
    block.header.body_mut().block_body_size = block.body_len() as u32;
    block.header.body_mut().block_body_hash = block.body_hash();
    cbor::decode(to_cbor(&block).as_slice()).expect("stripped block should round-trip")
}

pub fn empty_block_at(slot: u64) -> Block {
    empty_block(make_header(slot, slot, None))
}

/// Forward the ledger to a given point
#[expect(clippy::expect_used)]
pub fn forward_to(state: &mut State<MockStore, RocksDBHistoricalStores>, point: Point) {
    let issuer = PoolId::new([0u8; 28]);
    state.forward_fragment(VolatileFragment::default().anchor(point, issuer)).expect("forward");
}

pub fn point(slot: u64) -> Point {
    point_with_hash(slot, Hash::new([slot as u8; 32]))
}

pub fn point_with_hash(slot: u64, hash: HeaderHash) -> Point {
    Point::Specific(Slot::from(slot), hash, BlockHeight::from(slot))
}

#[expect(clippy::unwrap_used)]
pub fn epoch_of(slot: u64) -> Epoch {
    let era_history: EraHistory = PREPROD_ERA_HISTORY.clone();
    era_history.slot_to_epoch_unchecked_horizon(Slot::from(slot)).unwrap()
}

/// A block whose announced body size does not match its body, so it fails ledger validation.
#[expect(clippy::expect_used)]
pub fn invalid_block_at(slot: u64) -> Block {
    let mut block = empty_block_at(slot);
    block.header.body_mut().block_body_size = (block.body_len() as u32).wrapping_add(1);
    let block: Block = cbor::decode(to_cbor(&block).as_slice()).expect("tampered block should round-trip");
    block
}

/// An epoch `e` of the test network, and the first slot of epoch `e+1`.
pub fn epoch_and_boundary() -> (Epoch, u64) {
    let epoch = Epoch::from(163);
    (epoch, first_slot_of(epoch + 1))
}

/// The first slot of `epoch` on the test network.
#[expect(clippy::unwrap_used)]
pub fn first_slot_of(epoch: Epoch) -> u64 {
    PREPROD_ERA_HISTORY.epoch_bounds(epoch).unwrap().start.as_u64()
}

/// Wait for the background computation to publish the stake distribution of `epoch`.
pub fn assert_publishes(summaries: &LatestPoolSummaries, epoch: Epoch) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while summaries.max_epoch() != epoch {
        assert!(
            Instant::now() < deadline,
            "the stake distribution of epoch {epoch} is not published, the most recent epoch is {}",
            summaries.max_epoch()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
