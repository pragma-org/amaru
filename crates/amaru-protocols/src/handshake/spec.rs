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
    network::{NetworkProjectError, NetworkProjection, project_network},
    session::{Agency, ProjectionConfig, assert_projects},
    session_spec,
    typestate::{RoleTag, labels},
};

use super::{
    HANDSHAKE_RECV_TIMEOUT,
    initiator::{self, Confirm, Done, StPropose},
    responder,
    wire::{Accept, Propose, QueryReply, Refuse, Reply, Start, ToConnection, ToPeer},
};
use crate::{
    handshake::messages::Message,
    protocol::{ToMux, check_want_next},
};

fn session_spec() -> amaru_pure_stage::session::SessionSpec {
    session_spec! {
        Message;
        [*] --> StPropose
        note left of StPropose: Initiator timeout HANDSHAKE_RECV_TIMEOUT
        note left of Confirm: Responder timeout HANDSHAKE_RECV_TIMEOUT
        StPropose --> Confirm: Propose
        Confirm --> Done: Accept
        Confirm --> Done: Refuse
        Confirm --> Done: QueryReply
        Confirm --> Done: Propose [sim_open]
    }
}

fn initiator_projection() -> ProjectionConfig {
    ProjectionConfig {
        role: Agency::Initiator,
        peer_role: ToPeer::NAME,
        mux_role: ToMux::NAME,
        local_roles: BTreeSet::from([ToConnection::NAME]),
        wire_inputs: labels([Accept::LABEL, Refuse::LABEL, QueryReply::LABEL, Propose::LABEL]),
        wire_payload: labels([Propose::LABEL]),
        plumbing_inputs: BTreeSet::new(),
        local_inputs: labels([Start::LABEL]),
        driven: false,
    }
}

fn responder_projection() -> ProjectionConfig {
    ProjectionConfig {
        role: Agency::Responder,
        peer_role: ToPeer::NAME,
        mux_role: ToMux::NAME,
        local_roles: BTreeSet::from([ToConnection::NAME]),
        wire_inputs: labels([Propose::LABEL]),
        wire_payload: labels([Accept::LABEL, Refuse::LABEL, QueryReply::LABEL]),
        plumbing_inputs: labels([Start::LABEL]),
        local_inputs: labels([Reply::LABEL]),
        driven: false,
    }
}

fn wire_messages() -> BTreeSet<&'static str> {
    labels([Accept::LABEL, Refuse::LABEL, QueryReply::LABEL, Propose::LABEL])
}

#[test]
fn network_projection_matches_the_initiator() {
    let got = project_network(
        &initiator::Proto::type_graph(),
        &NetworkProjection {
            role: Agency::Initiator,
            wire_messages: wire_messages(),
            targets: BTreeSet::from([ToPeer::NAME]),
        },
    )
    .unwrap();
    got.assert_structurally_eq(&session_spec().project(Agency::Initiator));
}

#[test]
fn network_projection_rejects_responder_entry() {
    let err = project_network(
        &responder::Proto::type_graph(),
        &NetworkProjection {
            role: Agency::Responder,
            wire_messages: wire_messages(),
            targets: BTreeSet::from([ToPeer::NAME]),
        },
    )
    .unwrap_err();
    assert_eq!(
        err,
        NetworkProjectError::IncomingChanged {
            left: "Init",
            right: "StPropose",
            left_messages: BTreeSet::new(),
            right_messages: BTreeSet::from(["Propose"]),
        }
    );
}

#[test]
#[ignore = "type_graph projection is not yet powerful enough"]
fn protocol_conformance() {
    let spec = session_spec();
    check_want_next(&initiator::Proto::type_graph(), &initiator_projection()).unwrap();
    check_want_next(&responder::Proto::type_graph(), &responder_projection()).unwrap();
    // Simultaneous open is a receive only on the initiator, so the two projections are not duals.
    assert_projects(&initiator::Proto::type_graph(), &initiator_projection(), &spec);
    assert_projects(&responder::Proto::type_graph(), &responder_projection(), &spec);
}
