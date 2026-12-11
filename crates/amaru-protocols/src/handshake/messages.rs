// Copyright 2025 PRAGMA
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

use amaru_kernel::cbor;
use amaru_pure_stage::define_messages;

use crate::protocol_messages::{
    handshake::RefuseReason, version_data::VersionData, version_number::VersionNumber, version_table::VersionTable,
};

define_messages! {
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
    pub enum Message {
        Propose(VersionTable<VersionData>),
        Accept(VersionNumber, VersionData),
        Refuse(RefuseReason),
        QueryReply(VersionTable<VersionData>),
    }
}

impl Message {
    pub fn message_type(&self) -> &str {
        match self {
            Message::Propose(_) => "Propose",
            Message::Accept(_) => "Accept",
            Message::Refuse(_) => "Refuse",
            Message::QueryReply(_) => "QueryReply",
        }
    }
}

impl<C> cbor::Encode<C> for Message {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        match self {
            Message::Propose(Propose(version_table)) => {
                e.array(2)?.u16(0)?;
                e.encode(version_table)?;
            }
            Message::Accept(Accept(version_number, version_data)) => {
                e.array(3)?.u16(1)?;
                e.encode(version_number)?;
                let mut ctx = *version_number;
                e.encode_with(version_data, &mut ctx)?;
            }
            Message::Refuse(Refuse(reason)) => {
                e.array(2)?.u16(2)?;
                e.encode(reason)?;
            }
            Message::QueryReply(QueryReply(version_table)) => {
                e.array(2)?.u16(3)?;
                e.encode(version_table)?;
            }
        };

        Ok(())
    }
}

impl<'b, C> cbor::Decode<'b, C> for Message {
    fn decode(d: &mut cbor::Decoder<'b>, _ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        let len = d.array()?;

        match d.u16()? {
            0 => {
                cbor::check_tagged_array_length(0, len, 2)?;
                let version_table = d.decode()?;
                Ok(Message::Propose(Propose(version_table)))
            }
            1 => {
                cbor::check_tagged_array_length(1, len, 3)?;
                let version_number = d.decode()?;
                let mut ctx = version_number;
                let version_data = d.decode_with(&mut ctx)?;
                Ok(Message::Accept(Accept(version_number, version_data)))
            }
            2 => {
                cbor::check_tagged_array_length(2, len, 2)?;
                let reason: RefuseReason = d.decode()?;
                Ok(Message::Refuse(Refuse(reason)))
            }
            3 => {
                cbor::check_tagged_array_length(3, len, 2)?;
                let version_table = d.decode()?;
                Ok(Message::QueryReply(QueryReply(version_table)))
            }
            n => Err(cbor::decode::Error::message(format!("unknown variant for handshake message: {}", n,))),
        }
    }
}

/// Roundtrip property tests for handshake messages.
#[cfg(test)]
pub(crate) mod tests {
    use amaru_kernel::prop_cbor_roundtrip;
    use proptest::{prelude::*, prop_compose};

    use super::{Accept, Message, Propose, QueryReply, Refuse};
    use crate::protocol_messages::{
        handshake::tests::any_refuse_reason, version_data::tests::any_version_data,
        version_number::tests::any_version_number, version_table::tests::any_version_table,
    };

    prop_cbor_roundtrip!(Message, any_message());

    prop_compose! {
        fn any_propose_message()(version_table in any_version_table()) -> Message {
            Message::Propose(Propose(version_table))
        }
    }

    prop_compose! {
        fn any_query_reply_message()(version_table in any_version_table()) -> Message {
            Message::QueryReply(QueryReply(version_table))
        }
    }

    prop_compose! {
        fn any_accept_message()(version_number in any_version_number(), version_data in any_version_data()) -> Message {
            Message::Accept(Accept(version_number, version_data))
        }
    }

    prop_compose! {
        fn any_refuse_message()(reason in any_refuse_reason()) -> Message {
            Message::Refuse(Refuse(reason))
        }
    }

    pub fn any_message() -> impl Strategy<Value = Message> {
        prop_oneof![
            1 => any_query_reply_message(),
            1 => any_propose_message(),
            1 => any_accept_message(),
            1 => any_refuse_message(),
        ]
    }
}
