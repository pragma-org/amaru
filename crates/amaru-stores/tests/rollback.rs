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

//! Tests for ledger `State` rollback against the RocksDB store backend.
//! Those tests isolates the checks made on the rollback point.

use amaru_kernel::Hash;
use amaru_ledger::state::BackwardError;

use crate::{assert_no_rollback_to, forward_to, make_state_with_tip, point, point_with_hash};

/// The slot of the stable tip, inside epoch 163. The volatile blocks of the tests follow it.
const TIP: u64 = 69_200_000;

#[test]
fn rollback_before_volatile_front_is_rejected() {
    let mut state = make_state_with_tip(TIP);
    forward_to(&mut state, point(TIP + 100));
    forward_to(&mut state, point(TIP + 200));

    let to = point(TIP + 50);

    assert_no_rollback_to(&mut state, &to, |err| {
        assert!(matches!(err, BackwardError::UnknownRollbackPoint { .. } if err.rollback_point() == to))
    });

    assert_eq!(*state.tip(), point(TIP + 200), "tip is unchanged after a rejected rollback");
}

#[test]
fn rollback_within_volatile_but_unknown_hash_is_rejected() {
    let mut state = make_state_with_tip(TIP);
    let point1 = point_with_hash(TIP + 100, Hash::new([1u8; 32]));
    let point2 = point_with_hash(TIP + 200, Hash::new([2u8; 32]));
    forward_to(&mut state, point1);
    forward_to(&mut state, point2);

    let to = point_with_hash(TIP + 100, Hash::new([3u8; 32]));
    assert_no_rollback_to(&mut state, &to, |err| {
        assert!(
            matches!(err, BackwardError::UnknownRollbackPoint { .. } if err.rollback_point() == to),
            "expected an UnknownRollbackPoint error for {to:?}, got: {err:?}"
        )
    });

    assert_eq!(*state.tip(), point2, "tip is unchanged after a rejected rollback");
}

#[test]
fn rollback_within_volatile_but_unknown_slot_is_rejected() {
    let mut state = make_state_with_tip(TIP);
    forward_to(&mut state, point(TIP + 100));
    forward_to(&mut state, point(TIP + 200));

    let to = point(TIP + 150);

    assert_no_rollback_to(&mut state, &to, |err| {
        assert!(matches!(err, BackwardError::UnknownRollbackPoint { .. } if err.rollback_point() == to))
    });

    assert_eq!(*state.tip(), point(TIP + 200), "tip is unchanged after a rejected rollback");
}

#[test]
fn rollback_after_volatile_front_is_rejected() {
    let mut state = make_state_with_tip(TIP);
    forward_to(&mut state, point(TIP + 100));

    let to = point(TIP + 101);

    assert_no_rollback_to(&mut state, &to, |err| {
        assert!(matches!(err, BackwardError::RollbackPointInFuture { .. } if err.rollback_point() == to))
    });

    assert_eq!(*state.tip(), point(TIP + 100), "tip is unchanged after a rejected rollback");
}
