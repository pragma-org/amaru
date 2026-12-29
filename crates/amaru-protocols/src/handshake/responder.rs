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

//! Handshake responder.
//!
//! `StPropose` waits up to [`HANDSHAKE_RECV_TIMEOUT`] for `MsgProposeVersions`. The reply is
//! sent in that same turn: `Confirm` is entered with [`State::receive`](amaru_pure_stage::typestate::State::receive)
//! and a local [`Reply`](super::wire::Reply) witness, not a message to this stage.
//! A timeout tears the stage down; the connection treats that as bearer failure.

use amaru_kernel::Peer;
use amaru_observability::{Instrument, debug_span, error, warn};
use amaru_pure_stage::{DeserializerGuards, Effects, StageRef, make_states, on_receive, typestate::prelude::*};

use super::{
    compute_negotiation_result,
    wire::{
        Accept, HandshakeRecvTimeout, Mail, Propose, QueryReply, Refuse, Reply, ReplyTo, Start, Timeout, ToConnection,
        ToPeer,
    },
};
use crate::{
    mux::{MuxMessage, Sent},
    protocol::{MuxClient, PROTO_HANDSHAKE, ToMux, WantNext},
    protocol_messages::{handshake::HandshakeResult, version_data::VersionData, version_table::VersionTable},
};

make_states!(pub Proto { Init; StPropose, Confirm, Done });

on_receive!(Init as InitIn {
    Start => { Send<ToMux, WantNext>, SetTimeout<HandshakeRecvTimeout> => StPropose }
});
on_receive!(StPropose as StProposeIn {
    Propose => { ClearTimeout<HandshakeRecvTimeout> => Confirm }
});
on_receive!(Confirm as ConfirmIn {
    Reply => {
        Call<ToPeer, Accept, Sent>, Send<ToConnection, HandshakeResult> => Done
        | Call<ToPeer, Refuse, Sent>, Send<ToConnection, HandshakeResult> => Done
        | Call<ToPeer, QueryReply, Sent>, Send<ToConnection, HandshakeResult> => Done
    }
});
on_receive!(Done as DoneIn {});

#[derive(Debug, PartialEq, Clone, serde::Serialize, serde::Deserialize)]
pub struct HandshakeResponder {
    proto: Proto,
    mux: MuxClient,
    connection: ReplyTo,
    versions: VersionTable<VersionData>,
    peer: Peer,
}

impl HandshakeResponder {
    /// Whether every offered version sets initiator-only diffusion mode.
    #[cfg(test)]
    pub(crate) fn offers_initiator_only(&self) -> bool {
        !self.versions.values.is_empty()
            && self.versions.values.values().all(|data| data.initiator_only_diffusion_mode())
    }

    pub fn new(
        muxer: StageRef<MuxMessage>,
        connection: StageRef<HandshakeResult>,
        version_table: VersionTable<VersionData>,
        peer: Peer,
    ) -> Self {
        Self {
            proto: initial_state::<Init>().into(),
            mux: MuxClient::new(muxer, PROTO_HANDSHAKE.responder().erase()),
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
    vec![amaru_pure_stage::register_data_deserializer::<HandshakeResponder>().boxed()]
}

pub async fn responder(state: HandshakeResponder, mail: Mail, eff: Effects<Mail>) -> HandshakeResponder {
    let HandshakeResponder { proto, mux, connection, versions, peer } = state;
    let proto = match proto {
        Proto::Init(init) => match init.convert_input(mail) {
            Ok(InitIn::Start(start)) => init
                .receive(&start, eff)
                .send(&mux, WantNext)
                .await
                .set_named_timeout(HandshakeResponder::timeout_mail())
                .await
                .finish()
                .into(),
            Err(mail) => return invalid(peer, init.name(), mail, eff).await,
        },
        Proto::StPropose(st) => match st.convert_input(mail) {
            Ok(StProposeIn::Propose(propose)) => {
                let version_table = format!("{:?}", propose.0);
                let result = compute_negotiation_result(&versions, &propose.0);
                let reply_eff = eff.clone();
                let span = debug_span!(protocols::handshake::responder::HANDSHAKE_RESPONDER_STAGE, version_table);
                let confirm = async move { st.receive(&propose, eff).clear_named_timeout().await.finish() }
                    .instrument(span.into())
                    .await;
                send_reply_for(confirm, &mux, &connection, result, reply_eff).await
            }
            Err(Mail::Timeout(_)) => return timed_out(peer, st.name(), eff).await,
            Err(mail) => return invalid(peer, st.name(), mail, eff).await,
        },
        Proto::Confirm(st) => return invalid(peer, st.name(), mail, eff).await,
        Proto::Done(st) => match st.convert_input::<DoneIn, _>(mail) {
            Err(Mail::Timeout(_)) => st.into(),
            Err(mail) => return invalid(peer, st.name(), mail, eff).await,
        },
    };
    HandshakeResponder { proto, mux, connection, versions, peer }
}

async fn send_reply_for(
    st: Confirm,
    mux: &MuxClient,
    connection: &ReplyTo,
    result: HandshakeResult,
    eff: Effects<Mail>,
) -> Proto {
    let reply = Reply;
    let message_type = match &result {
        HandshakeResult::Accepted(..) => "Accept",
        HandshakeResult::Refused(..) => "Refuse",
        HandshakeResult::Query(..) => "QueryReply",
    };
    async move {
        let session = st.receive(&reply, eff);
        let (_, session) = match result.clone() {
            HandshakeResult::Accepted(version, data) => session.call(mux, Accept(version, data)).await,
            HandshakeResult::Refused(reason) => session.call(mux, Refuse(reason)).await,
            HandshakeResult::Query(table) => session.call(mux, QueryReply(table)).await,
        };
        session.send(connection, result).await.finish().into()
    }
    .instrument(debug_span!(protocols::handshake::responder::HANDSHAKE_RESPONDER_PROTOCOL, message_type).into())
    .await
}

async fn timed_out(peer: Peer, state: &str, eff: Effects<Mail>) -> HandshakeResponder {
    warn!(protocols::TIMEOUT, proto = "handshake", peer, state);
    eff.terminate().await
}

async fn invalid(peer: Peer, state: &str, input: impl std::fmt::Debug, eff: Effects<Mail>) -> HandshakeResponder {
    error!(
        protocols::INVALID_INPUT,
        proto = "handshake",
        peer,
        state = state.to_string(),
        input = format!("{input:?}")
    );
    eff.terminate().await
}
