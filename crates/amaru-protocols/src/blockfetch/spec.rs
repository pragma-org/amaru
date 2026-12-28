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
    session::{Agency, SessionSpec},
    session_spec,
    typestate::communication::{CommunicationProjection, project_communication},
};

use super::{
    BLOCKFETCH_AGENCY_TIMEOUT, BatchDone, Block, BlockfetchAgencyTimeout, ClientDone, Message, NoBlocks, RequestRange,
    StartBatch,
    initiator::{self, Busy, Done, Idle, Streaming},
    responder,
};

pub(crate) fn session_spec() -> SessionSpec {
    // `Message` is the protocol's one wire enum. Every edge label must be `Into<Message>`.
    session_spec! {
        Message;
        [*] --> Idle
        Idle --> Busy: RequestRange
        Idle --> Done: ClientDone
        Busy --> Idle: NoBlocks
        Busy --> Streaming: StartBatch
        Streaming --> Streaming: Block
        Streaming --> Idle: BatchDone
        note left of Idle: Initiator
        note left of Busy: Responder timeout BLOCKFETCH_AGENCY_TIMEOUT
        note left of Streaming: Responder timeout BLOCKFETCH_AGENCY_TIMEOUT
    }
}

#[test]
fn network_projection_matches_the_session() {
    let wire =
        [RequestRange::LABEL, ClientDone::LABEL, StartBatch::LABEL, NoBlocks::LABEL, Block::LABEL, BatchDone::LABEL];
    let spec = session_spec();
    let initiator = project_communication(
        &initiator::Proto::type_graph(),
        &CommunicationProjection::new(wire, [&initiator::ToResponder]).with_timeouts([&BlockfetchAgencyTimeout]),
    );
    initiator.assert_structurally_eq(&spec.project(Agency::Initiator));
    let responder = project_communication(
        &responder::Proto::type_graph(),
        &CommunicationProjection::new(wire, [&responder::ToInitiator]),
    );
    responder.assert_structurally_eq(&spec.project(Agency::Responder));
}
