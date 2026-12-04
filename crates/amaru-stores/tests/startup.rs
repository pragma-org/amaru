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

//! Tests for the ledger state right after the node starts.

use crate::{MockStore, assert_publishes, empty_block_at, epoch_and_boundary, point, roll_forward};

#[test]
fn the_first_block_after_a_start_can_cross_the_epoch_boundary() {
    let (epoch, boundary_slot) = epoch_and_boundary();

    // Initialize the ledger
    //
    // The initial tip is the last block of epoch e and the next block is the first block of epoch e+1:
    //
    //             epoch e                       ╎   epoch e+1
    //     ------------------------------------- ╎ -------------
    //    initial tip                            ╎ block
    //     slots              3·k/f   b−1        ╎ b
    let initial_tip = boundary_slot - 1;
    let mut state =
        MockStore::new().make_state_with_tip_and_snapshots(boundary_slot - 1, &[epoch - 3, epoch - 2, epoch - 1]);
    // start the computations for epoch e-1
    state.start_computations().unwrap();
    assert_eq!(*state.tip(), point(initial_tip), "sanity check for the state tip");

    // Roll forward a block to trigger the epoch transition from e to e+1.
    // This requires the rewards computed from the snapshots of e−1 and e−3.
    // This computation was done at startup with `start_computations`
    let block = empty_block_at(boundary_slot);
    roll_forward(&mut state, &block);
    assert_eq!(*state.tip(), block.point());
}

#[test]
fn a_restart_on_a_unflushed_transition_finalizes_the_epoch_and_starts_the_computation_on_the_next_block() {
    let (epoch, boundary_slot) = epoch_and_boundary();

    // The node stopped in the transition out of epoch e, after the stable store took the snapshot
    // of e, but before the end of the transition. The next block is the first block of epoch e+1,
    // so it resumes that transition:
    //
    //             epoch e                       ╎   epoch e+1
    //     ------------------------------------- ╎ -------------
    //    initial tip, snapshot of e             ╎ block
    //     slots                      b−1        ╎ b
    let mock_store = MockStore::interrupted_at_snapshot_taken();
    let mut state = mock_store.make_state_on_start(boundary_slot - 1, &[epoch - 2, epoch - 1, epoch]);
    assert_eq!(state.most_recent_snapshot(), epoch, "sanity check for the state snapshot");

    // On a restart, the start_computations method is always called. In this case it can't start
    // the computations because the epoch transition hasn't been fully flushed.
    state.start_computations().unwrap();
    let summaries = state.pool_summaries();
    assert_eq!(summaries.max_epoch(), epoch - 1);

    // No computation needs to run before this transition: its ratification uses the stake
    // distribution retrieved at start-up from the snapshot. The block ends the transition without
    // a new snapshot, then the computations start and provide the summaries for epoch e.
    let block = empty_block_at(boundary_slot);
    roll_forward(&mut state, &block);
    assert_eq!(*state.tip(), block.point());
    assert_eq!(state.most_recent_snapshot(), epoch);
    assert_publishes(&summaries, epoch);
}

#[test]
fn a_restart_after_a_flushed_epoch_transition() {
    let (epoch, boundary_slot) = epoch_and_boundary();

    // The node stopped right after the flush of the epoch transition, with a stable tip still in the
    // epoch of the latest snapshot. The ledger is in epoch e+1, without a block of that epoch:
    //
    //             epoch e                       ╎   epoch e+1
    //     ------------------------------------- ╎ -------------
    //    initial tip, snapshot of e             ╎ ledger epoch
    //     slots                      b−1        ╎ b
    //
    // Calling start_computations effectively can start the computation of the summaries for epoch e.
    let mock_store = MockStore::new();
    let mut state = mock_store.make_state_on_start(boundary_slot - 1, &[epoch - 2, epoch - 1, epoch]);
    let summaries = state.pool_summaries();
    assert_eq!(summaries.max_epoch(), epoch - 1);

    state.start_computations().unwrap();
    assert_publishes(&summaries, epoch);
}
