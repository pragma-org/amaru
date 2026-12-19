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

use std::collections::BTreeSet;

use amaru_pure_stage::{
    session::Agency,
    session_spec,
    typestate::{
        EffectAst, RoleTag, State,
        communication::{CommunicationProjection, project_communication},
        labels,
    },
};

use super::protocol::{
    AskFindIntersect, AskRequestNext, AwaitReply, CanAwait, DrainCanAwait, DrainIdle, DrainIntersect, DrainMustReply,
    FindIntersect, Idle, Intersect, IntersectFound, IntersectNotFound, Message, MsgDone, MustReply, Proto, RequestNext,
    RollBackward, RollForward, StDone, ToPeer,
};

fn session_spec() -> amaru_pure_stage::session::SessionSpec {
    session_spec! {
        Message;
        [*] --> Idle
        Idle --> Intersect: FindIntersect
        Idle --> CanAwait: RequestNext
        Idle --> StDone: MsgDone
        Intersect --> Idle: IntersectFound
        Intersect --> Idle: IntersectNotFound
        CanAwait --> MustReply: AwaitReply
        CanAwait --> Idle: RollForward
        CanAwait --> Idle: RollBackward
        MustReply --> Idle: RollForward
        MustReply --> Idle: RollBackward
        note left of Idle: Initiator
        note left of Intersect: Responder
        note left of CanAwait: Responder
        note left of MustReply: Responder
    }
}

fn arm<'a>(
    graph: &'a amaru_pure_stage::typestate::TypeGraph,
    state: &str,
    input: &str,
) -> &'a amaru_pure_stage::typestate::ThenAst {
    let alts = &graph.receives[state][input].alternatives;
    assert_eq!(alts.len(), 1, "{state} + {input}");
    &alts[0]
}

fn is_empty_self(graph: &amaru_pure_stage::typestate::TypeGraph, state: &str, input: &str) {
    let alt = arm(graph, state, input);
    assert_eq!(alt.next, state, "{state} + {input}");
    assert!(alt.parallel.iter().all(|branch| branch.is_empty()), "{state} + {input}: {alt:?}");
}

#[test]
fn done_is_accepted_in_every_state() {
    let graph = Proto::type_graph();
    for state in &graph.states {
        assert!(graph.receives[state].contains_key("Done"), "{state} does not accept Done");
    }
}

#[test]
fn stop_enters_the_drain_twin() {
    let graph = Proto::type_graph();
    assert_eq!(arm(&graph, Idle::NAME, "Done").next, DrainIdle::NAME);
    assert_eq!(arm(&graph, Intersect::NAME, "Done").next, DrainIntersect::NAME);
    assert_eq!(arm(&graph, CanAwait::NAME, "Done").next, DrainCanAwait::NAME);
    assert_eq!(arm(&graph, MustReply::NAME, "Done").next, DrainMustReply::NAME);
    for state in [DrainIdle::NAME, DrainIntersect::NAME, DrainCanAwait::NAME, DrainMustReply::NAME, StDone::NAME] {
        is_empty_self(&graph, state, "Done");
    }
}

#[test]
fn requests_after_stop_do_nothing() {
    let graph = Proto::type_graph();
    for state in [DrainIdle::NAME, DrainIntersect::NAME, DrainCanAwait::NAME, DrainMustReply::NAME, StDone::NAME] {
        is_empty_self(&graph, state, AskRequestNext::LABEL.label());
        is_empty_self(&graph, state, AskFindIntersect::LABEL.label());
    }
    assert!(!graph.receives[CanAwait::NAME].contains_key("AskRequestNext"));
    assert!(!graph.receives[MustReply::NAME].contains_key("AskRequestNext"));
    assert!(!graph.receives[Intersect::NAME].contains_key("AskRequestNext"));
}

#[test]
fn live_effects_match_the_lock_step_machine() {
    let graph = Proto::type_graph();
    let call = |payload| EffectAst::Call { role: "ToPeer", payload, response: "Sent" };
    let send_peer = |payload| EffectAst::Send { role: "ToTrackPeers", payload };
    let want = EffectAst::Send { role: "ToMux", payload: "WantNext" };

    assert_eq!(arm(&graph, "Idle", "AskFindIntersect").parallel, vec![vec![call("FindIntersect")]]);
    assert_eq!(arm(&graph, "Idle", "AskFindIntersect").next, "Intersect");
    assert_eq!(arm(&graph, "Idle", "AskRequestNext").parallel, vec![vec![call("RequestNext")]]);
    assert_eq!(arm(&graph, "Idle", "AskRequestNext").next, "CanAwait");
    assert_eq!(arm(&graph, "Idle", "Shutdown").parallel, vec![vec![call("MsgDone"), EffectAst::Terminate]]);
    assert_eq!(arm(&graph, "Idle", "Shutdown").next, "StDone");

    assert_eq!(arm(&graph, "Intersect", "Pull").parallel, vec![vec![want.clone()]]);
    assert_eq!(arm(&graph, "CanAwait", "AwaitReply").parallel, vec![vec![want]]);
    assert_eq!(arm(&graph, "CanAwait", "AwaitReply").next, "MustReply");
    assert_eq!(arm(&graph, "CanAwait", "RollForward").parallel, vec![vec![send_peer("NoteRollForward")]]);
    assert_eq!(arm(&graph, "CanAwait", "RollForward").next, "Idle");
    assert_eq!(arm(&graph, "MustReply", "RollBackward").next, "Idle");
    assert_eq!(arm(&graph, "Intersect", "IntersectFound").next, "Idle");
    assert_eq!(arm(&graph, "Intersect", "IntersectNotFound").next, "Idle");

    assert_eq!(arm(&graph, "DrainCanAwait", "RollForward").next, "DrainIdle");
    assert_eq!(arm(&graph, "DrainCanAwait", "AwaitReply").next, "DrainMustReply");
    assert_eq!(arm(&graph, "DrainMustReply", "RollForward").next, "DrainIdle");
    assert_eq!(arm(&graph, "DrainIntersect", "IntersectFound").next, "DrainIdle");
    assert_eq!(arm(&graph, "DrainIdle", "Shutdown").next, "StDone");
}

#[test]
fn protocol_conformance() {
    let cfg = CommunicationProjection {
        wire_messages: labels([
            FindIntersect::LABEL,
            RequestNext::LABEL,
            MsgDone::LABEL,
            AwaitReply::LABEL,
            RollForward::LABEL,
            RollBackward::LABEL,
            IntersectFound::LABEL,
            IntersectNotFound::LABEL,
        ]),
        targets: BTreeSet::from([ToPeer::NAME]),
    };
    let got = project_communication(&Proto::type_graph(), &cfg);
    got.assert_structurally_eq(&session_spec().project(Agency::Initiator));
}
