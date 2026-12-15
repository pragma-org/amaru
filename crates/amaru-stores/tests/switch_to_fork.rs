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

//! Tests for switching the ledger `State` to a new fork. We want to show that:
//!
//!  - The switch is atomic: either the whole fork is applied or nothing is applied.
//!  - If the fork is applied we end up with a longer chain than the one we replaced,
//!    and the ledger tip is updated to the new fork tip.
//!
//!  In practice, this works in conjunction with the consensus layer sending the right data to the ledger.
//!  `switch_to_fork` takes 2 arguments:
//!   - The fork point: that fork must be in the volatile window of the ledger
//!   - The tip of the fork: its height must equal or greater than the current tip of the ledger + 1
//!
//!  The outcome of a switch to fork should thus be:
//!
//!  - Completed: the fork was applied and the ledger tip is updated to the new fork tip.
//!  - Failed: one of the blocks in the fork was invalid, and the ledger tip is restored to the pre-switch tip.
//!
//!  Epoch transition flushes are deferred until the entire fork validates, so an invalid block on
//!  the fork can never follow a snapshot flush or stable-store eviction, and the switch stays atomic.
//!
//!  We follow this test plan:
//!
//!  ASSERTIONS:
//!   1. The fork point is in the volatile window of the ledger.
//!   2. The fork tip is at least as high and at most one block higher than the current ledger tip.
//!   3. A fork cannot cross two epoch boundaries in a single switch.
//!
//!  FAILED SWITCH:
//!   1. Small volatile window (< k blocks) + invalid block on the fork.
//!   2. Full volatile window (k blocks) + invalid block on the fork.
//!   3. Full volatile window (k blocks) + fork across an epoch boundary + invalid block after the boundary.
//!   4. Full volatile window (k blocks) + fork across an epoch boundary + valid block after the boundary but failed epoch transition.
//!   5. Fork across an epoch boundary that the replaced chain was not crossing + invalid block after the boundary.
//!   6. Fork past the stability window (chain growth violation) + invalid block after it: flush is deferred, pre-switch chain restored.
//!   7. Fork from the immutable tip that opens the next epoch + invalid block: flush is deferred, pre-switch chain restored.
//!   8. Fork from the immutable tip after restarting at `SnapshotTaken` + invalid block: Tx 3 flush is deferred, pre-switch chain restored.
//!
//!  COMPLETED SWITCH:
//!   1. Successful fork with no epoch transition but the ledger is not extended (the fork has the same length as the replaced chain).
//!   2. Successful fork with no epoch transition and the ledger is extended (the fork has one more block).
//!   3. Switch to a fork across an epoch transition.
//!   4. Switch to a fork across an epoch transition, with a block in the stable part of the epoch before the boundary.
//!   5. Switch to a fork with a block observer + forced snapshot (chain growth violation) that makes a block of the fork stable.
//!   6. Switch from the immutable tip extending across an epoch boundary by k + 1 blocks: flushes the transition before persisting block 1 of the new epoch.
//!

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use amaru_kernel::PREPROD_GLOBAL_PARAMETERS;
use amaru_ledger::{
    LedgerBlockEvent, LedgerObservers,
    state::{BackwardError, StateError},
    store::{HistoricalStores, StoreError},
};
use amaru_ouroboros_traits::ForkSwitchOutcome;
use amaru_stores::rocksdb::RocksDBHistoricalStores;
use amaru_uplc::arena_pool::ArenaPool;

use crate::{
    MockStore, StateAcrossEpochBoundary, assert_invalid_switch_to_fork_from, empty_block_at, epoch_and_boundary,
    epoch_of, forward_to, invalid_block_at, make_state_across_epoch_boundary, make_state_with_tip, point, roll_forward,
};
// ASSERTIONS
// ----------------------------------------------------------------------------

/// The exhaustive fork-point cases (before the window, unknown slot or hash, in the future) are
/// covered in `rollback.rs`. This test covers a call to switch_to_fork with rejects an incorrect fork
/// point the same way.
#[test]
fn the_fork_point_must_be_in_the_volatile_window() {
    let first_slot = 69_200_000; // inside epoch 163
    let mut state = make_state_with_tip(first_slot);
    forward_to(&mut state, point(first_slot + 100));
    forward_to(&mut state, point(first_slot + 200));

    let fork_point = point(first_slot + 150);
    let blocks = vec![empty_block_at(first_slot + 300)];
    assert_invalid_switch_to_fork_from(&mut state, &fork_point, blocks, |err: &BackwardError| {
        assert!(matches!(err, BackwardError::UnknownRollbackPoint { .. } if err.rollback_point() == fork_point))
    });

    assert_eq!(*state.tip(), point(first_slot + 200), "tip is unchanged after a rejected fork point");
}

#[test]
fn the_fork_cannot_exceed_the_replaced_chain_by_more_than_one_block() {
    let first_slot = 69_200_000; // inside epoch 163
    let mut state = make_state_with_tip(first_slot);
    forward_to(&mut state, point(first_slot + 100));
    forward_to(&mut state, point(first_slot + 200));

    // Try to switch to a fork rolling back one block and replaying three
    let fork_point = point(first_slot + 100);
    let blocks =
        vec![empty_block_at(first_slot + 300), empty_block_at(first_slot + 400), empty_block_at(first_slot + 500)];
    assert_invalid_switch_to_fork_from(&mut state, &fork_point, blocks, |err: &StateError| {
        assert!(matches!(err, StateError::InvalidForkLength { rollback_length: 1, fork_length: 3 }))
    });

    assert_eq!(*state.tip(), point(first_slot + 200), "tip is unchanged after a rejected fork length");
}

#[test]
fn the_fork_cannot_be_shorter_than_the_replaced_chain() {
    let first_slot = 69_200_000; // inside epoch 163
    let mut state = make_state_with_tip(first_slot);
    forward_to(&mut state, point(first_slot + 100));
    forward_to(&mut state, point(first_slot + 200));

    // Roll back two blocks but replay only one.
    let fork_point = point(first_slot);
    let blocks = vec![empty_block_at(first_slot + 300)];
    assert_invalid_switch_to_fork_from(&mut state, &fork_point, blocks, |err: &StateError| {
        assert!(matches!(err, StateError::InvalidForkLength { rollback_length: 2, fork_length: 1 }))
    });

    assert_eq!(*state.tip(), point(first_slot + 200), "tip is unchanged after a rejected fork length");
}

// FAILED SWITCH
// ----------------------------------------------------------------------------

#[test]
fn the_volatile_db_is_restored_when_a_block_on_the_fork_is_invalid_with_small_volatile_window() {
    let first_slot = 69_200_000; // inside epoch 163
    let immutable_tip = point(first_slot);
    let mut state = make_state_with_tip(first_slot);

    // The volatile DB holds the whole two-block chain, after the immutable tip:
    //
    //     stable   │       volatile
    //   ---------- | --------------------
    //     tip      │ point1 ── point2
    //
    let point1 = point(first_slot + 100);
    let point2 = point(first_slot + 200);
    forward_to(&mut state, point1);
    forward_to(&mut state, point2);
    assert_eq!(*state.tip(), point2);

    // Switching to a fork rooted at the immutable tip rolls back to that tip, which
    // clears the whole volatile DB (stashed wholesale in the rollback guard), then fails
    // on the second replayed block:
    //
    //     tip │                                rollback: volatile emptied
    //         └─── block1 ── block2 (invalid)  replay: block1 applies, block2 is rejected
    //
    // Nothing reached the stable store, so recovery restores the whole volatile DB:
    //
    //     tip │ point1 ── point2
    //
    let block1 = empty_block_at(first_slot + 300);
    let block2 = invalid_block_at(first_slot + 400);
    let block2_tip = block2.point();
    match state.switch_to_fork(&immutable_tip, vec![block1, block2], &ArenaPool::new(1024, 0)) {
        Ok(ForkSwitchOutcome::Failed { failure }) => assert_eq!(failure.tip, block2_tip),
        other => panic!("expected a rolled back switch, got: {other:?}"),
    }

    assert_eq!(*state.tip(), point2, "tip is restored after recovering a whole volatileDB rollback");
}

#[test]
fn the_volatile_db_is_restored_when_a_block_on_the_fork_is_invalid_with_full_volatile_window() {
    let first_slot = 69_200_000; // inside epoch 163
    let mock_store = MockStore::new();
    let mut state = mock_store.make_state_with_tip(first_slot - 1);

    // Make the volatile window full (`k` blocks).
    let k = PREPROD_GLOBAL_PARAMETERS.consensus_security_param;
    for slot in first_slot..(first_slot + k) {
        forward_to(&mut state, point(slot));
    }
    let tip_slot = first_slot + k - 1;
    let original_tip = point(tip_slot);

    // Switch to a fork that goes back two blocks and replays a
    // two-block fork whose second block is invalid:
    //
    //   stable  │              volatile (len k)
    // --------- | ------------------------------------------
    //       ... │ block(first_slot) ── ... ── fork_point ── block(tip_slot − 1) ── block(tip_slot)
    //                                          │
    //                                          └─────────── block1 ─────────────── block2 (invalid)
    let fork_point = point(tip_slot - 2);
    let block1 = empty_block_at(tip_slot + 1);
    let block2 = invalid_block_at(tip_slot + 2);

    let block2_tip = block2.point();
    let blocks = vec![block1, block2];
    let result = state.switch_to_fork(&fork_point, blocks, &ArenaPool::new(1024, 0));

    // Replaying:
    //   rollback 2 blocks -> len k−2
    //   apply block1      -> len k−1   still <= k, nothing is persisted to the stable store
    //   apply block2      -> rejected
    //
    // Since the fork never got longer than the chain it replaced, and nothing reached the stable store
    // the switch is fully undone.
    //
    // ... │ block(first_slot) ── ... ── fork_point ── block(tip_slot − 1) ── block(tip_slot)
    match result {
        Ok(ForkSwitchOutcome::Failed { failure }) => assert_eq!(failure.tip, block2_tip),
        other => panic!("expected a rolled back switch, got: {other:?}"),
    }

    assert_eq!(*state.tip(), original_tip, "the pre-switch tip is restored");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
}

#[test]
fn the_volatile_db_is_restored_when_a_block_is_invalid_after_an_epoch_transition() {
    let StateAcrossEpochBoundary { mut state, mock_store, boundary_slot, block_before, block_after } =
        make_state_across_epoch_boundary();

    // Switch to a fork starting below the boundary whose single replayed block is invalid. The
    // rollback re-crosses the boundary but the block after the boundary is invalid
    // rejected by validation:
    //
    //             epoch e            ╎        epoch e+1
    //     -------------------------- ╎ --------------------------
    //     tip ─────── block1─────────╎ block2            rolled back
    //                      │         ╎
    //                      └─────────╎ block3 (invalid)  replayed
    //
    // The transition only mutated the in-memory state and nothing reached the stable store, so
    // the switch is fully undone, epoch transition included.
    let block3 = invalid_block_at(boundary_slot + 1);
    let block3_tip = block3.point();
    let result = state.switch_to_fork(&block_before.point(), vec![block3], &ArenaPool::new(1024, 0));

    match result {
        Ok(ForkSwitchOutcome::Failed { failure }) => assert_eq!(failure.tip, block3_tip),
        other => panic!("expected a rolled back switch, got: {other:?}"),
    }

    assert_eq!(*state.tip(), block_after.point(), "the pre-switch tip is restored");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
}

#[test]
fn the_volatile_db_is_restored_when_there_is_a_failed_epoch_transition() {
    let k = PREPROD_GLOBAL_PARAMETERS.consensus_security_param;

    // Lay the volatile window over the `k` slots leading up to an epoch boundary:
    //
    //                  epoch e                                          ╎     epoch e+1
    // ----------------------------------------------------------------  ╎ -----------------
    //  ... ──────────────────── first_slot ── ... ── block(boundary − 1) ╎ boundary ── ...
    //                          └──────── volatile window (k) ─────────┘ ╎
    //
    // so the whole window sits inside a single epoch and the very next slot starts the next one.
    let (epoch, boundary) = epoch_and_boundary();
    let first_slot = boundary - k;
    assert_eq!(epoch_of(first_slot), epoch, "the whole window must sit inside a single epoch");

    // Set a ledger state with a store that will fail the epoch transition.
    let mock_store = MockStore::failing_transition_progress();
    let mut state = mock_store.make_state_with_tip(first_slot - 1);

    // Initialize the ledger with roll forwards
    for slot in first_slot..boundary {
        forward_to(&mut state, point(slot));
    }
    let initial_tip = point(boundary - 1);

    // Switch to a fork that goes back one block and replays a single block sitting on the
    // other side of the epoch boundary:
    //
    //                  epoch e                                                 ╎     epoch e+1
    // ------------------------------------------------------------------------ ╎ -----------------
    // stable  │               volatile (len k)                                 ╎
    //     ... │ block(first_slot) ── ... ── fork_point ── block(boundary − 1)  ╎
    //                                        │                                 ╎
    //                                        └──────────────────────────────── ╎ ── replayed
    let fork_point = point(boundary - 2);
    let replayed = empty_block_at(boundary);

    let err = match state.switch_to_fork(&fork_point, std::iter::once(replayed), &ArenaPool::new(1024, 0)) {
        Ok(outcome) => panic!("expected the epoch transition to fail, got: {outcome:?}"),
        Err(err) => err,
    };
    assert!(
        matches!(
            err.downcast_ref::<StateError>(),
            Some(StateError::Storage(StoreError::Internal(err)))
            if err.to_string().contains("failed transition progress"),
        ),
        "unexpected error: {err:#}",
    );

    assert_eq!(*state.tip(), initial_tip, "the pre-switch tip is restored after a failed transition");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
}

// COMPLETED SWITCH
// ----------------------------------------------------------------------------

#[test]
fn a_failed_switch_across_an_epoch_boundary_reuses_the_computed_transition_inputs() {
    // 1. setup the ledger with a snapshot observer to ensure the background stake-distribution
    //    computation is not re-run after recovering from a failed cross-boundary fork switch.
    let (_, boundary_slot) = epoch_and_boundary();
    let mock_store = MockStore::new();
    let snapshot_notifications = Arc::new(AtomicUsize::new(0));
    let recorded_snapshots = snapshot_notifications.clone();
    let observers = LedgerObservers::new().on_ledger_snapshot(move |_| {
        recorded_snapshots.fetch_add(1, Ordering::SeqCst);
    });
    let stable_tip = point(boundary_slot - 3);
    // The snapshot of epoch e−1 exists, so constructing the ledger starts the background computation.
    let mut state = mock_store.make_state_with_tip_and_observers(boundary_slot - 3, observers);

    // 2. roll forward a block
    let block1 = empty_block_at(boundary_slot - 2);
    roll_forward(&mut state, &block1);

    // 3. switch to a new fork
    // The replay of the fork crosses the boundary and joins the background computation, then block3
    // is invalid. The switch restores the replaced chain while preserving the joined stake
    // distribution and computed rewards in the overlay:
    //
    //             epoch e            ╎        epoch e+1
    //     -------------------------- ╎ --------------------------
    //     tip ─────── block1         ╎                    rolled back
    //        │                       ╎
    //        └─────── block2 ────────╎ block3 (invalid)   replayed
    let block2 = empty_block_at(boundary_slot - 1);
    let block3 = invalid_block_at(boundary_slot + 1);
    let result = state.switch_to_fork(&stable_tip, vec![block2, block3], &ArenaPool::new(1024, 0));
    match result {
        Ok(ForkSwitchOutcome::Failed { .. }) => (),
        other => panic!("expected a rolled back switch, got: {other:?}"),
    }
    assert_eq!(*state.tip(), block1.point(), "the pre-switch tip is restored");

    // The replaced chain crosses the boundary reusing the cached stake distribution and rewards,
    // without re-running the background task or firing the snapshot observer a second time.
    let block4 = empty_block_at(boundary_slot);
    roll_forward(&mut state, &block4);
    assert_eq!(*state.tip(), block4.point(), "the replaced chain crosses the boundary");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
    assert_eq!(
        snapshot_notifications.load(Ordering::SeqCst),
        1,
        "stake distribution should be computed and observed only once"
    );
}

#[test]
fn a_switch_to_fork_can_be_successful_without_extending_the_ledger() {
    let first_slot = 69_200_000; // inside epoch 163
    let mock_store = MockStore::new();
    let mut state = mock_store.make_state_with_tip(first_slot - 1);

    // Make the volatile window full (`k` blocks).
    let k = PREPROD_GLOBAL_PARAMETERS.consensus_security_param;
    for slot in first_slot..(first_slot + k) {
        forward_to(&mut state, point(slot));
    }
    let tip_slot = first_slot + k - 1;

    // Switch to a fork replacing the tip block with a competing block at the same height (a
    // tie-break between two chains of equal length):
    //
    //   stable  │              volatile (len k)
    // --------- | ------------------------------------------
    //       ... │ block(first_slot) ── ... ── fork_point ── block(tip_slot)
    //                                          │
    //                                          └─────────── block1
    //
    // The window never grows past `k`, so nothing is persisted to the stable store.
    let fork_point = point(tip_slot - 1);
    let block1 = empty_block_at(tip_slot + 1);
    let block1_tip = block1.point();
    match state.switch_to_fork(&fork_point, vec![block1], &ArenaPool::new(1024, 0)) {
        Ok(ForkSwitchOutcome::Completed { metrics }) => assert_eq!(metrics.slot, tip_slot + 1),
        other => panic!("expected a completed switch, got: {other:?}"),
    }

    assert_eq!(*state.tip(), block1_tip, "the ledger follows the fork tip");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
}

#[test]
fn a_switch_to_fork_can_be_successful_and_extend_the_ledger() {
    let first_slot = 69_200_000; // inside epoch 163
    let mock_store = MockStore::new();
    let mut state = mock_store.make_state_with_tip(first_slot - 1);

    // Make the volatile window full (`k` blocks).
    let k = PREPROD_GLOBAL_PARAMETERS.consensus_security_param;
    for slot in first_slot..(first_slot + k) {
        forward_to(&mut state, point(slot));
    }
    let tip_slot = first_slot + k - 1;

    // Switch to a fork that goes back one block and replays two: the fork extends the ledger by
    // one block, the shape chain selection produces for every real fork switch:
    //
    //   stable  │              volatile (len k)
    // --------- | ------------------------------------------
    //       ... │ block(first_slot) ── ... ── fork_point ── block(tip_slot)
    //                                          │
    //                                          └─────────── block1 ────────── block2
    let fork_point = point(tip_slot - 1);
    let block1 = empty_block_at(tip_slot + 1);
    let block2 = empty_block_at(tip_slot + 2);
    let block2_tip = block2.point();

    // Replaying:
    //   rollback block(tip_slot) -> len k−1
    //   apply block1             -> len k    window merely full again, nothing persisted
    //   apply block2             -> len k    block(first_slot) is persisted to the stable store
    match state.switch_to_fork(&fork_point, vec![block1, block2], &ArenaPool::new(1024, 0)) {
        Ok(ForkSwitchOutcome::Completed { metrics }) => assert_eq!(metrics.slot, tip_slot + 2),
        other => panic!("expected a completed switch, got: {other:?}"),
    }

    assert_eq!(*state.tip(), block2_tip, "the ledger follows the fork tip");
    assert_eq!(
        mock_store.stable_points(),
        vec![point(first_slot)],
        "nothing was persisted before the committing block, and exactly one block with it"
    );
}

#[test]
fn a_switch_to_fork_can_be_successful_across_an_epoch_transition() {
    let StateAcrossEpochBoundary { mut state, mock_store, boundary_slot, block_before, .. } =
        make_state_across_epoch_boundary();

    // Switch to a fork starting below the boundary. The rollback re-crosses it, downgrading the
    // effective rewards back to computed ones; replaying block3 re-runs the epoch transition,
    // which must consume those preserved rewards (the background computation is now gone):
    //
    //             epoch e            ╎        epoch e+1
    //     -------------------------- ╎ --------------------------
    //     tip ─────── block1         ╎ block2         rolled back
    //                      │         ╎
    //                      └─────────╎ block3         replayed
    let block3 = empty_block_at(boundary_slot + 1);
    let block3_tip = block3.point();
    let result = state.switch_to_fork(&block_before.point(), vec![block3], &ArenaPool::new(1024, 0));

    match result {
        Ok(ForkSwitchOutcome::Completed { .. }) => (),
        other => panic!("expected the re-crossing switch to complete, got: {other:?}"),
    }
    assert_eq!(*state.tip(), block3_tip, "the ledger follows the fork across the boundary");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
}

#[test]
fn a_switch_to_fork_across_an_epoch_transition_reuses_the_computed_rewards() {
    // 1. setup the ledger, right at the beginning of an epoch (with block2 below)
    let StateAcrossEpochBoundary { mut state, mock_store, boundary_slot, block_before, .. } =
        make_state_across_epoch_boundary();

    // Switch to a fork whose first block is still in epoch e. The rollback re-crosses the
    // boundary and turns the effective rewards back into computed ones. No new computation starts
    // for the fork: the snapshot of epoch e−1 is still the latest one, and the ledger retained
    // the rewards and the pool summaries computed from it. block4 replays the epoch transition
    // with these rewards:
    //
    // (a `debug_assert!` in `State::epoch_transition` fails this test if the rewards are computed
    // again while the ledger still holds them).
    //
    //             epoch e            ╎        epoch e+1
    //     -------------------------- ╎ --------------------------
    //     tip ─────── block1         ╎ block2         rolled back
    //                      │         ╎
    //                      └─ block3 ╎ block4         replayed
    let block3 = empty_block_at(boundary_slot - 1);
    let block4 = empty_block_at(boundary_slot + 1);
    let block4_tip = block4.point();
    let result = state.switch_to_fork(&block_before.point(), vec![block3, block4], &ArenaPool::new(1024, 0));

    match result {
        Ok(ForkSwitchOutcome::Completed { .. }) => (),
        other => panic!("expected the re-crossing switch to complete, got: {other:?}"),
    }
    assert_eq!(*state.tip(), block4_tip, "the ledger follows the fork across the boundary");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
}

#[test]
fn a_switch_to_fork_notifies_the_block_observer_when_a_snapshot_is_forced_during_the_replay() {
    let (_, boundary_slot) = epoch_and_boundary();
    let last_snapshot_opportunity =
        PREPROD_GLOBAL_PARAMETERS.epoch_length() - u64::from(PREPROD_GLOBAL_PARAMETERS.stability_window());

    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded_events = events.clone();
    let observers = LedgerObservers::new().on_block(move |event| {
        let event = match event {
            LedgerBlockEvent::Adopted(block) => ("adopted", block.point),
            LedgerBlockEvent::Undone(block) => ("undone", block.point),
        };
        recorded_events.lock().unwrap().push(event);
    });

    let mock_store = MockStore::new();
    let mut state = mock_store.make_state_with_tip_and_observers(boundary_slot - 3, observers);
    let block1 = empty_block_at(boundary_slot - 2);
    let block2 = empty_block_at(boundary_slot);
    roll_forward(&mut state, &block1);
    roll_forward(&mut state, &block2);
    events.lock().unwrap().clear();

    // Switch to a fork with one more block in epoch e, and a block at the last snapshot
    // opportunity (7·k/f slots) into epoch e+1. block4 forces the epoch transition to the stable
    // store, with the blocks of epoch e that are still volatile: block1, and block3 of the fork.
    //
    //             epoch e            ╎        epoch e+1
    //     -------------------------- ╎ ---------------------------
    //     tip ─────── block1         ╎ block2          rolled back
    //                      │         ╎
    //                      └─ block3 ╎ ── ... ── block4   replayed
    //                                   7·k/f ──┘
    //
    // block3 is no longer volatile at the end of the switch. The observer still sees it.
    let block3 = empty_block_at(boundary_slot - 1);
    let block4 = empty_block_at(boundary_slot + last_snapshot_opportunity);
    let (block3_tip, block4_tip) = (block3.point(), block4.point());
    let result = state.switch_to_fork(&block1.point(), vec![block3, block4], &ArenaPool::new(1024, 0));

    match result {
        Ok(ForkSwitchOutcome::Completed { .. }) => (),
        other => panic!("expected a completed switch, got: {other:?}"),
    }
    assert_eq!(
        mock_store.stable_points(),
        vec![block1.point(), block3_tip],
        "the blocks of epoch e were force-flushed to the stable store, oldest first"
    );
    assert_eq!(
        *events.lock().unwrap(),
        vec![("undone", block2.point()), ("adopted", block3_tip), ("adopted", block4_tip)],
        "the observer sees the replaced block, then the blocks of the fork in order"
    );
}

// DEFERRED FLUSH & MULTI-EPOCH INVARIANTS
// ----------------------------------------------------------------------------

#[test]
fn a_failed_switch_past_the_stability_window_does_not_flush_a_snapshot_and_restores_the_replaced_chain() {
    let StateAcrossEpochBoundary { mut state, mock_store, boundary_slot, block_before, block_after } =
        make_state_across_epoch_boundary();
    let last_snapshot_opportunity =
        PREPROD_GLOBAL_PARAMETERS.epoch_length() - u64::from(PREPROD_GLOBAL_PARAMETERS.stability_window());

    // Switch to a fork starting below the boundary, whose first block sits at the last snapshot
    // opportunity (7·k/f slots) into the new epoch, followed by an invalid block:
    //
    //             epoch e            ╎        epoch e+1
    //     -------------------------- ╎ -------------------------------------------
    //     tip ─────── block1         ╎ block2                          rolled back
    //                      │         ╎
    //                      └─────────╎ ── ... ── block3 ── block4 (invalid)  replayed
    //                                   7·k/f ──┘
    //
    // Epoch-transition flushes are deferred during fork replay, so block3 does not flush the
    // unstable tail or take a snapshot. When block4 fails, the pre-switch chain is fully restored.
    let block3 = empty_block_at(boundary_slot + last_snapshot_opportunity);
    let block4 = invalid_block_at(boundary_slot + last_snapshot_opportunity + 1);
    let block4_tip = block4.point();

    let result = state.switch_to_fork(&block_before.point(), vec![block3, block4], &ArenaPool::new(1024, 0));

    match result {
        Ok(ForkSwitchOutcome::Failed { failure }) => assert_eq!(failure.tip, block4_tip),
        other => panic!("expected a failed switch with full recovery, got: {other:?}"),
    }

    assert_eq!(*state.tip(), block_after.point(), "the pre-switch tip is restored");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");
}

/// A fork from the immutable tip whose first block opens the next epoch does not flush the epoch
/// transition until the entire fork has validated. An invalid block later on the fork therefore
/// leaves the stable store untouched and restores the replaced chain.
///
///                  epoch e                    │            epoch e+1
///  ───────────────────────────────────────────┼─────────────────────────────────────
///   stable   volatile (k blocks)              │
///   b-k-1 ── b-k ── … ── b-1                  │                  the replaced chain
///     │                                       │
///     └── fork ───────────────────────────────┼─ b ── b+1 ── …   the fork (k blocks)
///                                             │  ▲     ▲
///                                             │  │     └ invalid: the switch stops here
///                                             │  └ flush is deferred until the whole fork validates
#[test]
fn a_failed_switch_from_the_immutable_tip_across_an_epoch_boundary_does_not_flush_and_restores_the_replaced_chain() {
    let k = PREPROD_GLOBAL_PARAMETERS.consensus_security_param;
    let (epoch, boundary_slot) = epoch_and_boundary();

    let mock_store = MockStore::new();
    let cfg = mock_store.cfg.clone();
    let mut state = mock_store.make_state_with_tip(boundary_slot - k - 2);

    for slot in (boundary_slot - k - 1)..(boundary_slot - 1) {
        forward_to(&mut state, point(slot));
    }
    let original_tip = empty_block_at(boundary_slot - 1);
    roll_forward(&mut state, &original_tip);
    let immutable_tip = point(boundary_slot - k - 1);
    assert_eq!(mock_store.stable_points(), vec![immutable_tip], "the first block left the volatile window");

    let block1 = empty_block_at(boundary_slot);
    let block2 = invalid_block_at(boundary_slot + 1);
    let block2_tip = block2.point();
    let mut blocks = vec![block1, block2];
    blocks.extend((boundary_slot + 2..boundary_slot + k).map(empty_block_at));

    match state.switch_to_fork(&immutable_tip, blocks, &ArenaPool::new(1024, 0)) {
        Ok(ForkSwitchOutcome::Failed { failure }) => assert_eq!(failure.tip, block2_tip),
        other => panic!("expected a failed switch with full recovery, got: {other:?}"),
    }

    assert_eq!(*state.tip(), original_tip.point(), "the replaced chain tip is restored");
    assert_eq!(state.epoch(), epoch, "the ledger stays in the replaced chain's epoch");
    assert_eq!(
        RocksDBHistoricalStores::new(&cfg, 0).snapshots().expect("listing snapshots succeeds"),
        vec![epoch - 3, epoch - 2, epoch - 1],
        "no new snapshot was taken for the failed fork"
    );
}

#[test]
fn a_failed_switch_from_the_immutable_tip_after_snapshot_taken_restores_the_replaced_chain() {
    let (epoch, boundary_slot) = epoch_and_boundary();

    // Restart with `progress = Some(SnapshotTaken)` and snapshot `epoch` already on disk.
    let mock_store = MockStore::interrupted_at_snapshot_taken();
    let immutable_tip = point(boundary_slot - 5);
    let mut state = mock_store.make_state_on_start(boundary_slot - 5, &[epoch - 2, epoch - 1, epoch]);

    // Two volatile blocks in `epoch` before the boundary.
    let block1 = empty_block_at(boundary_slot - 4);
    let block2 = empty_block_at(boundary_slot - 3);
    roll_forward(&mut state, &block1);
    roll_forward(&mut state, &block2);

    // Fork from the immutable tip straight into `epoch + 1`, with an invalid second block.
    let fork1 = empty_block_at(boundary_slot);
    let fork2 = invalid_block_at(boundary_slot + 1);
    let fork2_tip = fork2.point();
    match state.switch_to_fork(&immutable_tip, vec![fork1, fork2], &ArenaPool::new(1024, 0)) {
        Ok(ForkSwitchOutcome::Failed { failure }) => assert_eq!(failure.tip, fork2_tip),
        other => panic!("expected a failed switch with full recovery, got: {other:?}"),
    }

    assert_eq!(*state.tip(), block2.point(), "the pre-switch tip is restored");
    assert_eq!(state.epoch(), epoch, "the pre-switch epoch is restored");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");

    // The restored chain can still cross into `epoch + 1` cleanly afterwards.
    let next_epoch_block = empty_block_at(boundary_slot + 2);
    roll_forward(&mut state, &next_epoch_block);
    assert_eq!(*state.tip(), next_epoch_block.point());
    assert_eq!(state.epoch(), epoch + 1);
}

#[test]
fn a_switch_to_fork_rejects_crossing_two_epoch_boundaries_and_restores_the_replaced_chain() {
    let (epoch, boundary_slot) = epoch_and_boundary();
    let epoch_length = PREPROD_GLOBAL_PARAMETERS.epoch_length();

    let mock_store = MockStore::new();
    let stable_tip = point(boundary_slot - 3);
    let mut state = mock_store.make_state_with_tip(boundary_slot - 3);

    let block1 = empty_block_at(boundary_slot - 2);
    roll_forward(&mut state, &block1);

    // A fork that crosses into `epoch + 1` and then tries to cross into `epoch + 2` in one switch.
    let in_next_epoch = empty_block_at(boundary_slot);
    let in_epoch_after_next = empty_block_at(boundary_slot + epoch_length);
    let err =
        match state.switch_to_fork(&stable_tip, vec![in_next_epoch, in_epoch_after_next], &ArenaPool::new(1024, 0)) {
            Ok(outcome) => panic!("expected multi-epoch fork switch to be rejected, got: {outcome:?}"),
            Err(err) => err,
        };
    assert!(
        matches!(
            err.downcast_ref::<StateError>(),
            Some(StateError::MultipleEpochTransitions { from, to }) if *from == epoch + 1 && *to == epoch + 2
        ),
        "unexpected error: {err:#}"
    );

    assert_eq!(*state.tip(), block1.point(), "the pre-switch tip is restored");
    assert_eq!(state.epoch(), epoch, "the pre-switch epoch is restored");
    assert!(mock_store.stable_points().is_empty(), "nothing reached the stable store");

    // The restored chain can still cross `epoch -> epoch + 1` normally afterwards.
    let next_block = empty_block_at(boundary_slot + 1);
    roll_forward(&mut state, &next_block);
    assert_eq!(*state.tip(), next_block.point());
    assert_eq!(state.epoch(), epoch + 1);
}

#[test]
fn a_completed_switch_from_the_immutable_tip_extending_across_an_epoch_boundary_flushes_before_applying_new_epoch_block()
 {
    let k = PREPROD_GLOBAL_PARAMETERS.consensus_security_param;
    let (epoch, boundary_slot) = epoch_and_boundary();

    let mock_store = MockStore::new();
    let cfg = mock_store.cfg.clone();
    let mut state = mock_store.make_state_with_tip(boundary_slot - k - 2);

    for slot in (boundary_slot - k - 1)..(boundary_slot - 1) {
        forward_to(&mut state, point(slot));
    }
    roll_forward(&mut state, &empty_block_at(boundary_slot - 1));
    let immutable_tip = point(boundary_slot - k - 1);
    assert_eq!(mock_store.stable_points(), vec![immutable_tip]);

    // A valid fork of `k + 1` blocks all in `epoch + 1`, rooted at `immutable_tip`.
    // Block `k + 1` evicts block 1 of `epoch + 1`, which requires flushing `epoch -> epoch + 1`
    // before persisting block 1 of `epoch + 1` to the stable store.
    let blocks: Vec<_> = (boundary_slot..=boundary_slot + k).map(empty_block_at).collect();
    let first_new_epoch_tip = blocks[0].point();
    let last_tip = blocks.last().expect("non-empty fork").point();

    match state.switch_to_fork(&immutable_tip, blocks, &ArenaPool::new(1024, 0)) {
        Ok(ForkSwitchOutcome::Completed { .. }) => (),
        other => panic!("expected a completed switch, got: {other:?}"),
    }

    assert_eq!(*state.tip(), last_tip);
    assert_eq!(state.epoch(), epoch + 1);
    assert_eq!(
        mock_store.stable_points(),
        vec![immutable_tip, first_new_epoch_tip],
        "only the evicted first block of epoch + 1 was persisted after flushing the transition"
    );
    assert_eq!(
        RocksDBHistoricalStores::new(&cfg, 0).snapshots().expect("listing snapshots succeeds"),
        vec![epoch - 2, epoch - 1, epoch],
        "the snapshot of the closing epoch was taken before persisting the new epoch block"
    );
}
