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

#[cfg(any(test, feature = "test-utils"))]
use crate::cbor::EncoderExt;
use crate::{ExUnits, MemoizedPlutusData, RedeemerTag, cbor};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Redeemer {
    pub tag: RedeemerTag,
    pub index: u32,
    pub data: MemoizedPlutusData,
    pub ex_units: ExUnits,
}

// The CBOR conformance suite encodes individual redeemers. Transaction witnesses retain the original bytes.
#[cfg(any(test, feature = "test-utils"))]
impl cbor::Encode<cbor::Storage> for Redeemer {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_stored((self.tag, self.index, &self.data, self.ex_units), storage)?.ok()
    }
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as a list entry in witnesses before protocol 12.
/// - To decode data stored in a Serde trace: as a list entry in a saved witness set.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for Redeemer {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array(d, |d, assert_len| {
            assert_len(4)?;
            let tag = d.decode_with(ctx)?;
            let index = d.decode_with(ctx)?;
            let data = d.decode_with(ctx)?;
            let ex_units = d.decode_with(ctx)?;
            Ok(Self { tag, index, data, ex_units })
        })
    }
}
