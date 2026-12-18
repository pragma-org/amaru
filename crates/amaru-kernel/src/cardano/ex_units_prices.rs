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

use crate::{RationalNumber, cbor, cbor::EncoderExt};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExUnitPrices {
    pub mem_price: RationalNumber,

    pub step_price: RationalNumber,
}

impl cbor::Encode<cbor::Storage> for ExUnitPrices {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        storage: &mut cbor::Storage,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.array(2)?;
        e.encode_stored(self.mem_price, storage)?;
        e.encode_stored(self.step_price, storage)?;
        Ok(())
    }
}

/// Decoded as a fixed-size record, so indefinite-length encodings are rejected before protocol version V12.
///
/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as execution prices in a ledger snapshot.
/// - To decode data stored in the database: as part of the ledger's protocol parameters.
impl<'b, C: cbor::HasDecodingContext> cbor::Decode<'b, C> for ExUnitPrices {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        cbor::heterogeneous_array_v12(d, ctx, 2, |d, ctx| {
            Ok(ExUnitPrices { mem_price: d.decode_with(ctx)?, step_price: d.decode_with(ctx)? })
        })
    }
}

impl fmt::Display for ExUnitPrices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{{mem={}, cpu={}}}", self.mem_price, self.step_price)
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Arbitrary for ExUnitPrices {
    type Parameters = ();
    type Strategy = BoxedStrategy<Self>;

    fn arbitrary_with(_: Self::Parameters) -> Self::Strategy {
        (any::<RationalNumber>(), any::<RationalNumber>())
            .prop_map(|(mem_price, step_price)| ExUnitPrices { mem_price, step_price })
            .boxed()
    }
}
