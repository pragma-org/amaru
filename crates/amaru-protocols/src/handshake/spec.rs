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

use amaru_pure_stage::{
    session::Agency,
    session_spec,
    typestate::{
        MessageLabel,
        communication::{CommunicationProjection, project_communication},
    },
};

use super::{
    HANDSHAKE_RECV_TIMEOUT, HandshakeRecvTimeout,
    initiator::{self, Confirm, Done, StPropose},
    responder,
    wire::{Accept, Propose, QueryReply, Refuse, ToPeer},
};
use crate::handshake::messages::Message;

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

fn wire_messages() -> [&'static dyn MessageLabel; 4] {
    [Accept::LABEL, Refuse::LABEL, QueryReply::LABEL, Propose::LABEL]
}

#[test]
fn network_projection_matches_the_initiator() {
    let got = project_communication(
        &initiator::Proto::type_graph(),
        &CommunicationProjection::new(wire_messages(), [&ToPeer]).with_timeouts([&HandshakeRecvTimeout]),
    );
    got.assert_structurally_eq(&session_spec().project(Agency::Initiator));
}

#[test]
#[should_panic]
fn network_projection_rejects_responder_entry() {
    project_communication(&responder::Proto::type_graph(), &CommunicationProjection::new(wire_messages(), [&ToPeer]));
}
