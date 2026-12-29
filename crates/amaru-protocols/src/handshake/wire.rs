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

//! Wire payloads and the shared handshake mailbox.
//!
//! `StPropose` keeps the `St` prefix because `Propose` is also a message.

use std::time::Duration;

use amaru_kernel::{NonEmptyBytes, cbor};
use amaru_pure_stage::{
    StageRef, define_mailbox, define_role, define_role_tag,
    typestate::{StateTimeout, prelude::*},
};

pub use super::messages::{Accept, Message, Propose, QueryReply, Refuse};
use crate::{
    mux::{HandlerMessage, Sent},
    protocol::{MuxClient, NETWORK_SEND_TIMEOUT},
    protocol_messages::handshake::HandshakeResult,
};

define_role_tag!(pub ToPeer);
define_role_tag!(pub ToConnection);
define_role!(pub ReplyTo, ToConnection, HandshakeResult);

/// Receive deadline for `StPropose` and `Confirm` (network spec table 3.3).
pub const HANDSHAKE_RECV_TIMEOUT: Duration = Duration::from_secs(10);

/// Named receive timeout for the handshake wait states.
pub struct HandshakeRecvTimeout;
impl StateTimeout for HandshakeRecvTimeout {
    const TIMEOUT: Duration = HANDSHAKE_RECV_TIMEOUT;
}

/// Mux registration. The initiator sends `MsgProposeVersions`. The responder waits for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Start;

amaru_pure_stage::impl_label!(Start);

/// Local witness that opens the responder's reply. Not a mailbox message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply;

amaru_pure_stage::impl_label!(Reply);

/// The receive deadline fired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Timeout;

define_mailbox! {
    /// Mailbox shared by the initiator and the responder, so one connection field can hold either stage.
    pub Mail {
        Start(Start),
        Propose(Propose),
        Accept(Accept),
        Refuse(Refuse),
        QueryReply(QueryReply),
        Timeout(Timeout),
        Bad(NonEmptyBytes),
    }
}

/// Map a mux delivery onto [`Mail`]. A frame that is not one handshake message becomes [`Mail::Bad`].
pub fn ingest(msg: HandlerMessage) -> Mail {
    match msg {
        HandlerMessage::Registered(_) => Mail::Start(Start),
        HandlerMessage::FromNetwork(bytes) => match cbor::decode(bytes.as_ref()) {
            Ok(Message::Propose(propose)) => Mail::Propose(propose),
            Ok(Message::Accept(accept)) => Mail::Accept(accept),
            Ok(Message::Refuse(refuse)) => Mail::Refuse(refuse),
            Ok(Message::QueryReply(reply)) => Mail::QueryReply(reply),
            Err(_) => Mail::Bad(bytes),
        },
    }
}

impl<T> IntoRoleCall<ToPeer, T> for MuxClient
where
    Message: From<T>,
{
    type Reply = Sent;
    const TIMEOUT: Duration = NETWORK_SEND_TIMEOUT;

    fn into_call(
        self,
        msg: T,
    ) -> (Duration, impl FnOnce(StageRef<Sent>) -> crate::mux::MuxMessage + std::marker::Send + 'static) {
        let message = Message::from(msg);
        (NETWORK_SEND_TIMEOUT, move |reply| self.encode_send(message, reply))
    }
}
