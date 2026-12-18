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

use crate::{Bytes, cbor};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlutusScript<const VERSION: usize>(pub Bytes);

/// This data type requires a [DecodingContext](crate::cbor::HasDecodingContext):
/// - To decode data given a protocol version: as a Plutus script in a transaction's witness set.
/// - To decode data stored in the database: as a reference script in a UTxO entry.
impl<'b, C: cbor::HasDecodingContext, const V: usize> cbor::Decode<'b, C> for PlutusScript<V> {
    fn decode(d: &mut cbor::Decoder<'b>, ctx: &mut C) -> Result<Self, cbor::decode::Error> {
        d.decode_with(ctx).map(Self)
    }
}

impl<C, const V: usize> cbor::Encode<C> for PlutusScript<V> {
    fn encode<W: cbor::encode::Write>(
        &self,
        e: &mut cbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), cbor::encode::Error<W::Error>> {
        e.encode_with(&self.0, ctx)?;
        Ok(())
    }
}

impl<const V: usize> PlutusScript<V> {
    // Conformance: plutus-ledger-api extracts the flat payload with cborg's `decodeBytes`, which
    // rejects indefinite-length byte strings; accepting them here would change phase-2 validation
    // outcomes.
    #[allow(clippy::disallowed_methods)]
    pub fn unwrap_envelope(&self) -> Result<(&[u8], usize), cbor::decode::Error> {
        let mut decoder = cbor::Decoder::new(&self.0);
        let payload = decoder.bytes()?;
        Ok((payload, self.0.len() - decoder.position()))
    }
}

impl<const VERSION: usize> AsRef<[u8]> for PlutusScript<VERSION> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}
