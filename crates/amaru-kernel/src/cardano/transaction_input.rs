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

use std::fmt;

#[cfg(any(test, feature = "test-utils"))]
use proptest::prelude::{Arbitrary, BoxedStrategy, Strategy, any};

use crate::{Hash, cbor, cbor::EncoderExt, hash};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, std::hash::Hash, serde::Serialize, serde::Deserialize)]
pub struct TransactionInput {
    pub transaction_id: Hash<{ hash::size::TRANSACTION_BODY }>,
    pub index: u16,
}

impl cbor::Encode<cbor::Storage> for TransactionInput {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_stored((self.transaction_id, self.index), storage)?.ok()
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as an input in a transaction body.
/// - To decode data stored in the database: as the key of a UTxO entry.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for TransactionInput {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(2)?;
            Ok(Self { transaction_id: d.decode_with(ctx)?, index: d.decode_with(ctx)? })
        })
    }
}

impl fmt::Display for TransactionInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.transaction_id, self.index)
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for TransactionInput {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (any::<Hash<{ hash::size::TRANSACTION_BODY }>>(), any::<u16>())
            .prop_map(|(transaction_id, index)| TransactionInput { transaction_id, index })
            .boxed()
    }
}
