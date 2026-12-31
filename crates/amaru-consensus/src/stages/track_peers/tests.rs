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

use std::{self, slice, time::Duration};

use amaru_kernel::{
    BlockHeight, Epoch, EraHistory, EraName, Header, HeaderHash, IsHeader, Peer, Point, Slot,
    make_header_with_op_cert_seq, num::CheckedSub,
};
use amaru_observability::tracing::Level;
use amaru_ouroboros::ConnectionId;
use amaru_ouroboros_traits::{Nonces, has_stake_distribution::GetPoolError};
use amaru_protocols::{
    chainsync::{self, ChainSyncInitiatorMsg, HeaderContent, InitiatorMessage, InitiatorMessage::RequestNext},
    store_effects::GetBestChainTipEffect,
};
use amaru_pure_stage::{
    Instant, assert_trace_contains, assert_trace_does_not_contain, assert_trace_no_clock,
    simulation::running::OverrideResult, tm_send,
};

use crate::{
    consensus_mode::{Behind, ChainLagMonitor, PromptingHeader, tip_lateness},
    effects::{MaxStakeEpochEffect, ValidateHeaderEffect, VolatileTipEffect},
    errors::ConsensusError,
    stages::{
        peer_selection::PeerSelectionMsg,
        test_utils::{Logs, start_in_era, te_clock_read, te_input, te_send, te_state, tm_state},
        track_peers::{
            TrackPeers, TrackPeersMsg,
            test_setup::{
                SIM_INITIAL_CLOCK_SECS, TestPrep, build_store, build_store_with_nonces, ledger_recheck_schedule_id,
                make_block_header, new_tip, setup, setup_base, setup_base_through_one_timer,
                setup_with_ledger_tip_until_sleeping, slot_start_to_header_micros, te_clear_peer_availability,
                te_clock_suspend, te_get_best_chain_tip, te_get_nonces, te_header_rejected, te_load_header,
                te_load_point, te_max_stake_epoch, te_record_header_announcement, te_record_rollback,
                te_record_uninteresting, te_schedule, te_store_validated_header, te_sync_adoption_is_fast,
                te_validate_header, test_prep, test_prep_with_max_peer_lead, tm_max_stake_epoch, tm_volatile_tip,
            },
        },
    },
    store::NoncesError,
    validate_header::ValidateHeaderError,
};

#[test]
fn test_new_peer() {
    let prep = test_prep();
    let state = prep.state.clone();
    let peer = Peer::for_test(3001);
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::Initialize,
    });

    let mut expected = state.clone();
    expected.record_connecting(peer, prep.conn_id);

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[te_state("tp-1", &state).into(), te_input("tp-1", &msg).into(), te_state("tp-1", &expected).into()],
    );
    logs.assert_and_remove(Level::INFO, &["chainsync.initialized"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_initialize_resets_established_session() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let header = &prep.headers[1];
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, Point::Origin, Point::Origin);
    state.push_deferred_for_tests(peer, prep.conn_id, prep.handler.clone(), header.clone(), header.point());
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::Initialize,
    });

    let mut expected = prep.state.clone();
    expected.record_connecting(peer, prep.conn_id);

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[te_state("tp-1", &state).into(), te_input("tp-1", &msg).into(), te_state("tp-1", &expected).into()],
    );
    logs.assert_and_remove(Level::WARN, &["chainsync.reinitialized"])
        .assert_and_remove(Level::INFO, &["chainsync.initialized"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_terminated_purges_upstream_and_deferred() {
    let prep = test_prep_with_max_peer_lead(0);
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = &prep.headers[1];
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());
    state.push_deferred_for_tests(peer, prep.conn_id, prep.handler.clone(), header.clone(), header.point());

    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::Terminated,
    });

    let expected = prep.state.clone(); // empty upstream + deferred

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clear_peer_availability("tp-1", peer).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chainsync.terminated"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_terminated_only_purges_matching_connection() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let mut other_id = ConnectionId::initial();
    let conn_a = other_id.get_and_increment();
    let conn_b = other_id.get_and_increment();

    let mut state = prep.state.clone();
    state.insert_peer(peer, conn_a, Point::Origin, Point::Origin);
    state.insert_peer(peer, conn_b, prep.headers[0].point(), prep.headers[0].point());

    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: conn_a,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::Terminated,
    });

    let mut expected = prep.state.clone();
    expected.insert_peer(peer, conn_b, prep.headers[0].point(), prep.headers[0].point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[te_state("tp-1", &state).into(), te_input("tp-1", &msg).into(), te_state("tp-1", &expected).into()],
    );
    // Other connection still tracked for this peer ⇒ no clear_peer_availability.
    assert_trace_does_not_contain(&running, &[te_clear_peer_availability("tp-1", peer).into()]);
    logs.assert_and_remove(Level::INFO, &["chainsync.terminated"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_intersect_found_missing_header_sends_done() {
    let prep = test_prep();
    let state = prep.state.clone();
    let current = Point::Specific(1u64.into(), HeaderHash::from([1u8; 32]), BlockHeight::from(1));
    let tip = current;
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer: Peer::for_test(3001),
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::IntersectFound(current, tip),
    });

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_load_point("tp-1", current.hash()).into(),
            te_send("tp-1", &prep.handler, chainsync::InitiatorMessage::Done).into(),
            te_state("tp-1", &state).into(),
        ],
    );
    logs.assert_and_remove(Level::WARN, &["chainsync.unknown_intersection_point"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_intersect_found_tracks_peer() {
    let prep = test_prep();
    let state = prep.state.clone();
    let header = &prep.headers[0];
    let current = header.point();
    let tip = prep.headers[1].point();
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer: Peer::for_test(3001),
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::IntersectFound(current, tip),
    });

    let mut expected = state.clone();
    expected.insert_peer(Peer::for_test(3001), prep.conn_id, header.point(), tip);

    let (running, _guards, mut logs) =
        setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(slice::from_ref(header)));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_load_point("tp-1", current.hash()).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chainsync.intersect_found"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_reconnect_intersect_then_roll_forward() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let mut ids = ConnectionId::initial();
    let conn0 = ids.get_and_increment();
    let conn1 = ids.get_and_increment();
    let intersect_header = &prep.headers[0];
    let next_header = &prep.headers[1];
    let stale = &prep.headers[2];
    let intersect = intersect_header.point();

    let mut state = prep.state.clone();
    state.insert_peer(peer, conn0, stale.point(), stale.point());

    let terminated = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: conn0,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::Terminated,
    });
    let initialize = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: conn1,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::Initialize,
    });
    let intersect_found = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: conn1,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::IntersectFound(intersect, stale.point()),
    });
    let roll_forward = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: conn1,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(next_header, EraName::Conway), stale.point()),
    });

    let mut expected = prep.state.clone();
    expected.insert_peer(peer, conn1, next_header.point(), stale.point());

    let (running, _guards, mut logs) = setup_base(
        &prep.rt_handle(),
        state,
        [terminated.clone(), initialize.clone(), intersect_found.clone(), roll_forward.clone()],
        build_store(slice::from_ref(intersect_header)),
        |running| {
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, |_| {
                OverrideResult::handled(Ok(Nonces::for_tests()))
            });
        },
    );

    assert_trace_contains(
        &running,
        &[
            te_input("tp-1", &terminated).into(),
            te_clear_peer_availability("tp-1", peer).into(),
            te_input("tp-1", &initialize).into(),
            te_input("tp-1", &intersect_found).into(),
            te_load_point("tp-1", intersect.hash()).into(),
            te_input("tp-1", &roll_forward).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_send("tp-1", "downstream", new_tip(next_header.point(), intersect)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer))]);
    logs.assert_and_remove(Level::INFO, &["chainsync.terminated"])
        .assert_and_remove(Level::INFO, &["chainsync.initialized"])
        .assert_and_remove(Level::INFO, &["chainsync.intersect_found"])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_no_remaining_at([Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_intersect_not_found_untracked_notifies_uninteresting() {
    let prep = test_prep();
    let state = prep.state.clone();
    let peer = Peer::for_test(3001);
    let conn_id = prep.conn_id;
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::IntersectNotFound(Point::Origin),
    });

    let now = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_record_uninteresting("tp-1", peer, conn_id, now).into(),
            te_send("tp-1", &prep.handler, chainsync::InitiatorMessage::Done).into(),
            te_clear_peer_availability("tp-1", peer).into(),
            te_state("tp-1", &state).into(),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chainsync.intersect_not_found"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_intersect_not_found_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, Point::Origin, Point::Origin);
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::IntersectNotFound(Point::Origin),
    });

    let now = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_record_uninteresting("tp-1", peer, prep.conn_id, now).into(),
            te_send("tp-1", &prep.handler, chainsync::InitiatorMessage::Done).into(),
            te_clear_peer_availability("tp-1", peer).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chainsync.intersect_not_found"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_roll_forward_unknown_peer_removes_peer() {
    let prep = test_prep();
    let state = prep.state.clone();
    let header = &prep.headers[0];
    let child = &prep.headers[1];
    let peer = Peer::for_test(3001);
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), child.point()),
    });

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &state).into(),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::ERROR, &["perf.header.lifecycle", r#"outcome="invalid_header""#, "Unknown peer"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_known_peer_header_already_stored() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = &prep.headers[1];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), header.point()),
    });

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let mut expected = prep.state.clone();
    expected.insert_peer(peer, prep.conn_id, header.point(), header.point());

    let received_at = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let (running, _guards, mut logs) =
        setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store_with_nonces(slice::from_ref(header)));
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_get_nonces("tp-1", header.hash()).into(),
            te_record_header_announcement(
                "tp-1",
                peer,
                header.point(),
                header.parent_hash(),
                received_at,
                slot_start_to_header_micros(&header.point(), received_at),
                true,
            )
            .into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="already_stored""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

/// The first three distinct peers to announce one header hash are logged, in arrival order.
/// The first peer stores the header. Later peers find it already stored and still fill ranks 2
/// and 3 while that list is open. A fourth announcer is recorded for peer selection and produces
/// no further propagation line.
#[test]
fn test_header_announcement_logs_the_first_three_peers_for_a_hash() {
    let prep = test_prep();
    let parent = &prep.headers[0];
    let header = &prep.headers[1];
    let mut state = prep.state.clone();
    let mut ids = ConnectionId::initial();
    let peers: Vec<(Peer, ConnectionId)> = (0..4)
        .map(|offset| {
            let peer = Peer::for_test(3001 + offset);
            let conn_id = ids.get_and_increment();
            state.insert_peer(peer, conn_id, parent.point(), parent.point());
            (peer, conn_id)
        })
        .collect();
    let msgs = peers.iter().map(|(peer, conn_id)| {
        TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
            peer: *peer,
            conn_id: *conn_id,
            handler: prep.handler.clone(),
            msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), header.point()),
        })
    });

    let (_running, _guards, mut logs) = setup_base(&prep.rt_handle(), state, msgs, build_store(&[]), |running| {
        running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, |_| {
            OverrideResult::handled(Ok(Nonces::for_tests()))
        });
    });
    let hash = format!(r#"header_hash="{}""#, header.hash());
    logs.assert_and_remove(Level::DEBUG, &["header.announced", &hash, r#"peer="127.0.0.1:3001""#, "rank=1"])
        .assert_and_remove(Level::DEBUG, &["header.announced", &hash, r#"peer="127.0.0.1:3002""#, "rank=2"])
        .assert_and_remove(Level::DEBUG, &["header.announced", &hash, r#"peer="127.0.0.1:3003""#, "rank=3"]);
    let rest = logs.to_string();
    assert!(!rest.contains("header.announced"), "only three announcements:\n{rest}");
    assert!(!rest.contains("duplicate_header"), "an extra announcer is not a duplicate lifecycle:\n{rest}");
}

/// A header may already sit in the chain store without nonces (legacy import / incomplete
/// migration). When re-received from a peer, its nonces must still be computed so descendant
/// headers can be validated. Nonce absence means the header was never fully validated, so it is
/// treated like a new header: stored with its nonces and propagated downstream. `select_chain`
/// accepts the resulting tip even if concurrent recovery already validated the block body.
#[test]
fn test_roll_forward_stored_header_missing_nonces_revalidates() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = &prep.headers[1];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), header.point()),
    });

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let mut expected = prep.state.clone();
    expected.insert_peer(peer, prep.conn_id, header.point(), header.point());

    // Header present but nonces absent, as after a bootstrap import.
    let received_at = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let (running, _guards, mut logs) =
        setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(slice::from_ref(header)));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_get_nonces("tp-1", header.hash()).into(),
            te_validate_header("tp-1", header.clone()).into(),
            te_store_validated_header("tp-1", header.clone()).into(),
            te_record_header_announcement(
                "tp-1",
                peer,
                header.point(),
                header.parent_hash(),
                received_at,
                slot_start_to_header_micros(&header.point(), received_at),
                false,
            )
            .into(),
            te_send("tp-1", "downstream", new_tip(header.point(), parent.point())).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::DEBUG,
            &[
                "amaru::blockperf",
                "header.announced",
                r#"peer="127.0.0.1:3001""#,
                "rank=1",
                &format!(r#"header_hash="{}""#, header.hash()),
            ],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_known_peer_new_header_forwards_tip() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = &prep.headers[1];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), header.point()),
    });

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let mut expected = prep.state.clone();
    expected.insert_peer(peer, prep.conn_id, header.point(), header.point());

    let received_at = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_get_nonces("tp-1", header.hash()).into(),
            te_validate_header("tp-1", header.clone()).into(),
            te_store_validated_header("tp-1", header.clone()).into(),
            te_record_header_announcement(
                "tp-1",
                peer,
                header.point(),
                header.parent_hash(),
                received_at,
                slot_start_to_header_micros(&header.point(), received_at),
                false,
            )
            .into(),
            te_send("tp-1", "downstream", new_tip(header.point(), parent.point())).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::DEBUG,
            &[
                "amaru::blockperf",
                "header.announced",
                r#"peer="127.0.0.1:3001""#,
                "rank=1",
                &format!(r#"header_hash="{}""#, header.hash()),
            ],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

/// Consecutive headers may skip empty Praos slots; a later slot that is still in the past is valid.
#[test]
fn test_roll_forward_accepts_empty_slots_in_the_past() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = make_block_header(2, parent.slot().as_u64() + 130, Some(parent.hash()));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let mut expected = prep.state.clone();
    expected.insert_peer(peer, prep.conn_id, header.point(), header.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_validate_header("tp-1", header.clone()).into(),
            te_store_validated_header("tp-1", header.clone()).into(),
            te_send("tp-1", "downstream", new_tip(header.point(), parent.point())).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer))]);
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_no_remaining_at([Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_invalid_variant_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(
            HeaderContent::with_bytes(vec![], EraName::Babbage),
            parent.point(),
        ),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_header_rejected("undecodable header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(
        Level::ERROR,
        &["perf.header.lifecycle", r#"outcome="undecodable_header""#, "Invalid header variant"],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_invalid_cbor_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(
            HeaderContent::with_bytes(vec![0xff], EraName::Conway),
            parent.point(),
        ),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_header_rejected("undecodable header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(
        Level::ERROR,
        &["perf.header.lifecycle", r#"outcome="undecodable_header""#, "Failed to decode header"],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_invalid_parent_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let wrong_parent = HeaderHash::from([9u8; 32]);
    let header = make_block_header(2, 2, Some(wrong_parent));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::ERROR,
            &["perf.header.lifecycle", r#"outcome="invalid_header""#, "Invalid header parent"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_invalid_height_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = make_block_header(3, 2, Some(parent.hash()));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::ERROR,
            &["perf.header.lifecycle", r#"outcome="invalid_header""#, "Invalid header height"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_invalid_point_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = make_block_header(2, parent.slot().into(), Some(parent.hash()));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), parent.point()),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::ERROR,
            &["perf.header.lifecycle", r#"outcome="invalid_header""#, "Invalid header point"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_forward_header_validation_failure_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = &prep.headers[1];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), header.point()),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), header.point());

    // Use empty store so evolve_nonce fails (unknown parent), exercising the real validate_header fn failure path.
    let (running, _guards, mut logs) =
        setup_base(&prep.rt_handle(), state.clone(), [msg.clone()], build_store(&[]), |running| {
            let header = header.hash();
            let parent = parent.hash();
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, move |_| {
                OverrideResult::handled(Err(ValidateHeaderError::Nonces(NoncesError::UnknownParent { header, parent })))
            });
        });

    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::ERROR, &["perf.header.lifecycle", r#"outcome="invalid_header""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_get_nonces("tp-1", header.hash()).into(),
            te_validate_header("tp-1", header.clone()).into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
}

/// Header onset more than two seconds ahead of sim clock → adversarial.
/// Slot math must use the same `EraHistory` as `TrackPeers` (`EraHistory::default()` in tests).
#[test]
fn test_roll_forward_header_slot_too_far_future_adversarial() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let elapsed = prep.start_times.relative_time + Duration::from_secs(10);
    let curr_slot = EraHistory::default().relative_time_to_slot(elapsed).expect("slot from start time").as_u64();
    // Parent at "now" so the header is within the foreseeable horizon of `current`.
    let parent = make_block_header(1, curr_slot, None);
    let header = make_block_header(2, curr_slot + 10, Some(parent.hash()));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });

    let now = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let mut expected = prep.state.clone();
    expected.chain_lag = ChainLagMonitor::for_tests(
        now,
        Some(Behind {
            lateness: tip_lateness(Point::Origin.slot(), now, &EraHistory::default()).expect("origin slot"),
            // Rejected, so its claimed height never becomes the baseline.
            prompted_by: PromptingHeader::Unvalidated(header.hash()),
        }),
    );
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), header.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));

    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::ERROR,
            &["perf.header.lifecycle", r#"outcome="invalid_header""#, "ahead of local time"],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_get_best_chain_tip("tp-1").into(),
            te_sync_adoption_is_fast("tp-1", now).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
}

/// Three blocks 90 seconds apart, the last one at the current slot. Rolls forward the last
/// header 90 seconds after the check that stored a sample for the middle one, with
/// `headers[adopted]` as the adopted tip. With `previous_rejected` the header behind the stored
/// sample failed validation, so the sample has no height.
fn roll_forward_after_chain_lag_sample(adopted: usize, previous_rejected: bool) -> Logs {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let now = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let curr_slot =
        EraHistory::default().relative_time_to_slot(now.duration_since_global_epoch()).expect("current slot").as_u64();
    let grandparent = make_block_header(1, curr_slot - 180, None);
    let parent = make_block_header(2, curr_slot - 90, Some(grandparent.hash()));
    let header = make_block_header(3, curr_slot, Some(parent.hash()));
    let tip = [grandparent.point(), parent.point()][adopted];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });

    // The simulation clock starts at 10 seconds, so the earlier check is placed through the epoch offset.
    let previous_check = Instant::at_offset(
        Duration::from_secs(SIM_INITIAL_CLOCK_SECS),
        start_in_era().relative_time - Duration::from_secs(90),
    );
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());
    state.chain_lag = ChainLagMonitor::for_tests(
        previous_check,
        Some(Behind {
            lateness: Duration::from_secs(90),
            prompted_by: if previous_rejected {
                PromptingHeader::Unvalidated(parent.hash())
            } else {
                PromptingHeader::Validated(parent.block_height())
            },
        }),
    );

    let mut expected = state.clone();
    expected.insert_peer(peer, prep.conn_id, header.point(), header.point());
    expected.chain_lag = ChainLagMonitor::for_tests(
        now,
        Some(Behind {
            lateness: tip_lateness(tip.slot(), now, &EraHistory::default()).expect("tip slot"),
            // Validated, so its height is the baseline for the next check.
            prompted_by: PromptingHeader::Validated(header.block_height()),
        }),
    );

    let (running, _guards, logs) =
        setup_base(&prep.rt_handle(), state.clone(), [msg.clone()], build_store(&[]), |running| {
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, |_| {
                OverrideResult::handled(Ok(Nonces::for_tests()))
            });
            running
                .override_external_effect::<GetBestChainTipEffect>(usize::MAX, move |_| OverrideResult::handled(tip));
        });
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_get_best_chain_tip("tp-1").into(),
            te_sync_adoption_is_fast("tp-1", now).into(),
            te_send("tp-1", "downstream", new_tip(header.point(), parent.point())).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs
}

/// At the tip a header is seen before it is adopted, so its check measures the gap to the
/// previous block. Two gaps of 90 seconds in a row are not a node that fell behind.
#[test]
fn test_chain_lag_stays_quiet_when_the_tip_reached_the_previous_header() {
    let mut logs = roll_forward_after_chain_lag_sample(1, false);
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_no_remaining_at([Level::INFO, Level::WARN, Level::ERROR]);
}

/// The same headers with the adopted tip still below the previous one are reported.
#[test]
fn test_chain_lag_is_logged_when_the_tip_has_not_reached_the_previous_header() {
    let mut logs = roll_forward_after_chain_lag_sample(0, false);
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_and_remove(Level::ERROR, &["chainsync.chain_lagging", r#"peer="127.0.0.1:3001""#, "lag=180"])
        .assert_no_remaining_at([Level::INFO, Level::WARN, Level::ERROR]);
}

/// A header that claimed a low height and was then rejected leaves no baseline: with the tip
/// stalled at the claimed height, the next check is judged on lateness and reported.
#[test]
fn test_chain_lag_is_logged_after_the_previous_header_was_rejected() {
    let mut logs = roll_forward_after_chain_lag_sample(1, true);
    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_and_remove(Level::ERROR, &["chainsync.chain_lagging", r#"peer="127.0.0.1:3001""#, "lag=90"])
        .assert_no_remaining_at([Level::INFO, Level::WARN, Level::ERROR]);
}

/// A near-now header that arrives while its connection is deferred is sampled but not validated.
/// Its claimed height is not a baseline, and the connection terminating before validation leaves
/// the sample without one.
#[test]
fn test_chain_lag_sample_of_a_dropped_follow_up_has_no_height() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let elapsed = prep.start_times.relative_time + Duration::from_secs(10);
    let curr_slot = EraHistory::default().relative_time_to_slot(elapsed).expect("slot from start time").as_u64();
    let parent = make_block_header(1, curr_slot - 1, None);
    let header = make_block_header(2, curr_slot, Some(parent.hash()));
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), header.point());
    state.push_deferred_for_tests(peer, prep.conn_id, prep.handler.clone(), parent.clone(), header.point());

    let roll_forward = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });
    let terminated = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::Terminated,
    });

    let (running, _guards, _logs) = setup_base(
        &prep.rt_handle(),
        state.clone(),
        [roll_forward.clone(), terminated.clone()],
        build_store(&[]),
        |_| {},
    );
    let hash = header.hash();
    assert_trace_contains(
        &running,
        &[
            te_input("tp-1", &roll_forward).into(),
            tm_state::<TrackPeers>(
                "tp-1",
                move |s| {
                    s.deferred.len() == 2
                        && s.chain_lag.behind().map(|b| b.prompted_by) == Some(PromptingHeader::Unvalidated(hash))
                },
                "follow-up sampled without a height",
            ),
            te_input("tp-1", &terminated).into(),
            tm_state::<TrackPeers>(
                "tp-1",
                move |s| {
                    s.deferred.is_empty()
                        && s.chain_lag.behind().map(|b| b.prompted_by) == Some(PromptingHeader::Unvalidated(hash))
                },
                "dropped follow-up leaves no height",
            ),
        ],
    );
}

/// A slot beyond the foreseeable horizon (`EraHistoryError::PastTimeHorizon`) is adversarial.
#[test]
fn test_roll_forward_slot_past_time_horizon_is_adversarial() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    // Default test era rounds the stability window up to a full epoch (86400 slots).
    let header = make_block_header(2, parent.slot().as_u64() + 100_000, Some(parent.hash()));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(
        Level::ERROR,
        &["perf.header.lifecycle", r#"outcome="invalid_header""#, "past time horizon"],
    )
    .assert_no_remaining_at([Level::INFO, Level::WARN, Level::ERROR]);
}

/// Header onset 1–2s ahead of sim clock → clock-skew defer (not adversarial).
#[test]
fn test_roll_forward_header_slot_near_future_defers() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let elapsed = prep.start_times.relative_time + Duration::from_secs(10);
    let curr_slot = EraHistory::default().relative_time_to_slot(elapsed).expect("slot from start time").as_u64();
    let parent = make_block_header(1, curr_slot, None);
    // one second ahead of sim clock → near-future defer
    let header = make_block_header(2, curr_slot + 1, Some(parent.hash()));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), header.point()),
    });

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), header.point());

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));

    logs.assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="clock_skew""#])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::DEBUG,
            &["header.announced", r#"peer="127.0.0.1:3001""#, "rank=1", &format!(r#"header_hash="{}""#, header.hash())],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    // Clock-skew defers, then sim advances and RecheckLedger processes the header.
    assert_trace_contains(
        &running,
        &[
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_clock_suspend("tp-1").into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "clock skew deferred"),
            te_input("tp-1", &TrackPeersMsg::RecheckLedger).into(),
            te_validate_header("tp-1", header.clone()).into(),
            te_store_validated_header("tp-1", header.clone()).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.is_empty(), "processed after recheck"),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer))]);
}

/// Tests that a header whose required stake distribution is more than 1 epoch ahead
/// causes immediate adversarial rejection (no deferral).
#[test]
fn test_roll_forward_stake_dist_far_ahead_rejects() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let header = &prep.headers[1];
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), header.point()),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), header.point());

    // The test snapshot has no published stake epoch, so this missing epoch is far ahead.
    let far_epoch = prep.start_times.epoch;
    let slot = header.slot();
    // Override to simulate far-ahead stake dist not available (distance >1 -> reject)
    let (running, _guards, mut logs) =
        setup_base(&prep.rt_handle(), state.clone(), [msg.clone()], build_store(&[]), |running| {
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, move |_| {
                stake_distribution_not_available(slot, far_epoch)
            });
        });

    logs.assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::ERROR, &["perf.header.lifecycle", r#"outcome="invalid_header""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_get_nonces("tp-1", header.hash()).into(),
            te_validate_header("tp-1", header.clone()).into(),
            te_max_stake_epoch("tp-1").into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
}

#[test]
fn test_roll_backward_updates_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let header = &prep.headers[0];
    let current = header.point();
    let tip = current;
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollBackward(current, tip),
    });

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, Point::Origin, Point::Origin);

    let mut expected = prep.state.clone();
    expected.insert_peer(peer, prep.conn_id, header.point(), tip);

    let now = Instant::at_offset(Duration::from_secs(SIM_INITIAL_CLOCK_SECS), start_in_era().relative_time);
    let (running, _guards, mut logs) =
        setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(slice::from_ref(header)));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_load_point("tp-1", current.hash()).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_load_header("tp-1", current.hash()).into(),
            te_clock_read("tp-1").into(),
            te_record_rollback("tp-1", peer, header.point(), header.parent_hash(), now).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::INFO, &["chainsync.roll_backward"]).assert_no_remaining_at([
        Level::DEBUG,
        Level::INFO,
        Level::WARN,
        Level::ERROR,
    ]);
}

#[test]
fn test_roll_backward_unknown_peer_removes_peer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let header = &prep.headers[0];
    let current = header.point();
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollBackward(current, Point::Origin),
    });

    let state = prep.state.clone();

    let (running, _guards, mut logs) =
        setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(slice::from_ref(header)));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_load_point("tp-1", current.hash()).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &state).into(),
        ],
    );
    logs.assert_and_remove(Level::ERROR, &["chainsync.roll_backward_failed", "Unknown peer"])
        .assert_and_remove(Level::INFO, &["chainsync.roll_backward"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

#[test]
fn test_roll_backward_unknown_point_is_adversarial() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let current = Point::Specific(1u64.into(), HeaderHash::from([1u8; 32]), BlockHeight::from(1));
    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollBackward(current, Point::Origin),
    });

    let expected = prep.state.clone();
    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, Point::Origin, Point::Origin);

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_load_point("tp-1", current.hash()).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            te_state("tp-1", &expected).into(),
        ],
    );
    logs.assert_and_remove(Level::ERROR, &["chainsync.roll_backward_failed", "Unknown point"])
        .assert_and_remove(Level::INFO, &["chainsync.roll_backward"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

/// Issue 1860: a clock-skew deferred header is abandoned by a rollback to its parent, then the
/// peer sends a replacement header on that parent. The deferred header must be dropped so the
/// replacement is not judged against the abandoned chain.
#[test]
fn test_roll_backward_drops_deferred_header_after_rollback_point() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let elapsed = prep.start_times.relative_time + Duration::from_secs(10);
    let curr_slot = EraHistory::default().relative_time_to_slot(elapsed).expect("slot from start time").as_u64();
    let parent = make_block_header(1, curr_slot, None);
    let h1 = make_block_header(2, curr_slot + 1, Some(parent.hash()));
    let h2 = make_header_with_op_cert_seq(2, curr_slot + 1, Some(parent.hash()), 1);

    let msg1 = prep.roll_forward_from_upstream(&peer, &h1);
    let rollback = prep.roll_backward_from_upstream(&peer, parent.point(), h2.point());
    let msg2 = prep.roll_forward_from_upstream(&peer, &h2);

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), h1.point());

    let (running, _guards, mut logs) = setup_base(
        &prep.rt_handle(),
        state.clone(),
        [msg1.clone(), rollback.clone(), msg2.clone()],
        build_store(slice::from_ref(&parent)),
        |running| {
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, |_| {
                OverrideResult::handled(Ok(Nonces::for_tests()))
            });
        },
    );

    let (h1_hash, h2_hash) = (h1.hash().to_string(), h2.hash().to_string());
    // H2 shares H1's near-future slot, so after the rollback it is clock-skew deferred on its own
    // and stored once the recheck runs.
    logs.assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="clock_skew""#, &h1_hash])
        .assert_and_remove(Level::INFO, &["chainsync.roll_backward"])
        .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="clock_skew""#, &h2_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#, &h2_hash])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["header.announced", &format!(r#"header_hash="{h2_hash}""#), "rank=1"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    assert_trace_contains(
        &running,
        &[
            te_input("tp-1", &msg1).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "H1 clock-skew deferred"),
            te_input("tp-1", &rollback).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.is_empty(), "rollback dropped deferred H1"),
            te_input("tp-1", &msg2).into(),
            te_store_validated_header("tp-1", h2.clone()).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.is_empty(), "replacement header stored"),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer))]);
}

/// Rollback to a header that is itself still deferred must keep that header and its ancestors,
/// and drop only the deferred headers after the rollback point.
#[test]
fn test_roll_backward_keeps_deferred_rollback_point_and_ancestors() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let elapsed = prep.start_times.relative_time + Duration::from_secs(10);
    let curr_slot = EraHistory::default().relative_time_to_slot(elapsed).expect("slot from start time").as_u64();
    let parent = make_block_header(1, curr_slot, None);
    let ancestor = make_block_header(2, curr_slot + 1, Some(parent.hash()));
    let h0 = make_block_header(3, curr_slot + 2, Some(ancestor.hash()));
    let h1 = make_block_header(4, curr_slot + 3, Some(h0.hash()));
    let h2 = make_header_with_op_cert_seq(4, curr_slot + 3, Some(h0.hash()), 1);

    let msg_anc = prep.roll_forward_from_upstream(&peer, &ancestor);
    let msg_h0 = prep.roll_forward_from_upstream(&peer, &h0);
    let msg_h1 = prep.roll_forward_from_upstream(&peer, &h1);
    let rollback = prep.roll_backward_from_upstream(&peer, h0.point(), h2.point());
    let msg_h2 = prep.roll_forward_from_upstream(&peer, &h2);

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), h1.point());

    let ancestor_hash = ancestor.hash();
    let h0_hash = h0.hash();
    let (running, _guards, mut logs) = setup_base(
        &prep.rt_handle(),
        state.clone(),
        [msg_anc.clone(), msg_h0.clone(), msg_h1.clone(), rollback.clone(), msg_h2.clone()],
        build_store(&[]),
        |running| {
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, |_| {
                OverrideResult::handled(Ok(Nonces::for_tests()))
            });
        },
    );

    logs.assert_and_remove(
        Level::DEBUG,
        &["chainsync.header_deferred", r#"reason="clock_skew""#, &ancestor.hash().to_string()],
    )
    .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="follow_up""#, &h0.hash().to_string()])
    .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="follow_up""#, &h1.hash().to_string()])
    .assert_and_remove(Level::INFO, &["chainsync.roll_backward"])
    .assert_and_remove(
        Level::DEBUG,
        &["chainsync.roll_forward_done", r#"outcome="stored""#, &ancestor.hash().to_string()],
    )
    .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#, &h0.hash().to_string()])
    .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#, &h2.hash().to_string()]);
    assert_trace_contains(
        &running,
        &[
            te_input("tp-1", &msg_anc).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "ancestor clock-skew deferred"),
            te_input("tp-1", &msg_h0).into(),
            te_input("tp-1", &msg_h1).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 3, "H0 and H1 queued behind the ancestor"),
            te_input("tp-1", &rollback).into(),
            tm_state::<TrackPeers>(
                "tp-1",
                move |s| {
                    s.deferred.len() == 2
                        && s.deferred[0].reason.header().hash() == ancestor_hash
                        && s.deferred[1].reason.header().hash() == h0_hash
                },
                "rollback kept the deferred ancestor and H0, dropped H1",
            ),
            te_input("tp-1", &msg_h2).into(),
            te_store_validated_header("tp-1", ancestor.clone()).into(),
            te_store_validated_header("tp-1", h0.clone()).into(),
            te_store_validated_header("tp-1", h2.clone()).into(),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer))]);
}

/// Tests that a RollForward whose header height requires a ledger height beyond what is currently
/// applied defers RequestNext and arms a single coalesced height-recheck schedule.
#[test]
fn test_roll_forward_defers_request_next() {
    // Use max_peer_lead = 0 so any header taller than the known ledger height triggers defer.
    let prep = test_prep_with_max_peer_lead(0);
    let peer = Peer::for_test(3001);
    let header = prep.headers[0].clone();
    let tip = header.point();

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, Point::Origin, tip);

    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), tip),
    });

    let store = build_store(&[]);
    let sid = ledger_recheck_schedule_id();

    // Frozen ledger tip would poll forever if wakeups auto-advanced; stop at first sleep.
    let (running, _guards, mut logs) =
        setup_with_ledger_tip_until_sleeping(&prep.rt_handle(), state.clone(), [msg.clone()], store, Point::Origin);

    logs.assert_and_remove(
        Level::DEBUG,
        &["chainsync.header_deferred", r#"reason="ledger_height""#, "header_height=1", "ledger_height=0", "limit=1"],
    )
    .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);

    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            tm_volatile_tip("tp-1"),
            te_clock_suspend("tp-1").into(),
            te_schedule("tp-1", TrackPeersMsg::RecheckLedger, sid).into(),
            tm_state::<TrackPeers>(
                "tp-1",
                |s| s.deferred.len() == 1 && s.recheck_timer == Some(sid),
                "ledger height deferred with recheck armed",
            ),
        ],
    );

    // The handler must *not* have received an immediate RequestNext (that is the whole point of deferring).
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "", InitiatorMessage::RequestNext)]);
}

#[test]
fn test_pipelined_headers_after_height_defer() {
    let prep = test_prep_with_max_peer_lead(0);
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let h1 = prep.headers[1].clone();
    let h2 = make_block_header(3, h1.slot().as_u64() + 1, Some(h1.hash()));

    let msg1 = prep.roll_forward_from_upstream(&peer, &h1);
    let msg2 = prep.roll_forward_from_upstream(&peer, &h2);

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), h2.point());

    let sid = ledger_recheck_schedule_id();

    // Forced ledger tip = origin so height defers apply; second header is FollowUp while peer deferred.
    // Stop at first sleep so the height-poll loop does not run forever under a frozen tip.
    let (running, _guards, mut logs) = setup_with_ledger_tip_until_sleeping(
        &prep.rt_handle(),
        state.clone(),
        [msg1.clone(), msg2.clone()],
        build_store(&[]),
        Point::Origin,
    );

    logs.assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="ledger_height""#, "limit=2"])
        .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="follow_up""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg1).into(),
            te_clock_suspend("tp-1").into(),
            tm_volatile_tip("tp-1"),
            te_clock_suspend("tp-1").into(),
            te_schedule("tp-1", TrackPeersMsg::RecheckLedger, sid).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "first ledger-height deferred"),
            te_input("tp-1", &msg2).into(),
            te_clock_suspend("tp-1").into(),
            tm_state::<TrackPeers>(
                "tp-1",
                |s| s.deferred.len() == 2 && s.recheck_timer == Some(sid),
                "follow-up queued while deferred; still one recheck timer",
            ),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "", InitiatorMessage::RequestNext)]);
}

/// Height defer is released when a later recheck sees the applied ledger height advance.
#[test]
fn test_height_defer_recheck_when_ledger_advances() {
    let prep = test_prep_with_max_peer_lead(0);
    let peer = Peer::for_test(3001);
    let header = prep.headers[0].clone();
    let tip = header.point();

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, Point::Origin, tip);

    let msg = TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
        peer,
        conn_id: prep.conn_id,
        handler: prep.handler.clone(),
        msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(&header, EraName::Conway), tip),
    });

    let sid = ledger_recheck_schedule_id();
    let advanced_tip = header.point();

    let (running, _guards, mut logs) =
        setup_base(&prep.rt_handle(), state.clone(), [msg.clone()], build_store(&[]), |running| {
            let mut n = 0u8;
            running.override_external_effect::<VolatileTipEffect>(usize::MAX, move |_| {
                n += 1;
                // First call (defer decision) still at origin; recheck sees advanced height.
                if n == 1 { OverrideResult::handled(Point::Origin) } else { OverrideResult::handled(advanced_tip) }
            });
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, |_| {
                OverrideResult::handled(Ok(Nonces::for_tests()))
            });
        });

    logs.assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="ledger_height""#])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(
            Level::DEBUG,
            &["header.announced", r#"peer="127.0.0.1:3001""#, "rank=1", &format!(r#"header_hash="{}""#, header.hash())],
        )
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);

    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            te_clock_suspend("tp-1").into(),
            tm_volatile_tip("tp-1"),
            te_clock_suspend("tp-1").into(),
            te_schedule("tp-1", TrackPeersMsg::RecheckLedger, sid).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "height deferred"),
            te_input("tp-1", &TrackPeersMsg::RecheckLedger).into(),
            tm_volatile_tip("tp-1"),
            te_clock_suspend("tp-1").into(),
            te_get_nonces("tp-1", header.hash()).into(),
            te_validate_header("tp-1", header.clone()).into(),
            te_store_validated_header("tp-1", header.clone()).into(),
            te_send("tp-1", "downstream", new_tip(header.point(), Point::Origin)).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            tm_state::<TrackPeers>(
                "tp-1",
                |s| s.deferred.is_empty() && s.recheck_timer.is_none(),
                "processed after height advanced",
            ),
        ],
    );
}

#[test]
fn test_pipelined_headers_after_slot_near_future_defer() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let elapsed = prep.start_times.relative_time + Duration::from_secs(10);
    let curr_slot = EraHistory::default().relative_time_to_slot(elapsed).expect("slot from start time").as_u64();
    let parent = make_block_header(1, curr_slot, None);
    // first is near-future; second is FollowUp while peer deferred
    let h1 = make_block_header(2, curr_slot + 1, Some(parent.hash()));
    let h2 = make_block_header(3, curr_slot + 2, Some(h1.hash()));

    let msg1 = prep.roll_forward_from_upstream(&peer, &h1);
    let msg2 = prep.roll_forward_from_upstream(&peer, &h2);

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), h2.point());

    let (running, _guards, mut logs) =
        setup_base(&prep.rt_handle(), state.clone(), [msg1.clone(), msg2.clone()], build_store(&[]), |running| {
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, |_| {
                OverrideResult::handled(Ok(Nonces::for_tests()))
            });
        });

    let (h1_hash, h2_hash) = (h1.hash().to_string(), h2.hash().to_string());
    // h2 is one slot later than h1, so it is still in the near future when h1 becomes valid and
    // gets clock-skew deferred a second time, on its own this time rather than as a follow-up.
    logs.assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="clock_skew""#, &h1_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="follow_up""#, &h2_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#, &h1_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="clock_skew""#, &h2_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#, &h2_hash])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["header.announced", &format!(r#"header_hash="{h1_hash}""#), "rank=1"])
        .assert_and_remove(Level::DEBUG, &["header.announced", &format!(r#"header_hash="{h2_hash}""#), "rank=1"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    // First header clock-skew defers; second is FollowUp; recheck may drain both before run ends.
    assert_trace_contains(
        &running,
        &[
            te_input("tp-1", &msg1).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "first clock-skew deferred"),
            te_input("tp-1", &msg2).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 2, "follow-up queued while deferred"),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer))]);
}

/// Pipelined stake dist not available: multiple headers arrive (from pipelining), both defer,
/// then the recheck timer sees a published stake epoch and processes them in order.
#[test]
fn test_pipelined_stake_defer_and_wake_sequence() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let h1 = prep.headers[1].clone();
    let h2 = make_block_header(3, h1.slot().as_u64() + 1, Some(h1.hash()));

    let msg1 = prep.roll_forward_from_upstream(&peer, &h1);
    let msg2 = prep.roll_forward_from_upstream(&peer, &h2);
    // The published epoch covers the missing target, so the recheck retries validation.
    let published_epoch = prep.start_times.epoch;

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), h2.point());

    let slot1 = h1.slot();
    // One epoch behind the published epoch, so the miss is deferred rather than rejected.
    let target_epoch = prep.start_times.epoch.checked_sub(Epoch::ONE).unwrap();
    let sid = ledger_recheck_schedule_id();

    let (running, _guards, mut logs) = setup_base(
        &prep.rt_handle(),
        state.clone(),
        [msg1.clone(), msg2.clone()],
        // Parent header present so recheck nonce evolution can succeed if real validation runs.
        build_store(slice::from_ref(parent)),
        |running| {
            running.override_external_effect::<MaxStakeEpochEffect>(usize::MAX, move |_| {
                OverrideResult::handled(published_epoch)
            });
            // First validate fails (missing stake); later calls succeed.
            let mut n = 0u8;
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, move |_| {
                n += 1;
                if n == 1 {
                    stake_distribution_not_available(slot1, target_epoch)
                } else {
                    OverrideResult::handled(Ok(Nonces::for_tests()))
                }
            });
        },
    );

    let (h1_hash, h2_hash) = (h1.hash().to_string(), h2.hash().to_string());
    logs.assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="stake_distribution""#, &h1_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="follow_up""#, &h2_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#, &h1_hash])
        .assert_and_remove(Level::DEBUG, &["chainsync.roll_forward_done", r#"outcome="stored""#, &h2_hash])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
        .assert_and_remove(Level::DEBUG, &["header.announced", &format!(r#"header_hash="{h1_hash}""#), "rank=1"])
        .assert_and_remove(Level::DEBUG, &["header.announced", &format!(r#"header_hash="{h2_hash}""#), "rank=1"])
        .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    // h1 stake-deferred after RN; h2 is FollowUp; the recheck reads the published epoch and
    // reprocesses both in order.
    assert_trace_contains(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg1).into(),
            te_clock_suspend("tp-1").into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            te_get_nonces("tp-1", h1.hash()).into(),
            te_validate_header("tp-1", h1.clone()).into(),
            tm_max_stake_epoch("tp-1"),
            te_schedule("tp-1", TrackPeersMsg::RecheckLedger, sid).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "first stake deferred"),
            te_input("tp-1", &msg2).into(),
            te_clock_suspend("tp-1").into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 2, "follow-up queued"),
            te_input("tp-1", &TrackPeersMsg::RecheckLedger).into(),
            tm_volatile_tip("tp-1"),
            tm_max_stake_epoch("tp-1"),
            te_clock_suspend("tp-1").into(),
            te_get_nonces("tp-1", h1.hash()).into(),
            te_validate_header("tp-1", h1.clone()).into(),
            te_store_validated_header("tp-1", h1.clone()).into(),
            te_send("tp-1", "downstream", new_tip(h1.point(), parent.point())).into(),
            te_get_nonces("tp-1", h2.hash()).into(),
            te_validate_header("tp-1", h2.clone()).into(),
            te_store_validated_header("tp-1", h2.clone()).into(),
            te_send("tp-1", "downstream", new_tip(h2.point(), h1.point())).into(),
            te_send("tp-1", &prep.handler, RequestNext).into(),
            tm_state::<TrackPeers>(
                "tp-1",
                |s| {
                    s.deferred.is_empty()
                        && s.recheck_timer.is_none()
                        && s.upstream.get(&prep.conn_id).is_some_and(|p| {
                            p.established().is_some_and(|(current, _)| current.block_height() == 3.into())
                        })
                },
                "both processed after wake",
            ),
        ],
    );
}

/// Two headers deferred for the same connection; on recheck the first fails validation and
/// purges the connection, which also drops the second entry from the deferred list.
/// Regression: the recheck loop used to index past the shrunk list and panic.
#[test]
fn test_recheck_deferred_survives_purge_shrinking_the_list() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let wrong_parent = HeaderHash::from([9u8; 32]);
    let h1 = make_block_header(2, 2, Some(wrong_parent));
    let h2 = make_block_header(3, 3, Some(h1.hash()));

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), parent.point());
    state.push_deferred_for_tests(peer, prep.conn_id, prep.handler.clone(), h1.clone(), h1.point());
    state.push_deferred_for_tests(peer, prep.conn_id, prep.handler.clone(), h2.clone(), h2.point());

    let msg = TrackPeersMsg::RecheckLedger;

    let (running, _guards, mut logs) = setup(&prep.rt_handle(), state.clone(), msg.clone(), build_store(&[]));
    assert_trace_no_clock(
        &running,
        &[
            te_state("tp-1", &state).into(),
            te_input("tp-1", &msg).into(),
            tm_volatile_tip("tp-1"),
            te_clock_suspend("tp-1").into(),
            te_header_rejected("invalid header"),
            te_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer)).into(),
            tm_state::<TrackPeers>(
                "tp-1",
                |s| s.deferred.is_empty() && s.upstream.is_empty(),
                "connection purged with all its deferred entries",
            ),
        ],
    );
    logs.assert_and_remove(
        Level::ERROR,
        &["perf.header.lifecycle", r#"outcome="invalid_header""#, "Invalid header parent"],
    )
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
}

/// A deferred header that is still deferred on recheck must keep blocking its follow-ups.
/// The peer tip has not advanced, so validating a follow-up would wrongly flag the peer as adversarial.
#[test]
fn test_redeferred_header_keeps_blocking_follow_ups() {
    let prep = test_prep();
    let peer = Peer::for_test(3001);
    let parent = &prep.headers[0];
    let h1 = prep.headers[1].clone();
    let h2 = make_block_header(3, h1.slot().as_u64() + 1, Some(h1.hash()));

    let msg1 = prep.roll_forward_from_upstream(&peer, &h1);
    let msg2 = prep.roll_forward_from_upstream(&peer, &h2);
    // The first miss matches the published epoch, so the header is deferred.
    let first_target = prep.start_times.epoch.checked_sub(Epoch::ONE).unwrap();
    // The published epoch covers the first miss. Recheck retries, and the header now needs the
    // next epoch, so it stays deferred and keeps blocking its follow-up.
    let published_epoch = first_target;
    let second_target = prep.start_times.epoch;

    let mut state = prep.state.clone();
    state.insert_peer(peer, prep.conn_id, parent.point(), h2.point());

    let slot1 = h1.slot();
    let (running, _guards, mut logs) = setup_base_through_one_timer(
        &prep.rt_handle(),
        state.clone(),
        [msg1.clone(), msg2.clone()],
        build_store(&[]),
        |running| {
            running.override_external_effect::<MaxStakeEpochEffect>(usize::MAX, move |_| {
                OverrideResult::handled(published_epoch)
            });
            let mut n = 0u8;
            running.override_external_effect::<ValidateHeaderEffect>(usize::MAX, move |_| {
                n += 1;
                let target = if n == 1 { first_target } else { second_target };
                stake_distribution_not_available(slot1, target)
            });
        },
    );

    let (h1_hash, h2_hash) = (h1.hash().to_string(), h2.hash().to_string());
    // h1 is deferred for the same reason twice: once while its roll-forward is handled, then again
    // when the recheck re-validates it and the stake distribution it needs is still missing. Only
    // the first happens inside the roll-forward span, which is what tells the two apart.
    logs.assert_and_remove(
        Level::DEBUG,
        &["roll_forward.process", "chainsync.header_deferred", r#"reason="stake_distribution""#, &h1_hash],
    )
    .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="follow_up""#, &h2_hash])
    .assert_and_remove(Level::DEBUG, &["chainsync.header_deferred", r#"reason="stake_distribution""#, &h1_hash])
    .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
    .assert_and_remove(Level::DEBUG, &["roll_forward.process", r#"peer="127.0.0.1:3001""#])
    .assert_no_remaining_at([Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR]);
    assert_trace_contains(
        &running,
        &[
            te_input("tp-1", &msg1).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 1, "first header deferred"),
            te_input("tp-1", &msg2).into(),
            tm_state::<TrackPeers>("tp-1", |s| s.deferred.len() == 2, "its follow-up is queued"),
            te_input("tp-1", &TrackPeersMsg::RecheckLedger).into(),
            tm_max_stake_epoch("tp-1"),
            tm_state::<TrackPeers>(
                "tp-1",
                |s| s.deferred.len() == 2 && !s.upstream.is_empty(),
                "both headers are still deferred after recheck. The connection is active",
            ),
        ],
    );
    assert_trace_does_not_contain(&running, &[tm_send("tp-1", "peer_selection", PeerSelectionMsg::adversarial(peer))]);
}

// HELPERS

/// Answer a header validation with a missing stake distribution: the one of `epoch`, for a header at `slot`.
fn stake_distribution_not_available(slot: Slot, epoch: Epoch) -> OverrideResult<ValidateHeaderEffect> {
    OverrideResult::handled(Err(ValidateHeaderError::Consensus(ConsensusError::GetPoolError(
        GetPoolError::StakeDistributionNotAvailable(slot, Some(epoch)),
    ))))
}

impl TestPrep {
    fn roll_forward_from_upstream(&self, peer: &Peer, header: &Header) -> TrackPeersMsg {
        TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
            peer: *peer,
            conn_id: self.conn_id,
            handler: self.handler.clone(),
            msg: chainsync::InitiatorResult::RollForward(HeaderContent::new(header, EraName::Conway), header.point()),
        })
    }

    fn roll_backward_from_upstream(&self, peer: &Peer, current: Point, tip: Point) -> TrackPeersMsg {
        TrackPeersMsg::FromUpstream(ChainSyncInitiatorMsg {
            peer: *peer,
            conn_id: self.conn_id,
            handler: self.handler.clone(),
            msg: chainsync::InitiatorResult::RollBackward(current, tip),
        })
    }
}
