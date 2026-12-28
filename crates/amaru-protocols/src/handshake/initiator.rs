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

//! Handshake initiator.
//!
//! `StPropose` sends `MsgProposeVersions`. `Confirm` waits up to [`HANDSHAKE_RECV_TIMEOUT`]
//! for the reply. A timeout tears the stage down; the connection treats that as bearer failure.

use amaru_kernel::Peer;
use amaru_observability::{debug, error, warn};
use amaru_pure_stage::{DeserializerGuards, Effects, StageRef, make_states, on_receive, typestate::prelude::*};

use super::{
    compute_negotiation_result, verify_accept,
    wire::{
        Accept, HandshakeRecvTimeout, Mail, Propose, QueryReply, Refuse, ReplyTo, Start, Timeout, ToConnection, ToPeer,
    },
};
use crate::{
    mux::{MuxMessage, Sent},
    protocol::{MuxClient, PROTO_HANDSHAKE, ToMux, WantNext},
    protocol_messages::{handshake::HandshakeResult, version_data::VersionData, version_table::VersionTable},
};

make_states!(pub Proto { StPropose; Confirm, Done });

on_receive!(StPropose as StProposeIn {
    Start => { Call<ToPeer, Propose, Sent>, Send<ToMux, WantNext>, SetTimeout<HandshakeRecvTimeout> => Confirm }
});
on_receive!(Confirm as ConfirmIn {
    Accept => { ClearTimeout<HandshakeRecvTimeout>, Send<ToConnection, HandshakeResult> => Done }
    Refuse => { ClearTimeout<HandshakeRecvTimeout>, Send<ToConnection, HandshakeResult> => Done }
    QueryReply => { ClearTimeout<HandshakeRecvTimeout>, Send<ToConnection, HandshakeResult> => Done }
    Propose => { ClearTimeout<HandshakeRecvTimeout>, Send<ToConnection, HandshakeResult> => Done }
});
on_receive!(Done as DoneIn {});

async fn conclude(
    st: Confirm,
    input: ConfirmIn,
    connection: &ReplyTo,
    result: HandshakeResult,
    eff: Effects<Mail>,
) -> Done {
    debug!(protocols::handshake::initiator::CONCLUSION, handshake_result = format!("{result:?}"));
    let session = match input {
        ConfirmIn::Accept(accept) => st.receive(&accept, eff),
        ConfirmIn::Refuse(refuse) => st.receive(&refuse, eff),
        ConfirmIn::QueryReply(query) => st.receive(&query, eff),
        ConfirmIn::Propose(propose) => st.receive(&propose, eff),
    };
    session.clear_named_timeout().await.send(connection, result).await.finish()
}

#[derive(Debug, PartialEq, Clone, serde::Serialize, serde::Deserialize)]
pub struct HandshakeInitiator {
    proto: Proto,
    mux: MuxClient,
    connection: ReplyTo,
    versions: VersionTable<VersionData>,
    peer: Peer,
}

impl HandshakeInitiator {
    pub fn new(
        muxer: StageRef<MuxMessage>,
        connection: StageRef<HandshakeResult>,
        version_table: VersionTable<VersionData>,
        peer: Peer,
    ) -> Self {
        Self {
            proto: initial_state::<StPropose>().into(),
            mux: MuxClient::new(muxer, PROTO_HANDSHAKE.erase()),
            connection: ReplyTo::new(connection),
            versions: version_table,
            peer,
        }
    }

    fn timeout_mail() -> Mail {
        Mail::Timeout(Timeout)
    }
}

pub fn register_deserializers() -> DeserializerGuards {
    vec![amaru_pure_stage::register_data_deserializer::<HandshakeInitiator>().boxed()]
}

pub async fn initiator(state: HandshakeInitiator, mail: Mail, eff: Effects<Mail>) -> HandshakeInitiator {
    let HandshakeInitiator { proto, mux, connection, versions, peer } = state;
    let proto = match proto {
        Proto::StPropose(st) => match st.convert_input(mail) {
            Ok(StProposeIn::Start(start)) => {
                debug!(protocols::handshake::initiator::PROPOSING_VERSIONS, our_versions = format!("{versions:?}"));
                let (_, session) = st.receive(&start, eff).call(&mux, Propose(versions.clone())).await;
                let session = session.send(&mux, WantNext).await;
                let session = session.set_named_timeout(HandshakeInitiator::timeout_mail()).await;
                let next: Confirm = session.finish();
                next.into()
            }
            Err(Mail::Timeout(_)) => return timed_out(peer, st.name(), eff).await,
            Err(mail) => return invalid(peer, st.name(), mail, eff).await,
        },
        Proto::Confirm(st) => match st.convert_input(mail) {
            Ok(input) => {
                let result = match &input {
                    ConfirmIn::Accept(accept) => verify_accept(&versions, accept.0, accept.1.clone()),
                    ConfirmIn::Refuse(refuse) => HandshakeResult::Refused(refuse.0.clone()),
                    ConfirmIn::QueryReply(query) => HandshakeResult::Query(query.0.clone()),
                    ConfirmIn::Propose(propose) => {
                        debug!(
                            protocols::handshake::initiator::SIMULTANEOUS_OPEN,
                            version_table = format!("{:?}", propose.0)
                        );
                        compute_negotiation_result(&versions, &propose.0)
                    }
                };
                conclude(st, input, &connection, result, eff).await.into()
            }
            Err(Mail::Timeout(_)) => return timed_out(peer, st.name(), eff).await,
            Err(mail) => return invalid(peer, st.name(), mail, eff).await,
        },
        Proto::Done(st) => match st.convert_input::<DoneIn, _>(mail) {
            Err(Mail::Timeout(_)) => st.into(),
            Err(mail) => return invalid(peer, st.name(), mail, eff).await,
        },
    };
    HandshakeInitiator { proto, mux, connection, versions, peer }
}

async fn timed_out(peer: Peer, state: &str, eff: Effects<Mail>) -> HandshakeInitiator {
    warn!(protocols::TIMEOUT, proto = "handshake", peer, state);
    eff.terminate().await
}

async fn invalid(peer: Peer, state: &str, input: impl std::fmt::Debug, eff: Effects<Mail>) -> HandshakeInitiator {
    error!(
        protocols::INVALID_INPUT,
        proto = "handshake",
        peer,
        state = state.to_string(),
        input = format!("{input:?}")
    );
    eff.terminate().await
}
