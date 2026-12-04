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

//! Tests for the stake distribution that a header waits for.
//!
//! A header of epoch e+1 needs the stake distribution that the ledger computes during epoch e.
//! Usually the computation starts with the snapshot of epoch e−1, once k blocks follow the epoch
//! boundary, or with a block 3·k/f slots into epoch e. Without such a block, the consensus asks
//! the ledger to take the snapshot and start the computation.

use amaru_kernel::Slot;

use crate::{StateAcrossEpochBoundary, assert_publishes, epoch_of, make_state_across_epoch_boundary};

const EPOCH_LENGTH: u64 = 432_000;

#[test]
fn a_request_for_the_next_epoch_takes_the_snapshot_and_starts_the_computation() {
    // The tip is the first block of epoch e. The epoch transition waits: epoch e-1 still has
    // volatile blocks, and the tip is before the stability window (3·k/f slots). A header of
    // epoch e+1 waits for the stake distribution of epoch e-1:
    //
    //             epoch e-1          ╎   epoch e     ╎   epoch e+1
    //     -------------------------- ╎ ------------- ╎ -------------
    //     stable ──── block          ╎ tip           ╎ header
    let StateAcrossEpochBoundary { mut state, boundary_slot, .. } = make_state_across_epoch_boundary();
    let epoch = epoch_of(boundary_slot);
    let epoch_minus_one = epoch - 1;
    let epoch_minus_two = epoch - 2;
    let summaries = state.pool_summaries();
    // for now we only have the pool summaries for e-2, in order to verify the headers for e
    assert_publishes(&summaries, epoch_minus_two);

    // if a header arrives in e+1, a snapshot is taken (even if the chain is sparse)
    // and the summaries for e-1 are computed in order to verify that header
    let slot_in_epoch_plus_one = Slot::from(boundary_slot + EPOCH_LENGTH + 10);
    state.request_pool_summaries(slot_in_epoch_plus_one).unwrap();
    assert_publishes(&summaries, epoch_minus_one);
}
