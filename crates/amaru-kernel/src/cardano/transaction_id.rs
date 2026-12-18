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

use std::{
    fmt,
    fmt::{Display, Formatter},
    ops::Deref,
};

use crate::{Hash, ProtocolVersion, cbor, cbor::DecoderExt, size::TRANSACTION_BODY};

/// Identifier for a transaction. This is the hash of the transaction body bytes.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    std::hash::Hash,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
#[schemars(transparent)]
#[repr(transparent)]
pub struct TransactionId(Hash<{ TRANSACTION_BODY }>);

impl TransactionId {
    pub fn new(id: Hash<{ TRANSACTION_BODY }>) -> TransactionId {
        TransactionId(id)
    }

    /// Returns a short hex representation (first 6 bytes / 12 chars) suitable for log lines
    /// and multi-id collection rendering where the full hash would be too noisy.
    pub fn short(&self) -> String {
        hex::encode(&self.0.as_slice()[..6])
    }
}

impl Display for TransactionId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.deref().fmt(f)
    }
}

impl Deref for TransactionId {
    type Target = Hash<{ TRANSACTION_BODY }>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<C> cbor::Encode<C> for TransactionId {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        self.0.encode(e, ctx)
    }
}

impl<'b> cbor::Decode<'b, ProtocolVersion> for TransactionId {
    fn decode(d: &mut cbor::Decoder<'b>, version: &mut ProtocolVersion) -> Result<Self, cbor::decode::Error> {
        d.decode_versioned(version).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BytesExt,
        protocol_version::{PROTOCOL_VERSION_11, PROTOCOL_VERSION_12},
    };

    #[test]
    fn chunked_transaction_id_requires_protocol_version_12() {
        let mut bytes = vec![0x5f, 0x50];
        bytes.extend([1; 16]);
        bytes.push(0x50);
        bytes.extend([1; 16]);
        bytes.push(0xff);

        assert!(bytes.decode_versioned_no_leftovers::<TransactionId>(&PROTOCOL_VERSION_11).is_err());
        let id: TransactionId = bytes.decode_versioned_no_leftovers(&PROTOCOL_VERSION_12).unwrap();
        assert_eq!(id, TransactionId::new(Hash::new([1; TRANSACTION_BODY])));
    }
}

#[cfg(test)]
mod serde_format {
    use super::*;
    use crate::Hash;

    #[test]
    fn json_is_inner_hash_hex_string() {
        let id = TransactionId::new(Hash::new([0xabu8; 32]));
        let json = serde_json::to_string(&id).expect("json");
        assert_eq!(json, format!("\"{id}\""));
        assert_eq!(id, serde_json::from_str::<TransactionId>(&json).expect("parse"));
    }
}
