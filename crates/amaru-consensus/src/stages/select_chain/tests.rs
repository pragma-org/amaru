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

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use amaru_kernel::{BlockHeight, HeaderHash, Point, Slot};
use amaru_observability::{TraceContext, tracing::Level};
use amaru_ouroboros_traits::{StoreError, overriding_chain_store::OverridingChainStore};
use amaru_pure_stage::{
    Instant, assert_trace_contains,
    trace_buffer::{TerminationReason, TraceEntry},
};

use super::*;
use crate::stages::{
    select_chain::test_setup::{
        make_block_header, setup, setup_many, te_close_block_fetch_wait, te_close_header_forward,
        te_find_best_candidate, te_has_header, te_load_header, te_load_point, te_open_block_fetch_wait,
        te_record_block_pruned, te_record_block_valid, te_record_fork_started, te_record_header_abandoned,
        te_set_block_valid, te_unvalidated_ancestor_hashes, test_prep,
    },
    test_utils::{
        assert_trace_no_clock, start_in_era, te_clock_read, te_input, te_send, te_state, te_terminate, te_terminated,
    },
};

#[test]
fn test_tip_not_found() {
    let prep = test_prep();
    let state = prep.state.clone();
    // Point for h3 but store only has h0, h1 - not h3
    prep.store_headers(&[&prep.headers.h0, &prep.headers.h1]);
    let tip = prep.headers.h3.point();
    let parent = prep.headers.h2.point();

    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_terminate("sc-1"),
            te_terminated("sc-1", TerminationReason::Voluntary),
        ],
    );
    logs.assert_and_remove(Level::ERROR, &["chain.select_from_tip", "chain.header_not_found", r#"role="tip""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_already_validated_is_ignored() {
    // Concurrent startup recovery can mark a block valid after track_peers sent NewTip and
    // before select_chain processes it. Drop the tip; do not re-adopt or terminate.
    let prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.set_validity(prep.headers.h2.hash(), true);
    let tip = prep.headers.h2.point();
    let parent = prep.headers.h1.point();
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_close_header_forward("sc-1", tip.hash()),
            te_state("sc-1", &prep.state),
        ],
    );
    logs.assert_and_remove(
        Level::DEBUG,
        &["chain.select_from_tip", "chain.tip_ignored", r#"reason="already_validated""#],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_already_invalid_is_abandoned() {
    let prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.set_validity(prep.headers.h2.hash(), false);
    let tip = prep.headers.h2.point();
    let parent = prep.headers.h1.point();
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_clock_read("sc-1"),
            te_record_header_abandoned(
                "sc-1",
                tip.hash(),
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
            ),
            te_state("sc-1", &prep.state),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chain.select_from_tip", "chain.tip_ignored", r#"reason="already_invalid""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_already_tracked_is_noop() {
    let mut prep = test_prep();
    prep.store_headers(&prep.headers.main());
    let tip = prep.headers.h2.point();
    let parent = prep.headers.h1.point();
    prep.state.best_tip = Some(prep.headers.h2.clone());
    prep.state.tips = BTreeMap::from_iter([(
        tip.hash(),
        vec![prep.headers.h0.hash(), prep.headers.h1.hash(), prep.headers.h2.hash()],
    )]);
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_state("sc-1", &prep.state),
        ],
    );
    logs.assert_and_remove(
        Level::DEBUG,
        &["chain.select_from_tip", "chain.tip_ignored", r#"reason="already_tracked""#],
    )
    .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_extends_from_origin() {
    let prep = test_prep();
    prep.store_headers(&[&prep.headers.h0]);
    let tip = prep.headers.h0.point();
    let parent = Point::Origin;
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let expected = SelectChain {
        best_tip: Some(prep.header(tip.hash())),
        tips: BTreeMap::from_iter([(tip.hash(), vec![tip.hash()])]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_open_block_fetch_wait("sc-1", tip.hash()),
            te_close_block_fetch_wait("sc-1", tip.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(tip, parent)),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.tip_accepted", "from_origin"])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.best_tip_candidate", "better_chain"])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_extends_from_h1() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h1.clone());
    prep.store_headers(&prep.headers.main());
    let tip = prep.headers.h2.point();
    let parent = prep.headers.h1.point();
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let expected = SelectChain {
        best_tip: Some(prep.header(tip.hash())),
        tips: BTreeMap::from_iter([(
            tip.hash(),
            vec![prep.headers.h0.hash(), prep.headers.h1.hash(), prep.headers.h2.hash()],
        )]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_unvalidated_ancestor_hashes("sc-1", parent.hash()),
            te_open_block_fetch_wait("sc-1", tip.hash()),
            te_close_block_fetch_wait("sc-1", tip.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(tip, parent)),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.best_tip_candidate", "better_chain"])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="fork""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_h3_extends_with_anchor_at_h2() {
    let prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.set_anchor(prep.headers.h2.hash());
    let tip = prep.headers.h3.point();
    let parent = prep.headers.h2.point();
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let expected = SelectChain {
        best_tip: Some(prep.header(tip.hash())),
        tips: BTreeMap::from_iter([(tip.hash(), vec![prep.headers.h2.hash(), tip.hash()])]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_unvalidated_ancestor_hashes("sc-1", parent.hash()),
            te_open_block_fetch_wait("sc-1", tip.hash()),
            te_clock_read("sc-1"),
            te_record_fork_started(
                "sc-1",
                tip,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
            ),
            te_close_block_fetch_wait("sc-1", tip.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(tip, parent)),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.best_tip_candidate", "better_chain"])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="fork""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_h3_extends_with_best_chain_h3a() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3a.clone());
    prep.state.tips =
        BTreeMap::from_iter([(prep.headers.h3a.hash(), vec![prep.headers.h2a.hash(), prep.headers.h3a.hash()])]);
    prep.store_headers(&prep.headers.all());
    prep.set_anchor(prep.headers.h0.hash());
    let tip = prep.headers.h3.point();
    let parent = prep.headers.h2.point();
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let expected = SelectChain {
        best_tip: Some(prep.header(tip.hash())),
        tips: BTreeMap::from_iter([
            (
                tip.hash(),
                vec![prep.headers.h0.hash(), prep.headers.h1.hash(), prep.headers.h2.hash(), prep.headers.h3.hash()],
            ),
            (prep.headers.h3a.hash(), vec![prep.headers.h2a.hash(), prep.headers.h3a.hash()]),
        ]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_unvalidated_ancestor_hashes("sc-1", parent.hash()),
            te_open_block_fetch_wait("sc-1", tip.hash()),
            te_clock_read("sc-1"),
            te_record_fork_started(
                "sc-1",
                tip,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
            ),
            te_close_block_fetch_wait("sc-1", tip.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(tip, parent)),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.best_tip_candidate", "better_chain"])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="fork""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_h3a_extends_with_best_chain_h3() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips =
        BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()])]);
    prep.set_validity(prep.headers.h1.hash(), true);
    prep.store_headers(&prep.headers.all());
    prep.set_anchor(prep.headers.h0.hash());
    let tip = prep.headers.h3a.point();
    let parent = prep.headers.h2a.point();
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let expected = SelectChain {
        tips: BTreeMap::from_iter([
            (prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()]),
            (tip.hash(), vec![prep.headers.h2a.hash(), prep.headers.h3a.hash()]),
        ]),
        ..prep.state.clone()
    };

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_unvalidated_ancestor_hashes("sc-1", parent.hash()),
            te_close_header_forward("sc-1", tip.hash()),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.tip_accepted", r#"outcome="new_tip""#])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.tip_accepted", r#"outcome="fork""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_tip_h3a_extends_with_best_chain_h2() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h2.clone());
    prep.state.tips =
        BTreeMap::from_iter([(prep.headers.h2.hash(), vec![prep.headers.h1.hash(), prep.headers.h2.hash()])]);
    prep.store_headers(&prep.headers.all());
    prep.set_anchor(prep.headers.h1.hash());
    let tip = prep.headers.h3a.point();
    let parent = prep.headers.h2a.point();
    let msg = SelectChainMsg::tip_from_upstream(tip, parent);

    let expected = SelectChain {
        best_tip: Some(prep.header(tip.hash())),
        tips: BTreeMap::from_iter([
            (tip.hash(), vec![prep.headers.h1.hash(), prep.headers.h2a.hash(), prep.headers.h3a.hash()]),
            (prep.headers.h2.hash(), vec![prep.headers.h1.hash(), prep.headers.h2.hash()]),
        ]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_unvalidated_ancestor_hashes("sc-1", parent.hash()),
            te_open_block_fetch_wait("sc-1", tip.hash()),
            te_clock_read("sc-1"),
            te_record_fork_started(
                "sc-1",
                tip,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
            ),
            te_close_block_fetch_wait("sc-1", tip.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(tip, parent)),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chain.select_from_tip", "chain.best_tip_candidate", "better_chain"])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="fork""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_upstream_tip_depends_on_invalid_block() {
    let prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.set_validity(prep.headers.h1.hash(), false);
    prep.set_anchor(prep.headers.h0.hash());
    let tip = prep.headers.h3.point();
    let parent = prep.headers.h2.point();
    // Use the simulation clock as the reception time so the forward duration measured at
    // abandonment (which reads the same clock) is zero.
    let msg = SelectChainMsg::TipFromUpstream {
        tip,
        parent,
        trace_context: TraceContext::detached(),
        forward_context: TraceContext::detached(),
    };

    // Invalid chains are ignored: no send, best_tip stays Origin.
    let mut expected = SelectChain::new(prep.downstream.clone());
    expected.may_fetch_blocks = true;
    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", tip.hash(), true),
            te_unvalidated_ancestor_hashes("sc-1", parent.hash()),
            te_clock_read("sc-1"),
            te_record_header_abandoned(
                "sc-1",
                tip.hash(),
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
            ),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(
        Level::INFO,
        &["chain.select_from_tip", "chain.tip_ignored", r#"reason="invalid_ancestor""#],
    )
    .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_block_validation_result_valid() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips =
        BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()])]);
    prep.store_headers(&prep.headers.main());
    let tip = prep.headers.h2.point();
    let msg = SelectChainMsg::block_validation_result(tip, true, BlockHeight::from(0));

    let expected = SelectChain {
        tips: BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h3.hash()])]),
        ..prep.state.clone()
    };
    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_has_header("sc-1", tip.hash()),
            te_set_block_valid("sc-1", tip.hash(), true),
            te_clock_read("sc-1"),
            te_record_block_valid(
                "sc-1",
                tip.hash(),
                tip.block_height(),
                tip.slot(),
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
                false,
            ),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(
        Level::DEBUG,
        &["chain.select_from_block_validation", "chain.block_validated", "advanced=1"],
    )
    .assert_and_remove(
        Level::DEBUG,
        &["amaru::blockperf", "block.adopted", &format!(r#"header_hash="{}""#, tip.hash())],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_block_validation_result_invalid_best_tip_invalidated() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips =
        BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()])]);
    prep.store_headers(&prep.headers.main());
    prep.set_anchor(prep.headers.h0.parent_hash().unwrap_or(ORIGIN_HASH));
    prep.set_validity(prep.headers.h0.hash(), true);
    prep.set_validity(prep.headers.h1.hash(), true);
    prep.set_best_chain(prep.headers.h1.hash());
    let tip = prep.headers.h2.point();
    let msg = SelectChainMsg::block_validation_result(tip, false, BlockHeight::from(0));

    // Fallback uses get_anchor_hash; we set best_tip but tips stays empty (we don't reconstruct).
    let expected = SelectChain {
        best_tip: Some(prep.headers.h1.clone()),
        tips: BTreeMap::from_iter([(prep.headers.h1.hash(), vec![])]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };
    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_has_header("sc-1", tip.hash()),
            te_set_block_valid("sc-1", tip.hash(), false),
            te_find_best_candidate("sc-1"),
            te_load_header("sc-1", prep.headers.h1.hash(), false),
            te_load_point("sc-1", prep.headers.h0.hash()),
            te_unvalidated_ancestor_hashes("sc-1", prep.headers.h1.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(prep.headers.h1.point(), prep.headers.h0.point())),
            te_clock_read("sc-1"),
            te_record_block_pruned(
                "sc-1",
                prep.headers.h2.hash(),
                true,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
                false,
            ),
            te_record_block_pruned(
                "sc-1",
                prep.headers.h3.hash(),
                false,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
                false,
            ),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chain.select_from_block_validation", "chain.best_tip_invalidated"])
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search"])
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search", "visited=3", "visited=3"])
        .assert_and_remove(
            Level::DEBUG,
            &["chain.select_from_block_validation", r#"reason="previous_invalidated""#, "valid=false"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_block_validation_result_invalid_best_tip_invalidated_switch_fork() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips = BTreeMap::from_iter([
        (prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()]),
        (prep.headers.h3a.hash(), vec![prep.headers.h2a.hash(), prep.headers.h3a.hash()]),
    ]);
    prep.store_headers(&prep.headers.all());
    prep.set_anchor(prep.headers.h0.parent_hash().unwrap_or(ORIGIN_HASH));
    prep.set_validity(prep.headers.h0.hash(), true);
    prep.set_validity(prep.headers.h1.hash(), true);
    prep.set_best_chain(prep.headers.h1.hash());
    let tip = prep.headers.h2.point();
    let msg = SelectChainMsg::block_validation_result(tip, false, BlockHeight::from(0));

    // Fallback uses get_anchor_hash; we set best_tip but tips stays empty (we don't reconstruct).
    let expected = SelectChain {
        best_tip: Some(prep.headers.h3a.clone()),
        tips: BTreeMap::from_iter([(prep.headers.h3a.hash(), vec![prep.headers.h2a.hash(), prep.headers.h3a.hash()])]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };
    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_has_header("sc-1", tip.hash()),
            te_set_block_valid("sc-1", tip.hash(), false),
            te_find_best_candidate("sc-1"),
            te_load_header("sc-1", prep.headers.h3a.hash(), false),
            te_load_point("sc-1", prep.headers.h2a.hash()),
            te_unvalidated_ancestor_hashes("sc-1", prep.headers.h3a.hash()),
            te_close_block_fetch_wait("sc-1", prep.headers.h2a.hash()),
            te_close_block_fetch_wait("sc-1", prep.headers.h3a.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(prep.headers.h3a.point(), prep.headers.h2a.point())),
            te_clock_read("sc-1"),
            te_record_block_pruned(
                "sc-1",
                prep.headers.h2.hash(),
                true,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
                false,
            ),
            te_record_block_pruned(
                "sc-1",
                prep.headers.h3.hash(),
                false,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
                false,
            ),
            te_record_fork_started(
                "sc-1",
                prep.headers.h3a.point(),
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
            ),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chain.select_from_block_validation", "chain.best_tip_invalidated"])
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search"])
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search", "visited=5", "visited=5"])
        .assert_and_remove(
            Level::DEBUG,
            &["chain.select_from_block_validation", r#"reason="previous_invalidated""#, "valid=false"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_block_validation_result_invalid_removes_tips() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips = BTreeMap::from_iter([
        (prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()]),
        (prep.headers.h3a.hash(), vec![prep.headers.h2a.hash(), prep.headers.h3a.hash()]),
    ]);
    prep.store_headers(&prep.headers.all());
    prep.set_anchor(prep.headers.h0.hash());
    let tip = prep.headers.h2a.point();
    let msg = SelectChainMsg::block_validation_result(tip, false, BlockHeight::from(0));

    let expected = SelectChain {
        best_tip: Some(prep.headers.h3.clone()),
        tips: BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()])]),
        ..prep.state.clone()
    };
    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_has_header("sc-1", tip.hash()),
            te_set_block_valid("sc-1", tip.hash(), false),
            te_clock_read("sc-1"),
            te_record_block_pruned(
                "sc-1",
                prep.headers.h2a.hash(),
                true,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
                false,
            ),
            te_record_block_pruned(
                "sc-1",
                prep.headers.h3a.hash(),
                false,
                Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time),
                false,
            ),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::WARN, &["chain.select_from_block_validation", "chain.forks_removed"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_block_validation_result_invalid_for_unknown_hash() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.store_headers(&prep.headers.main());
    let unknown_hash = HeaderHash::from([99u8; 32]);
    let tip = Point::Specific(Slot::from(999), unknown_hash, BlockHeight::from(1));
    let msg = SelectChainMsg::block_validation_result(tip, false, BlockHeight::from(0));

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_has_header("sc-1", unknown_hash),
            te_terminate("sc-1"),
            te_terminated("sc-1", TerminationReason::Voluntary),
        ],
    );
    logs.assert_and_remove(
        Level::ERROR,
        &["chain.select_from_block_validation", "chain.header_not_found", r#"role="validation_target""#],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_fault_set_block_valid_returns_err_failed_to_store_block_validation_result() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips =
        BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()])]);
    prep.store_headers(&prep.headers.main());
    prep.store = Arc::new(
        OverridingChainStore::builder(prep.store)
            .with_set_block_valid(|_store, _hash, _valid| {
                Err(StoreError::WriteError { error: "injected fault".into() })
            })
            .build(),
    );
    let tip = prep.headers.h2.point();
    let msg = SelectChainMsg::block_validation_result(tip, true, BlockHeight::from(0));

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_has_header("sc-1", tip.hash()),
            te_set_block_valid("sc-1", tip.hash(), true),
            te_terminate("sc-1"),
            te_terminated("sc-1", TerminationReason::Voluntary),
        ],
    );
    logs.assert_and_remove(
        Level::ERROR,
        &["chain.select_from_block_validation", "chain.store_validation_failed", "injected fault"],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_startup_with_non_empty_store() {
    let mut prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.may_fetch_blocks = false;
    let msg = SelectChainMsg::fetch_next_from(Point::Origin);

    let (running, _guards, mut logs) = setup(&prep, msg.clone());
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg),
            te_load_header("sc-1", prep.headers.h3.hash(), false),
            te_load_point("sc-1", prep.headers.h2.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(prep.headers.h3.point(), prep.headers.h2.point())),
            te_state("sc-1", &prep.state),
        ],
    );
    logs.assert_and_remove(
        Level::DEBUG,
        &["chain.fetch_next", "chain.resume_fetch", r#"outcome="resume_from_best_tip""#],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

// ---------------------------------------------------------------------------
// New stage tests covering previously weak coverage areas
// ---------------------------------------------------------------------------

#[test]
fn test_fetch_next_from_resumes_best_candidate() {
    let mut prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.may_fetch_blocks = false;

    let msg = SelectChainMsg::fetch_next_from(prep.headers.h1.point());

    let (running, _guards, mut logs) = setup(&prep, msg.clone());

    assert_trace_contains(
        &running,
        &[
            te_input("sc-1", &msg).into(),
            te_load_header("sc-1", prep.headers.h3.hash(), false).into(),
            te_load_point("sc-1", prep.headers.h2.hash()).into(),
            te_send("sc-1", "downstream", NewBestTip::new(prep.headers.h3.point(), prep.headers.h2.point())).into(),
        ],
    );

    logs.assert_and_remove(
        Level::DEBUG,
        &["chain.fetch_next", "chain.resume_fetch", r#"outcome="resume_from_best_tip""#],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_fetch_next_from_enables_may_fetch_blocks() {
    let mut prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.may_fetch_blocks = false;

    // Asking for the current best tip point → just enable fetching
    let msg = SelectChainMsg::fetch_next_from(prep.headers.h3.point());

    let (running, _guards, mut logs) = setup(&prep, msg.clone());

    // Inspect the final state in the trace
    let final_state = running
        .trace_buffer()
        .lock()
        .iter_entries()
        .filter_map(|(_, e)| {
            if let TraceEntry::State { stage, state } = e {
                if stage.as_str() == "sc-1" { state.cast::<SelectChain>().ok() } else { None }
            } else {
                None
            }
        })
        .last()
        .expect("expected final state");

    assert!(final_state.may_fetch_blocks, "expected may_fetch_blocks to be enabled");

    logs.assert_and_remove(
        Level::DEBUG,
        &["chain.fetch_next", "chain.resume_fetch", r#"outcome="already_at_best_tip""#],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_last_best_tip_invalidated_falls_back_to_origin() {
    let mut prep = test_prep();
    prep.store_headers(&prep.headers.main());
    prep.set_anchor(prep.headers.h3.hash()); // Make h3 the anchor so that when it is invalidated, nothing is left
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips.insert(prep.headers.h3.hash(), vec![prep.headers.h3.hash()]);

    // Invalidate the last remaining best tip candidate (the anchor)
    let msg = SelectChainMsg::block_validation_result(prep.headers.h3.point(), false, BlockHeight::from(0));

    let (running, _guards, mut logs) = setup(&prep, msg.clone());

    assert_trace_contains(
        &running,
        &[
            te_input("sc-1", &msg).into(),
            te_has_header("sc-1", prep.headers.h3.hash()).into(),
            te_set_block_valid("sc-1", prep.headers.h3.hash(), false).into(),
        ],
    );

    logs.assert_and_remove(Level::INFO, &["chain.select_from_block_validation", "chain.best_tip_invalidated"])
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search"])
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search", "visited=1", "visited=1"])
        .assert_and_remove(
            Level::DEBUG,
            &["chain.select_from_block_validation", r#"reason="previous_invalidated""#, "valid=false"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_new_tip_after_pruning_restores_pending_block_validations() {
    let mut prep = test_prep();
    // The invalid h3a first prunes the h2a/h3a branch.
    // Then a new header h3b with parent h2a re-tracks it, proving that pruning does not
    // leave any state behind that would prevent the branch from being adopted again.
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips = BTreeMap::from_iter([
        (prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()]),
        (prep.headers.h3a.hash(), vec![prep.headers.h2a.hash(), prep.headers.h3a.hash()]),
    ]);
    let h3b = make_block_header(4, 12, Some(prep.headers.h2a.hash()));
    prep.store_headers(&prep.headers.all());
    prep.store_headers(&[&h3b]);
    prep.set_anchor(prep.headers.h0.hash());
    prep.set_validity(prep.headers.h0.hash(), true);
    prep.set_validity(prep.headers.h1.hash(), true);

    let invalid = SelectChainMsg::block_validation_result(prep.headers.h3a.point(), false, BlockHeight::from(0));
    let new_tip = SelectChainMsg::tip_from_upstream(h3b.point(), prep.headers.h2a.point());

    let after_prune = SelectChain {
        tips: BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()])]),
        ..prep.state.clone()
    };
    let expected = SelectChain {
        tips: BTreeMap::from_iter([
            (prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()]),
            (h3b.hash(), vec![prep.headers.h2a.hash(), h3b.hash()]),
        ]),
        ..prep.state.clone()
    };

    let now = Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time);
    let (running, _guards, mut logs) = setup_many(&prep, vec![invalid.clone(), new_tip.clone()]);
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &invalid),
            te_has_header("sc-1", prep.headers.h3a.hash()),
            te_set_block_valid("sc-1", prep.headers.h3a.hash(), false),
            te_clock_read("sc-1"),
            te_record_block_pruned("sc-1", prep.headers.h2a.hash(), false, now, false),
            te_record_block_pruned("sc-1", prep.headers.h3a.hash(), true, now, false),
            te_state("sc-1", &after_prune),
            te_input("sc-1", &new_tip),
            te_load_header("sc-1", h3b.hash(), true),
            te_unvalidated_ancestor_hashes("sc-1", prep.headers.h2a.hash()),
            te_close_header_forward("sc-1", h3b.hash()),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::WARN, &["chain.select_from_block_validation", "chain.forks_removed"])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="new_tip""#])
        .assert_and_remove(Level::DEBUG, &["chain.select_from_tip", r#"outcome="fork""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_invalid_block_validation_result_invalidates_best_tip_and_trims_the_branch() {
    let mut prep = test_prep();
    prep.state.best_tip = Some(prep.headers.h3.clone());
    prep.state.tips =
        BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h2.hash(), prep.headers.h3.hash()])]);
    prep.store_headers(&prep.headers.main());
    prep.set_anchor(prep.headers.h0.parent_hash().unwrap_or(ORIGIN_HASH));
    prep.set_validity(prep.headers.h0.hash(), true);
    prep.set_validity(prep.headers.h1.hash(), true);
    prep.set_best_chain(prep.headers.h1.hash());

    // h2 is validated but not h3
    let tip = prep.headers.h3.point();
    let msg1 = SelectChainMsg::block_validation_result(prep.headers.h2.point(), true, BlockHeight::from(0));
    let msg2 = SelectChainMsg::block_validation_result(tip, false, BlockHeight::from(0));

    // Validating h2 drains it from the pending list; h3 is still awaiting its result.
    let after_h2_valid = SelectChain {
        tips: BTreeMap::from_iter([(prep.headers.h3.hash(), vec![prep.headers.h3.hash()])]),
        ..prep.state.clone()
    };
    // After the invalidation of h3, the best tip falls back to h2
    let expected = SelectChain {
        best_tip: Some(prep.headers.h2.clone()),
        tips: BTreeMap::from_iter([(prep.headers.h2.hash(), vec![])]),
        may_fetch_blocks: false,
        ..prep.state.clone()
    };

    let now = Instant::at_offset(Duration::from_secs(10), start_in_era().relative_time);
    let (running, _guards, mut logs) = setup_many(&prep, vec![msg1.clone(), msg2.clone()]);
    assert_trace_no_clock(
        &running,
        &[
            te_state("sc-1", &prep.state),
            te_input("sc-1", &msg1),
            te_has_header("sc-1", prep.headers.h2.hash()),
            te_set_block_valid("sc-1", prep.headers.h2.hash(), true),
            te_clock_read("sc-1"),
            te_record_block_valid(
                "sc-1",
                prep.headers.h2.hash(),
                prep.headers.h2.block_height(),
                prep.headers.h2.point().slot(),
                now,
                false,
            ),
            te_state("sc-1", &after_h2_valid),
            te_input("sc-1", &msg2),
            te_has_header("sc-1", tip.hash()),
            te_set_block_valid("sc-1", tip.hash(), false),
            te_find_best_candidate("sc-1"),
            te_load_header("sc-1", prep.headers.h2.hash(), false),
            te_load_point("sc-1", prep.headers.h1.hash()),
            te_unvalidated_ancestor_hashes("sc-1", prep.headers.h2.hash()),
            te_send("sc-1", "downstream", NewBestTip::new(prep.headers.h2.point(), prep.headers.h1.point())),
            te_clock_read("sc-1"),
            te_record_block_pruned("sc-1", prep.headers.h3.hash(), true, now, false),
            te_state("sc-1", &expected),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chain.select_from_block_validation", "chain.best_tip_invalidated"])
        .assert_and_remove(
            Level::DEBUG,
            &["chain.select_from_block_validation", "advanced=1", "syncing=false", "valid=true"],
        )
        .assert_and_remove(
            Level::DEBUG,
            &["amaru::blockperf", "block.adopted", &format!(r#"header_hash="{}""#, prep.headers.h2.hash())],
        )
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search"])
        .assert_and_remove(Level::DEBUG, &["best_tip_candidate.search", "visited=4", "visited=4"])
        .assert_and_remove(
            Level::DEBUG,
            &["chain.select_from_block_validation", r#"reason="previous_invalidated""#, "valid=false"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[cfg(test)]
mod best_tip_from_store_tests {
    use std::sync::Arc;

    use amaru_kernel::{
        Header, HeaderHash, IsHeader, ORIGIN_HASH, any_headers_chain, any_headers_chain_with_root, make_header,
        utils::tests::run_strategy,
    };
    use amaru_ouroboros::{ChainStore, in_memory_chain_store::InMemoryChainStore};

    use crate::effects::find_best_candidate;

    #[test]
    fn falls_back_to_best_chain_when_descendant_has_invalid_ancestry() {
        let chain = run_strategy(any_headers_chain(4));
        let [a, b, c, d] = chain.try_into().unwrap();

        let store: Arc<dyn ChainStore> = Arc::new(InMemoryChainStore::default());
        for header in [&a, &b, &c, &d] {
            store.store_header(header).unwrap();
        }
        store.set_anchor_point(&a.point()).unwrap();
        for header in [&a, &b] {
            store.roll_forward_chain(&header.point()).unwrap();
        }
        store.set_block_valid(&b.hash(), true).unwrap();
        store.set_block_valid(&c.hash(), false).unwrap();

        let candidate = run_best_tip_from_store(store.as_ref());
        assert_eq!(candidate, Some((b, vec![])));
    }

    #[test]
    fn keeps_candidate_with_valid_ancestry() {
        let chain = run_strategy(any_headers_chain(4));
        let [a, b, c, d] = chain.try_into().unwrap();

        let store: Arc<dyn ChainStore> = Arc::new(InMemoryChainStore::default());
        for header in [&a, &b, &c, &d] {
            store.store_header(header).unwrap();
        }
        store.set_anchor_point(&a.point()).unwrap();
        for header in [&a, &b] {
            store.roll_forward_chain(&header.point()).unwrap();
        }
        store.set_block_valid(&b.hash(), true).unwrap();
        let d_hash = d.hash();

        let candidate = run_best_tip_from_store(store.as_ref());
        assert_eq!(candidate, Some((d, vec![c.hash(), d_hash])));
    }

    #[test]
    fn falls_back_to_valid_candidate_when_best_candidate_has_invalid_ancestry() {
        let store: Arc<dyn ChainStore> = Arc::new(InMemoryChainStore::default());

        // a -- b -- c (invalid) -- d
        //       \
        //        e
        let chain = run_strategy(any_headers_chain(2));
        let [a, b] = chain.try_into().unwrap();
        let invalid_branch = run_strategy(any_headers_chain_with_root(2, b.point()));
        let [c, d] = invalid_branch.try_into().unwrap();
        let e = make_header(3, c.slot().as_u64() + 10, Some(b.hash()));

        for header in [&a, &b, &c, &d, &e] {
            store.store_header(header).unwrap();
        }
        store.set_anchor_point(&a.point()).unwrap();
        for header in [&a, &b] {
            store.roll_forward_chain(&header.point()).unwrap();
        }
        store.set_block_valid(&b.hash(), true).unwrap();
        store.set_block_valid(&c.hash(), false).unwrap();

        let candidate = run_best_tip_from_store(store.as_ref());
        assert_eq!(candidate, Some((e.clone(), vec![e.hash()])));
    }

    #[test]
    fn returns_the_best_chain_tip_when_it_has_no_descendants() {
        let chain = run_strategy(any_headers_chain(2));
        let [a, b] = chain.clone().try_into().unwrap();

        let store: Arc<dyn ChainStore> = Arc::new(InMemoryChainStore::default());
        for header in [&a, &b] {
            store.store_header(header).unwrap();
            store.roll_forward_chain(&header.point()).unwrap();
        }
        store.set_anchor_point(&a.point()).unwrap();
        store.set_block_valid(&a.hash(), true).unwrap();
        store.set_block_valid(&b.hash(), true).unwrap();

        let candidate = run_best_tip_from_store(store.as_ref());
        assert_eq!(candidate, Some((b, vec![])));
    }

    // HELPERS

    fn run_best_tip_from_store(store: &dyn ChainStore) -> Option<(Header, Vec<HeaderHash>)> {
        let cand = find_best_candidate(store).unwrap();
        if cand == ORIGIN_HASH {
            None
        } else {
            let header = store.load_header(&cand).unwrap();
            let (to_validate, valid) = store.unvalidated_ancestor_hashes(cand);
            assert!(valid);
            Some((header, to_validate))
        }
    }
}

/// Traditional unit tests for `cmp_tip` (outside the simulation stage harness).
///
/// These tests construct headers directly (which are not valid for consensus)
/// because we need fine control over `op_cert_seq` and the VRF output to
/// exercise all branches of `cmp_tip`.
#[cfg(test)]
mod cmp_tip_unit_tests {
    use std::cmp::Ordering;

    use amaru_kernel::{
        Bytes, ConwayHeaderBody, Hasher, Header, HeaderBody, HeaderHash, IsHeader, KesPeriod, OperationalCert,
        ProtocolVersion, ToVersionedCbor, VrfCert, cardano::fixed_bytes::FixedBytes, size::BLOCK_BODY, vrf,
    };

    fn make_test_header(
        block_number: u64,
        slot: u64,
        prev_hash: Option<HeaderHash>,
        op_cert_seq: u64,
        vrf: &[u8],
    ) -> Header {
        let block_hash = Hasher::<{ BLOCK_BODY * 8 }>::hash(&vec![block_number, slot].encode_versioned_default());
        Header::new(
            HeaderBody::Conway(ConwayHeaderBody {
                block_number,
                slot,
                prev_hash,
                issuer_verification_key: FixedBytes::zeroes(),
                vrf_verification_key: vrf::PublicKey::zeroes(),
                vrf_result: VrfCert { output: Bytes::from(vrf.to_vec()), proof: FixedBytes::zeroes() },
                block_body_size: 0,
                block_body_hash: block_hash,
                operational_cert: OperationalCert {
                    operational_cert_kes_verification_key: FixedBytes::zeroes(),
                    operational_cert_sequence_number: op_cert_seq,
                    operational_cert_kes_period: KesPeriod::from(0),
                    operational_cert_sigma: FixedBytes::zeroes(),
                },
                protocol_version: ProtocolVersion::new(1, 2),
            }),
            FixedBytes::zeroes(),
        )
    }

    fn make_h(height: u64, slot: u64, opcert: u64, vrf: u8) -> Header {
        make_test_header(height, slot, None, opcert, &[vrf; 64])
    }

    #[test]
    fn test_both_none() {
        assert_eq!(super::cmp_tip(None, None), Ordering::Equal);
    }

    #[test]
    fn test_none_vs_some() {
        let a = make_h(1, 1, 0, 0);
        assert_eq!(super::cmp_tip(None, Some(&a)), Ordering::Less);
        assert_eq!(super::cmp_tip(Some(&a), None), Ordering::Greater);
    }

    #[test]
    fn test_height_wins() {
        let taller = make_h(10, 100, 0, 0);
        let shorter = make_h(5, 200, 0, 0);
        assert_eq!(super::cmp_tip(Some(&taller), Some(&shorter)), Ordering::Greater);
        assert_eq!(super::cmp_tip(Some(&shorter), Some(&taller)), Ordering::Less);
    }

    #[test]
    fn test_same_height_higher_opcert_wins() {
        let higher = make_h(5, 10, 42, 0);
        let lower = make_h(5, 10, 7, 0);
        assert_eq!(super::cmp_tip(Some(&higher), Some(&lower)), Ordering::Greater);
        assert_eq!(super::cmp_tip(Some(&lower), Some(&higher)), Ordering::Less);
    }

    #[test]
    fn test_same_height_same_opcert_equal() {
        let a = make_h(5, 10, 42, 0);
        let b = make_h(5, 10, 42, 0);
        assert_eq!(super::cmp_tip(Some(&a), Some(&b)), Ordering::Equal);
    }

    #[test]
    fn test_same_height_different_vrf_slot_diff_4() {
        // slot distance = 4 <= 5 → VRF decides (lower VRF wins)
        let a = make_h(5, 10, 0, 5); // lower VRF output
        let b = make_h(5, 14, 0, 10); // higher VRF output, distance 4
        assert_eq!(super::cmp_tip(Some(&a), Some(&b)), Ordering::Greater);
        assert_eq!(super::cmp_tip(Some(&b), Some(&a)), Ordering::Less);
    }

    #[test]
    fn test_same_height_different_vrf_slot_diff_5() {
        // slot distance = 5 <= 5 → VRF decides
        let a = make_h(5, 10, 0, 5);
        let b = make_h(5, 15, 0, 10);
        assert_eq!(super::cmp_tip(Some(&a), Some(&b)), Ordering::Greater);
        assert_eq!(super::cmp_tip(Some(&b), Some(&a)), Ordering::Less);
    }

    #[test]
    fn test_same_height_vrf_output_decides_not_the_leader_value() {
        // The VRF outputs of two blocks forged in preview slot 128008843 at the same height.
        // `lower_output` is the one that stayed on chain; `lower_leader` has the lower leader value.
        let lower_output = make_test_header(
            5,
            10,
            None,
            0,
            &hex::decode(
                "4a56fefa327af1504f7ba8e78c3304fdfb1814fe1f971fc784ef812518f7d685\
                 f2d0d49d21f2333ce64113ac75dbfb48588ae91c77bc90ee4c63f2914d26d4d6",
            )
            .unwrap(),
        );
        let lower_leader = make_test_header(
            5,
            10,
            None,
            0,
            &hex::decode(
                "63305a5fea4f93168652ed1127dd1e2901e40e2f01adc7d84e4ceea469b38340\
                 41a83de95172914b38c4c49887ade1e124e93c85074f868b059642816de8e969",
            )
            .unwrap(),
        );
        let leader = |header: &Header| vrf::Derivation::Leader.derive_tagged_vrf_output(header.vrf_output());
        assert!(leader(&lower_leader) < leader(&lower_output));
        assert_eq!(super::cmp_tip(Some(&lower_output), Some(&lower_leader)), Ordering::Greater);
        assert_eq!(super::cmp_tip(Some(&lower_leader), Some(&lower_output)), Ordering::Less);
    }

    #[test]
    fn test_same_height_different_vrf_slot_diff_6() {
        // slot distance = 6 > 5 → Equal, even with different VRF
        let a = make_h(5, 10, 0, 10);
        let b = make_h(5, 16, 0, 5);
        assert_eq!(super::cmp_tip(Some(&a), Some(&b)), Ordering::Equal);
    }

    #[test]
    fn test_same_height_opcert_takes_precedence_when_vrf_outputs_match() {
        // When VRF outputs are identical, opcert wins regardless of slot distance
        let higher_opcert = make_h(5, 10, 100, 42);
        let lower_opcert = make_h(5, 100, 50, 42);
        assert_eq!(super::cmp_tip(Some(&higher_opcert), Some(&lower_opcert)), Ordering::Greater);
        assert_eq!(super::cmp_tip(Some(&lower_opcert), Some(&higher_opcert)), Ordering::Less);
    }
}
