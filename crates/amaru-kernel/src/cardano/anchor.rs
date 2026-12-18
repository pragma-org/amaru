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

#[cfg(any(test, feature = "test-utils"))]
use proptest::{
    prelude::{Arbitrary, BoxedStrategy, Strategy, any},
    string::string_regex,
};

use crate::{Hash, MaxString128, cbor, cbor::EncoderExt};

// NOTE: keep fields in lexicographic order
//
// The `Serialize` instance is used for canonical ledger state comparisons.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Anchor {
    pub content_hash: Hash<32>,
    pub url: MaxString128,
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the URL and hash in a transaction's proposal.
/// - To decode data stored in the database: as part of a stored governance proposal.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for Anchor {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
            Ok(Self { url: d.decode_with(ctx)?, content_hash: d.decode_with(ctx)? })
        })
    }
}

impl cbor::Encode<cbor::Storage> for Anchor {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.encode_stored(&self.url, storage)?;
        e.encode_stored(self.content_hash, storage)?;
        Ok(())
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for Anchor {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    #[expect(clippy::unwrap_used)]
    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        let url = string_regex(r"(https:)?[a-zA-Z0-9]{2,}(\.[a-zA-Z0-9]{2,})(\.[a-zA-Z0-9]{2,})?").unwrap();
        (url, any::<Hash<32>>())
            .prop_map(|(url, content_hash)| Anchor { url: MaxString128::try_from(url).unwrap(), content_hash })
            .boxed()
    }
}
