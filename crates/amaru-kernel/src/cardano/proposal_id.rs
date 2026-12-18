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

use std::fmt;

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::{Hash, cbor, cbor::EncoderExt, size::TRANSACTION_BODY};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
pub struct ProposalId {
    pub transaction_id: Hash<{ TRANSACTION_BODY }>,
    pub proposal_index: u16,
}

impl fmt::Display for ProposalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.transaction_id, self.proposal_index)
    }
}

impl ProposalId {
    /// Like `Display`, but more compact
    pub fn to_compact_string(&self) -> String {
        format!("{}#{}", self.proposal_index, self.transaction_id.to_string().chars().take(8).collect::<String>())
    }
}

impl cbor::Encode<cbor::Storage> for ProposalId {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.encode_stored(self.transaction_id, storage)?;
        e.encode_stored(self.proposal_index, storage)?;
        Ok(())
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the target of a vote in a transaction body.
/// - To decode data stored in the database: as the key of a proposal row.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for ProposalId {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
            Ok(Self { transaction_id: d.decode_with(ctx)?, proposal_index: d.decode_with(ctx)? })
        })
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for ProposalId {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (any::<Hash<TRANSACTION_BODY>>(), any::<u16>())
            .prop_map(|(transaction_id, proposal_index)| ProposalId { transaction_id, proposal_index })
            .boxed()
    }
}
