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
    option,
    prelude::{Arbitrary, BoxedStrategy, Strategy, any},
};

use crate::{Anchor, Hash, cbor, cbor::EncoderExt, size::SCRIPT};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Constitution {
    pub anchor: Anchor,
    pub guardrail_script: Option<Hash<SCRIPT>>,
}

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as the enacted constitution in a ledger snapshot.
/// - To decode data stored in the database: as the ledger's current constitution.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for Constitution {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
            let anchor = d.decode_with(ctx)?;
            let guardrail_script = d.decode_with(ctx)?;
            Ok(Self { anchor, guardrail_script })
        })
    }
}

impl cbor::Encode<cbor::Storage> for Constitution {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.encode_stored(&self.anchor, storage)?;
        e.encode_stored(self.guardrail_script, storage)?;
        Ok(())
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for Constitution {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (any::<Anchor>(), option::of(any::<Hash<SCRIPT>>()))
            .prop_map(|(anchor, guardrail_script)| Constitution { anchor, guardrail_script })
            .boxed()
    }
}
