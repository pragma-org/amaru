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

use std::sync::Weak;

use amaru_kernel::PREPROD_GLOBAL_PARAMETERS;
use amaru_ouroboros_traits::ForkSwitchOutcome;
use amaru_uplc::arena_pool::ArenaPool;

use crate::{StateAcrossEpochBoundary, empty_block_at, epoch_of, make_state_across_epoch_boundary, roll_forward};

#[test]
fn the_ratification_distribution_is_released_when_the_epoch_transition_becomes_stable() {
    let StateAcrossEpochBoundary { mut state, boundary_slot, block_before, .. } = make_state_across_epoch_boundary();
    let closing_epoch = epoch_of(block_before.slot_or_default().into());
    let distribution = state.retained_stake_distribution().unwrap();
    assert_eq!(distribution.upgrade().unwrap().epoch, closing_epoch - 1);

    for offset in 1..=PREPROD_GLOBAL_PARAMETERS.consensus_security_param {
        roll_forward(&mut state, &empty_block_at(boundary_slot + offset));
    }

    assert_eq!(state.most_recent_snapshot(), closing_epoch);
    assert!(distribution.upgrade().is_none(), "the stable transition no longer needs the full distribution");
}

#[test]
fn a_fork_that_crosses_the_epoch_boundary_again_reuses_the_ratification_distribution() {
    let StateAcrossEpochBoundary { mut state, boundary_slot, block_before, .. } = make_state_across_epoch_boundary();
    let distribution = state.retained_stake_distribution().unwrap();

    // The fork goes back into epoch e, then crosses the boundary again. Its ratification needs
    // the same distribution, which comes from a final snapshot: the ledger does not compute it again.
    //
    //             epoch e            ╎        epoch e+1
    //     -------------------------- ╎ --------------------------
    //     fragment ── block1         ╎ block2         rolled back
    //                      │         ╎
    //                      └─ block3 ╎ block4         replayed
    let blocks = vec![empty_block_at(boundary_slot - 1), empty_block_at(boundary_slot + 1)];
    match state.switch_to_fork(&block_before.point(), blocks, &ArenaPool::new(1024, 0)) {
        Ok(ForkSwitchOutcome::Completed { .. }) => (),
        other => panic!("expected the re-crossing switch to complete, got: {other:?}"),
    }

    let retained = state.retained_stake_distribution().unwrap();
    assert!(Weak::ptr_eq(&distribution, &retained), "the replayed transition reuses the same distribution");
    assert!(retained.upgrade().is_some(), "the transition is still volatile, so the distribution is kept");
}
